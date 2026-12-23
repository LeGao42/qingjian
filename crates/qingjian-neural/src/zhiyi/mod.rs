//! 试验：知意输入法的选词模型给候选打分，CLI 回放对比与 Core 的选词重排共用。认两代模型包：1.4V2-Long-L12 与
//! zhen-feather（紧凑格式），按包里的 `config.json` / `unified_vocab.json` 区分。
//! 两种权重：safetensors 版由 candle 跑（`candle_forward`，结构按模型包里的 README 实现：mmBERT-small 剪成的编码器 + 选词头），
//! int8 ONNX 版由 ONNX Runtime 跑（`onnx_forward`，Windows 用）。分词、对齐、序列拼法两边共用。
//! 权重 2026-10-20 起是 Apache-2.0，不随包，放用户目录；目录里要有 `tokenizer.json`、`unified_vocab.json`，
//! 再加 `model.safetensors` + `config.json`，或 `laya.int8g.onnx`。

mod bpe;
mod candle_forward;
mod choice_model;
mod cpu_fast;
mod encoder;
mod forward;
mod head;
mod input;
mod mask;
#[cfg(feature = "zhiyi-onnx")]
mod onnx_forward;
mod profile;
mod readings;
mod tokenizer;
mod unigram;
mod weights;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use qingjian_core::ChoiceProfile;
use serde::Deserialize;

use crate::NeuralError;
use candle_forward::CandleForward;
use cpu_fast::CpuForward;
use forward::Forward;
use input::Sequence;
use readings::Readings;
use tokenizer::Tokenizer;

/// `unified_vocab.json` 里用得上的部分。
#[derive(Deserialize)]
struct UnifiedVocab {
    units: Vec<String>,
    letters: String,

    /// composition 头的字表（`char_logits` 的列）；旧模型包没有。
    #[serde(default)]
    chars: Vec<String>,

    /// 字 → 拼音读音，限定整句头每个音节比较的字。
    #[serde(default)]
    readings: HashMap<String, Vec<String>>,

    /// 紧凑格式（feather 起）：候选前不放 `<mask>`，候选第一个 token 就是标记位置，候选不带 `▁`；
    /// 整句序列不放候选，上文前加 `context_prefix`。
    #[serde(default)]
    choice_compact: bool,

    #[serde(default)]
    context_prefix: String,

    /// 整句序列里「前缀 + 上文」最多这么多个 token。
    #[serde(default)]
    max_context_tokens: usize,

    /// 选词序列里上文最多这么多个 token（未写时缺省 128；pumpkin-1202 为 256）。
    #[serde(default)]
    choice_context_tokens: usize,
}

/// 新一代知意解码器续写 / 标点预测选项。
#[derive(Debug, Clone, Copy)]
pub struct NextWordOptions {
    pub english: bool,

    pub min_chars: usize,

    pub word_mode: bool,

    pub marks: bool,

    pub top_k: usize,
}

impl Default for NextWordOptions {
    fn default() -> Self {
        Self {
            english: false,
            min_chars: 2,
            word_mode: true,
            marks: false,
            top_k: 5,
        }
    }
}

/// 这一版 `qingjian-neural` 原生支持的最新知意引擎格式版本：
/// 1 = 1.4V2-Long-L12，2 = zhen-feather-1121，3 = 1127/1130/1202（PQ16 n-gram + Unigram + 256 上文），
/// 4 = 1212/1213/1214（Mini 循环编码器 + 解码器整句生成/LM 重排 + 轻量/余弦解码层 + 标点续写）。
pub const ZHIYI_ENGINE_FORMAT: u16 = 4;

/// `config.json` 中用于补齐序列格式的可选字段。
#[derive(Deserialize, Default)]
struct ConfigFormat {
    #[serde(default)]
    compact: bool,

    #[serde(default)]
    context_prefix: String,

    #[serde(default)]
    max_context_tokens: usize,

    #[serde(default)]
    composition_context_tokens: usize,

    #[serde(default)]
    choice_context_tokens: usize,

    #[serde(default)]
    next_word: Option<ConfigNextWordFormat>,
}

#[derive(Deserialize, Default)]
struct ConfigNextWordFormat {
    #[serde(default)]
    context_tokens: usize,
}

/// 序列拼法，见 [`UnifiedVocab`] 同名字段。
struct Format {
    compact: bool,

    context_prefix: String,

    choice_context_tokens: usize,

    compose_context_tokens: usize,

    next_context_tokens: usize,
}

/// 加载好的选词模型。
pub struct ChoiceScorer {
    forward: Box<dyn Forward>,
    tokenizer: Tokenizer,
    /// 拼音单元名（`f:zhong` / `p:g`）→ 单元号。
    units: HashMap<String, u32>,
    /// 英文字母表，单元号是 `units.len()` + 下标。
    letters: Vec<char>,

    /// composition 头的字 → 列号。
    chars: Arc<HashMap<char, u32>>,

    readings: Readings,

    format: Format,

    profile: ChoiceProfile,
}

impl ChoiceScorer {
    /// safetensors 版：在支持 Q8 SIMD 的 CPU 上默认走纯 Rust 零拷贝快路径，
    /// 设 `QINGJIAN_NEURAL_DEVICE=metal` 或 `candle` 时走 candle 后端。
    pub fn load(dir: &Path) -> Result<Self, NeuralError> {
        let force_candle = std::env::var("QINGJIAN_NEURAL_DEVICE")
            .ok()
            .is_some_and(|v| v.eq_ignore_ascii_case("metal") || v.eq_ignore_ascii_case("candle"));
        let forward: Box<dyn Forward> = if !force_candle {
            Box::new(CpuForward::load(dir)?)
        } else {
            Box::new(CandleForward::load(dir)?)
        };
        Self::with_forward(dir, forward)
    }

    /// int8 ONNX 版：`runtime` 是 ONNX Runtime 动态库（`onnxruntime.dll`），CPU 跑 `threads` 个线程。
    #[cfg(feature = "zhiyi-onnx")]
    pub fn load_onnx(dir: &Path, runtime: &Path, threads: usize) -> Result<Self, NeuralError> {
        let forward = onnx_forward::OnnxForward::load(dir, runtime, threads)?;
        Self::with_forward(dir, Box::new(forward))
    }

    fn with_forward(dir: &Path, forward: Box<dyn Forward>) -> Result<Self, NeuralError> {
        let vocab: UnifiedVocab = read_json(&dir.join("unified_vocab.json"))?;
        let cfg_fmt: ConfigFormat = std::fs::read_to_string(dir.join("config.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let tokenizer = Tokenizer::load(&dir.join("tokenizer.json"))?;
        let chars: HashMap<char, u32> = vocab
            .chars
            .iter()
            .enumerate()
            .filter_map(|(i, text)| Some((text.chars().next()?, i as u32)))
            .collect();
        let compact = vocab.choice_compact || cfg_fmt.compact;
        let choice_context_tokens = if cfg_fmt.choice_context_tokens > 0 {
            cfg_fmt.choice_context_tokens
        } else if vocab.choice_context_tokens > 0 {
            vocab.choice_context_tokens
        } else {
            128
        };
        let (family, profile) = profile::resolve(dir, compact, choice_context_tokens);
        tracing::debug!(?family, ?profile, "zhiyi model profile resolved");
        let next_context_tokens = cfg_fmt
            .next_word
            .as_ref()
            .map(|nw| nw.context_tokens)
            .filter(|&n| n > 0)
            .unwrap_or(choice_context_tokens);
        let compose_context_tokens = if cfg_fmt.composition_context_tokens > 0 {
            cfg_fmt.composition_context_tokens
        } else if choice_context_tokens <= 32 {
            // Mini 1212 的整句前文上限 39 token（32 上文 + 7 前缀）
            39
        } else if vocab.max_context_tokens > 0 {
            vocab.max_context_tokens
        } else {
            cfg_fmt.max_context_tokens
        };
        let context_prefix = if !vocab.context_prefix.is_empty() {
            vocab.context_prefix
        } else {
            cfg_fmt.context_prefix
        };
        Ok(Self {
            forward,
            tokenizer,
            units: vocab
                .units
                .iter()
                .enumerate()
                .map(|(i, name)| (name.clone(), i as u32))
                .collect(),
            letters: vocab.letters.chars().collect(),
            readings: Readings::new(&vocab.readings, &chars),
            chars: Arc::new(chars),
            format: Format {
                compact,
                context_prefix,
                choice_context_tokens,
                compose_context_tokens,
                next_context_tokens,
            },
            profile,
        })
    }

    /// 给 `candidates` 各打一个分（越大越合适）：`context` 是光标前的文字，`typed` 是敲的拼音或字母的单元
    /// （[`Self::align`] / [`Self::letter_units`]）。
    pub fn score(
        &self,
        context: &str,
        typed: &[u32],
        candidates: &[&str],
    ) -> Result<Vec<f32>, NeuralError> {
        let sequence = self.sequence(context, typed, candidates)?;
        self.forward.logits(&sequence)
    }

    /// 直接按 token 序列打分（测试向量用）。
    pub fn score_ids(
        &self,
        ids: &[u32],
        units: &[u32],
        markers: &[u32],
    ) -> Result<Vec<f32>, NeuralError> {
        self.forward.logits(&Sequence {
            ids: ids.to_vec(),
            units: units.to_vec(),
            markers: markers.to_vec(),
        })
    }

    /// 直接按 token 序列出字（测试向量用）：每个槽位一行原始 logits；`markers` 为空就是整句序列。
    pub fn char_logits_ids(
        &self,
        ids: &[u32],
        units: &[u32],
        markers: &[u32],
    ) -> Result<Option<Vec<Vec<f32>>>, NeuralError> {
        self.forward.char_logits(&Sequence {
            ids: ids.to_vec(),
            units: units.to_vec(),
            markers: markers.to_vec(),
        })
    }

    /// 当前模型对应的 Core 参数档案。
    pub fn profile(&self) -> ChoiceProfile {
        self.profile
    }

    pub fn char_index(&self) -> Arc<HashMap<char, u32>> {
        Arc::clone(&self.chars)
    }

    /// 按音节出字：每个音节一行、各字的 log 概率（列号见 [`Self::char_index`]）。只在这个音节读得出的字里做
    /// log softmax，读不出的字是负无穷；模型包没有读音表时对整张字表做。
    /// 模型没有 composition 头、有音节对不上输入单元时返回 `Ok(None)`。
    pub fn compose(
        &self,
        context: &str,
        syllables: &[(&str, bool)],
    ) -> Result<Option<Vec<Vec<f32>>>, NeuralError> {
        if self.chars.is_empty() || syllables.is_empty() {
            return Ok(None);
        }
        let mut typed = Vec::with_capacity(syllables.len());
        for (text, complete) in syllables {
            let name = format!("{}:{text}", if *complete { 'f' } else { 'p' });
            let Some(&unit) = self.units.get(&name) else {
                return Ok(None);
            };
            typed.push(unit);
        }
        let sequence = if self.format.compact || self.forward.uses_compose_prefix() {
            self.compose_sequence(context, &typed)
        } else {
            // 旧格式的选词头要至少一个候选标记，给一个空候选占位；composition 头只看拼音槽位
            self.sequence(context, &typed, &[""])?
        };
        let allowed_slots: Vec<Option<Vec<u32>>> = syllables
            .iter()
            .map(|(text, complete)| self.readings.allowed(text, *complete))
            .collect();
        let allowed_refs: Vec<Option<&[u32]>> =
            allowed_slots.iter().map(|opt| opt.as_deref()).collect();
        let Some(rows) = self.forward.char_logits_masked(&sequence, &allowed_refs)? else {
            return Ok(None);
        };
        if rows.len() != syllables.len() {
            return Ok(None);
        }
        Ok(Some(
            rows.iter()
                .zip(&allowed_slots)
                .map(|(row, allowed)| match allowed {
                    Some(allowed) => masked_log_softmax(row, allowed),
                    None => log_softmax(row),
                })
                .collect(),
        ))
    }

    /// 当前模型是否包含新一代解码器（`1212/1213/1214` 整句生成、LM 重排与续写）。
    pub fn has_decoder(&self) -> bool {
        self.forward.has_decoder()
    }

    /// 新一代知意解码器整句生成（`beam = 4`、返回最多 `top_k` 条整句文本，按得分从高到低）。
    /// 模型没有解码器、或任一音节无法对齐输入单元/读音表时返回空列表。
    pub fn compose_sentences(
        &self,
        context: &str,
        syllables: &[(&str, bool)],
        beam: usize,
        top_k: usize,
    ) -> Result<Vec<String>, NeuralError> {
        if !self.forward.has_decoder() || syllables.is_empty() {
            return Ok(Vec::new());
        }
        let mut typed = Vec::with_capacity(syllables.len());
        let mut allowed_chars = Vec::with_capacity(syllables.len());
        for &(text, complete) in syllables {
            let name = format!("{}:{text}", if complete { 'f' } else { 'p' });
            let Some(&unit) = self.units.get(&name) else {
                return Ok(Vec::new());
            };
            let Some(chars) = self.readings.allowed_chars(text, complete) else {
                return Ok(Vec::new());
            };
            typed.push(unit);
            allowed_chars.push(chars);
        }
        let compose_seq = self.compose_sequence(context, &typed);
        let lm_context_ids = self.next_word_context_ids(context, None, false);
        let ranked = self.forward.decode_compose(
            &compose_seq,
            &lm_context_ids,
            &allowed_chars,
            beam,
            top_k,
        )?;
        Ok(ranked.into_iter().map(|(text, _)| text).collect())
    }

    /// 新一代知意解码器续写 / 标点预测：返回 `(词或标点, logp)`。
    pub fn next_words(
        &self,
        left_context: &str,
        right_context: Option<&str>,
        options: NextWordOptions,
    ) -> Result<Vec<(String, f32)>, NeuralError> {
        if !self.forward.has_decoder() {
            return Ok(Vec::new());
        }
        let ids = self.next_word_context_ids(left_context, right_context, options.english);
        self.forward.decode_next_words(
            &ids,
            options.english,
            options.min_chars,
            options.word_mode,
            options.marks,
            options.top_k,
        )
    }

    fn encode(&self, text: &str) -> Vec<u32> {
        self.tokenizer.encode(text)
    }
}

fn log_softmax(logits: &[f32]) -> Vec<f32> {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = logits.iter().map(|&l| (l - max).exp()).sum();
    let log_sum = sum.ln();
    logits.iter().map(|&l| l - max - log_sum).collect()
}

/// 只在 `allowed` 这些列里做 log softmax，其余列为负无穷。
fn masked_log_softmax(logits: &[f32], allowed: &[u32]) -> Vec<f32> {
    let picked: Vec<f32> = allowed
        .iter()
        .filter_map(|&c| logits.get(c as usize).copied())
        .collect();
    let normalized = log_softmax(&picked);
    let mut out = vec![f32::NEG_INFINITY; logits.len()];
    for (&column, value) in allowed.iter().zip(normalized) {
        if let Some(slot) = out.get_mut(column as usize) {
            *slot = value;
        }
    }
    out
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, NeuralError> {
    let text = std::fs::read_to_string(path).map_err(|source| NeuralError::Io {
        path: path.to_owned(),
        source,
    })?;
    serde_json::from_str(&text).map_err(|source| NeuralError::Json {
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests;
