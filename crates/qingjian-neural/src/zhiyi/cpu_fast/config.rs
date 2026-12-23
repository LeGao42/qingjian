//! 知意模型包 `config.json` 里 CPU 快路径要读的字段。

use std::collections::HashMap;

use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Config {
    #[serde(default)]
    pub(super) name: String,
    pub(super) encoder: EncoderConfig,
    pub(super) head: HeadConfig,
    #[serde(default)]
    pub(super) prefix_mask: bool,
    #[serde(default)]
    pub(super) shared_head: bool,
    #[serde(default)]
    pub(super) compact: bool,
    #[serde(default)]
    pub(super) tokens: TokensConfig,
    #[serde(default)]
    pub(super) ngram: Option<NGramConfig>,
    #[serde(default)]
    pub(super) next_word: Option<NextWordConfig>,
    #[serde(default)]
    pub(super) q4_0: HashMap<String, Vec<usize>>,
}

#[derive(Deserialize)]
pub(super) struct EncoderConfig {
    pub(super) layer_types: Vec<String>,
    pub(super) hidden_size: usize,
    pub(super) intermediate_size: usize,
    #[serde(default)]
    pub(super) head_count: usize,
    #[serde(default = "default_window")]
    pub(super) sliding_window: usize,
    #[serde(default = "default_rope_theta")]
    pub(super) rope_theta: f64,
    #[serde(default = "default_eps")]
    pub(super) layer_norm_epsilon: f32,
    #[serde(default, rename = "loop")]
    pub(super) loop_cfg: Option<LoopConfig>,
}

/// 循环编码器配置（如 `zhen-mini-1212`：4 层相同权重连续跑 2 遍，第 2 遍层 0 接 `loop_norm.0`）。
#[derive(Deserialize)]
pub(super) struct LoopConfig {
    #[serde(default = "default_passes")]
    pub(super) passes: usize,
}

#[derive(Deserialize)]
pub(super) struct HeadConfig {
    pub(super) block_count: usize,
    #[serde(default = "default_eps")]
    pub(super) layer_norm_epsilon: f32,
}

#[derive(Deserialize)]
pub(super) struct TokensConfig {
    #[serde(default = "default_sep")]
    pub(super) sep: u32,
    #[serde(default = "default_mask")]
    pub(super) mask: u32,
}

impl Default for TokensConfig {
    fn default() -> Self {
        Self {
            sep: default_sep(),
            mask: default_mask(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct NGramConfig {
    pub(super) rows: i64,
    #[serde(default)]
    pub(super) decoder: Option<NGramDecoderConfig>,
}

/// 解码器侧 4 槽 n-gram 记忆键配置。
#[derive(Deserialize, Default)]
pub(super) struct NGramDecoderConfig {
    #[serde(default)]
    pub(super) salt_offset: i64,
    /// `true` 时走 `ngram.idmap` 映射回 256k 词表 id（Feather 1212）；`false` 时直接按原 token id（Mini / Flash / Pumpkin）。
    #[serde(default)]
    pub(super) old_ids: bool,
}

/// 新一代知意解码器配置（整句生成 + LM 重排 + 续写/标点）。
#[derive(Deserialize)]
pub(super) struct NextWordConfig {
    pub(super) dim: usize,
    pub(super) block_count: usize,
    pub(super) head_count: usize,
    #[serde(default = "default_eps")]
    pub(super) layer_norm_epsilon: f32,
    #[serde(default = "default_max_positions")]
    pub(super) max_positions: usize,
    pub(super) output_rows: usize,
    #[serde(default = "default_sep")]
    pub(super) end_row: u32,
    #[serde(default = "default_max_word_tokens")]
    pub(super) max_word_tokens: usize,
    #[serde(default)]
    pub(super) rows_file: Option<String>,
    /// 无自注意力、仅交叉注意力 + FFN 的轻量层下标（Flash 1213 为 `[4, 5]`，Pumpkin 1214 为 `[4, 5, 6, 7]`）。
    #[serde(default)]
    pub(super) light_layers: Vec<usize>,
    /// 轻量层交叉注意力变体；含 `"cosine"` 时启用余弦归一化注意力 + 可学温度 `logit_scale`。
    #[serde(default)]
    pub(super) light_cross_attention: Option<String>,
}

pub(super) fn default_window() -> usize {
    64
}
pub(super) fn default_rope_theta() -> f64 {
    160_000.0
}
pub(super) fn default_eps() -> f32 {
    1e-5
}
pub(super) fn default_sep() -> u32 {
    1
}
pub(super) fn default_mask() -> u32 {
    4
}
pub(super) fn default_passes() -> usize {
    1
}
pub(super) fn default_max_positions() -> usize {
    22
}
pub(super) fn default_max_word_tokens() -> usize {
    6
}
