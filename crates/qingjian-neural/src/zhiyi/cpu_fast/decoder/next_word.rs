//! 新一代知意解码器续写与标点预测（`next_words`）：支持中文 / 英文、词模式 / 含单字模式、标点模式与句中补全。

use std::collections::{HashMap, HashSet};

use super::layer::{SelfKvCache, StepScratch};
use super::{DecoderCpu, log_sum_exp};
use crate::NeuralError;
use crate::zhiyi::cpu_fast::{CpuForward, CpuState};
use crate::zhiyi::input::Sequence;

const NEXT_BEAM: usize = 8;

#[derive(Clone)]
struct NextHyp {
    score: f32,
    rows: Vec<u32>,
    is_mark: bool,
    kv: SelfKvCache,
}

impl DecoderCpu {
    /// 续写 / 标点束搜索：`context_ids` 为 `<bos> 上文 <eos>`（或句中补全 `<bos> 左文 <mask> 右文 <eos>`）。
    #[allow(clippy::too_many_arguments)]
    pub(in crate::zhiyi::cpu_fast) fn next_words(
        &self,
        host: &CpuForward,
        context_ids: &[u32],
        english: bool,
        min_chars: usize,
        word_mode: bool,
        marks: bool,
        top_k: usize,
        state: &mut CpuState,
    ) -> Result<Vec<(String, f32)>, NeuralError> {
        if context_ids.is_empty() || top_k == 0 {
            return Ok(Vec::new());
        }
        let seq = Sequence {
            ids: context_ids.to_vec(),
            units: vec![0; context_ids.len()],
            markers: Vec::new(),
        };
        let h_enc = Self::encode_with_type(host, &seq, state)?;
        let (gap, has_right) = match context_ids.iter().position(|&id| id == host.mask_token) {
            Some(mask_pos) => (mask_pos, true),
            None => (context_ids.len().saturating_sub(1), false),
        };

        let mut scratch = StepScratch::default();
        let cross_kvs = self.build_cross_kv(
            host,
            &h_enc,
            context_ids.len(),
            context_ids,
            gap,
            has_right,
            &mut scratch.q_scratch,
        )?;

        let start_vec = if word_mode {
            self.start_word.as_deref().unwrap_or(&self.start)
        } else {
            &self.start
        };
        let end = self.end_row;
        let mark_set: HashSet<u32> = if english {
            self.rows.en_marks.iter().copied().collect()
        } else {
            self.rows.zh_marks.iter().copied().collect()
        };

        let mut step0_rows: Vec<u32> = if english {
            self.rows.en_start.clone()
        } else {
            self.rows.zh_words.clone()
        };
        if marks {
            if english {
                step0_rows.extend_from_slice(&self.rows.en_marks);
            } else {
                step0_rows.extend_from_slice(&self.rows.zh_marks);
            }
        }
        let mut cont_rows: Vec<u32> = if english {
            let mut r = self.rows.en_cont.clone();
            r.push(end);
            r
        } else {
            let mut r = self.rows.zh_words.clone();
            if marks {
                r.extend_from_slice(&self.rows.zh_marks);
            }
            r.push(end);
            r
        };
        if step0_rows.is_empty() {
            return Ok(Vec::new());
        }
        cont_rows.sort_unstable();
        cont_rows.dedup();

        let tok_view = host.tok_emb.view(&host.st)?;
        let enc_w = host.width;
        let max_steps = (self.max_word_tokens + 1).min(self.max_positions);
        let mut active = vec![NextHyp {
            score: 0.0,
            rows: Vec::new(),
            is_mark: false,
            kv: SelfKvCache::with_layers(self.layers.len()),
        }];
        let mut finished: HashMap<String, f32> = HashMap::new();
        let mut step_input = vec![0f32; self.dim];
        let mut out_q = Vec::with_capacity(enc_w);

        for pos in 0..max_steps {
            if active.is_empty() {
                break;
            }
            let mut next_active: Vec<NextHyp> = Vec::new();
            for mut hyp in active {
                if hyp.is_mark || pos == self.max_word_tokens {
                    // 标点单 token 成单元，或已达词元上限：仅允许结束
                    if let Some(text) =
                        self.format_next_text(&hyp.rows, english, min_chars, hyp.is_mark)
                    {
                        let entry = finished.entry(text).or_insert(f32::NEG_INFINITY);
                        *entry = log_sum_exp(*entry, hyp.score);
                    }
                    continue;
                }

                if pos == 0 {
                    step_input.copy_from_slice(start_vec);
                } else {
                    let prev = *hyp.rows.last().expect("pos > 0");
                    self.embed_token(prev, &tok_view, enc_w, &mut scratch, &mut step_input);
                }
                self.step_readout(
                    &step_input,
                    pos,
                    &cross_kvs,
                    &mut hyp.kv,
                    &mut scratch,
                    &mut out_q,
                );

                let allowed = if pos == 0 { &step0_rows } else { &cont_rows };
                let mut scored = Self::log_probs_for_rows(&tok_view, &self.bias, &out_q, allowed);
                // 标点只允许出现在第一步，后续步参与归一化后剔除
                if pos > 0 && marks && !english {
                    scored.retain(|(r, _)| !mark_set.contains(r));
                }
                scored.sort_by(|a, b| b.1.total_cmp(&a.1));

                for (row, logp) in scored.into_iter().take(NEXT_BEAM) {
                    if row == end {
                        if let Some(text) =
                            self.format_next_text(&hyp.rows, english, min_chars, hyp.is_mark)
                        {
                            let entry = finished.entry(text).or_insert(f32::NEG_INFINITY);
                            *entry = log_sum_exp(*entry, hyp.score + logp);
                        }
                        continue;
                    }
                    let mut next_hyp = hyp.clone();
                    next_hyp.score += logp;
                    next_hyp.is_mark = pos == 0 && mark_set.contains(&row);
                    next_hyp.rows.push(row);
                    next_active.push(next_hyp);
                }
            }
            next_active.sort_by(|a, b| b.score.total_cmp(&a.score));
            next_active.truncate(NEXT_BEAM);

            // 剪枝早停：已收满 top_k 条且无开放假设优于第 top_k 条
            if finished.len() >= top_k {
                let mut vals: Vec<f32> = finished.values().copied().collect();
                vals.sort_by(|a, b| b.total_cmp(a));
                let cutoff = vals[top_k - 1];
                if next_active.first().is_none_or(|h| h.score <= cutoff) {
                    break;
                }
            }
            active = next_active;
        }

        let mut out: Vec<(String, f32)> = finished.into_iter().collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out.truncate(top_k);
        Ok(out)
    }

    fn format_next_text(
        &self,
        rows: &[u32],
        english: bool,
        min_chars: usize,
        is_mark: bool,
    ) -> Option<String> {
        if rows.is_empty() {
            return None;
        }
        let mut text = String::new();
        for &r in rows {
            let piece = if english {
                self.rows.text_en.get(r as usize)
            } else {
                self.rows.text_zh.get(r as usize)
            }?;
            text.push_str(piece);
        }
        let cleaned = if english {
            text.trim().to_owned()
        } else {
            text
        };
        let char_count = cleaned.chars().count();
        if char_count == 0 || (!is_mark && char_count < min_chars) {
            return None;
        }
        Some(cleaned)
    }
}
