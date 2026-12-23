//! 新一代知意解码器整句生成（`compose`）与语言模型重排（`compose_lm`）。

use std::collections::{HashMap, HashSet};

use super::layer::{CrossKv, SelfKvCache, StepScratch};
use super::{DecoderCpu, log_sum_exp};
use crate::NeuralError;
use crate::zhiyi::cpu_fast::{CpuForward, CpuState};
use crate::zhiyi::input::Sequence;

/// 整句生成束搜索的最多解码步数（留 1 步给 `<eos>`）。
const MAX_COMPOSE_STEPS: usize = 21;

#[derive(Clone)]
struct ComposeHyp {
    score: f32,
    slot_ptr: usize,
    rows: Vec<u32>,
    text: String,
    kv: SelfKvCache,
}

impl DecoderCpu {
    /// 按拼音音节读音约束由解码器束搜索生成整句，并可选经同一解码器的 LM 模式重排。
    #[allow(clippy::too_many_arguments)]
    pub(in crate::zhiyi::cpu_fast) fn compose_sentences(
        &self,
        host: &CpuForward,
        compose_seq: &Sequence,
        lm_context_ids: &[u32],
        allowed_chars: &[Vec<char>],
        beam: usize,
        top_k: usize,
        state: &mut CpuState,
    ) -> Result<Vec<(String, f32)>, NeuralError> {
        let (Some(start_comp), Some(slot_in)) = (&self.start_comp, &self.slot_in) else {
            return Ok(Vec::new());
        };
        if allowed_chars.is_empty() || beam == 0 || top_k == 0 {
            return Ok(Vec::new());
        }
        let slot_positions: Vec<usize> = compose_seq
            .units
            .iter()
            .enumerate()
            .filter_map(|(i, &u)| (u != 0).then_some(i))
            .collect();
        let total_slots = slot_positions.len();
        if total_slots == 0 || total_slots != allowed_chars.len() {
            return Ok(Vec::new());
        }

        // 1) 编码器整句前向 + 解码器交叉注意力记忆缓存
        let h_enc = Self::encode_with_type(host, compose_seq, state)?;
        let t = compose_seq.ids.len();
        let enc_w = host.width;
        let first_sep = compose_seq
            .ids
            .iter()
            .position(|&id| id == host.sep_token)
            .unwrap_or(t.saturating_sub(1));
        let final_sep = t.saturating_sub(1);

        let mut scratch = StepScratch::default();
        let cross_kvs = self.build_cross_kv(
            host,
            &h_enc,
            t,
            &compose_seq.ids,
            first_sep,
            false,
            &mut scratch.q_scratch,
        )?;

        // 2) 一次性预计算 `slot_in(h_enc[p])`（含所有音节槽位与末尾 `<eos>` 槽位）
        let mut slot_h = Vec::with_capacity((total_slots + 1) * enc_w);
        for &p in &slot_positions {
            slot_h.extend_from_slice(&h_enc[p * enc_w..(p + 1) * enc_w]);
        }
        slot_h.extend_from_slice(&h_enc[final_sep * enc_w..(final_sep + 1) * enc_w]);
        let mut slot_embeds = vec![0f32; (total_slots + 1) * self.dim];
        slot_in.matmul_into(
            &slot_h,
            total_slots + 1,
            &mut scratch.q_scratch,
            &mut slot_embeds,
        );

        let allowed_sets: Vec<HashSet<char>> = allowed_chars
            .iter()
            .map(|list| list.iter().copied().collect())
            .collect();

        // 3) 受读音约束的束搜索
        let tok_view = host.tok_emb.view(&host.st)?;
        let max_steps = self.max_positions.min(MAX_COMPOSE_STEPS);
        let mut active = vec![ComposeHyp {
            score: 0.0,
            slot_ptr: 0,
            rows: Vec::new(),
            text: String::new(),
            kv: SelfKvCache::with_layers(self.layers.len()),
        }];
        let mut finished: HashMap<String, (f32, f32, Vec<u32>)> = HashMap::new();
        let mut step_input = vec![0f32; self.dim];
        let mut out_q = Vec::with_capacity(enc_w);

        for pos in 0..max_steps {
            if active.is_empty() {
                break;
            }
            let mut next_active: Vec<ComposeHyp> = Vec::new();
            for mut hyp in active {
                if hyp.slot_ptr >= total_slots {
                    // 所有音节写完后仅允许 `<eos>`，直接收尾合并同文本路径
                    let entry = finished.entry(hyp.text.clone()).or_insert((
                        f32::NEG_INFINITY,
                        f32::NEG_INFINITY,
                        Vec::new(),
                    ));
                    entry.0 = log_sum_exp(entry.0, hyp.score);
                    if hyp.score > entry.1 {
                        entry.1 = hyp.score;
                        entry.2 = hyp.rows;
                    }
                    continue;
                }

                let valid_tokens = self.matching_tokens(hyp.slot_ptr, total_slots, &allowed_sets);
                if valid_tokens.is_empty() {
                    continue;
                }

                if pos == 0 {
                    step_input.copy_from_slice(start_comp);
                } else {
                    let prev_row = *hyp.rows.last().expect("pos > 0 has previous token");
                    self.embed_token(prev_row, &tok_view, enc_w, &mut scratch, &mut step_input);
                }
                let slot_vec = &slot_embeds[hyp.slot_ptr * self.dim..(hyp.slot_ptr + 1) * self.dim];
                for i in 0..self.dim {
                    step_input[i] += slot_vec[i];
                }

                self.step_readout(
                    &step_input,
                    pos,
                    &cross_kvs,
                    &mut hyp.kv,
                    &mut scratch,
                    &mut out_q,
                );

                let candidate_rows: Vec<u32> = valid_tokens.iter().map(|&(r, _)| r).collect();
                let mut scored =
                    Self::log_probs_for_rows(&tok_view, &self.bias, &out_q, &candidate_rows);
                scored.sort_by(|a, b| b.1.total_cmp(&a.1));

                for (row, logp) in scored.into_iter().take(beam) {
                    let char_len = valid_tokens
                        .iter()
                        .find_map(|&(r, len)| (r == row).then_some(len))
                        .unwrap_or(1);
                    let mut next_hyp = hyp.clone();
                    next_hyp.score += logp;
                    next_hyp.slot_ptr += char_len;
                    next_hyp.rows.push(row);
                    next_hyp.text.push_str(&self.rows.text_zh[row as usize]);
                    if next_hyp.slot_ptr == total_slots {
                        let entry = finished.entry(next_hyp.text.clone()).or_insert((
                            f32::NEG_INFINITY,
                            f32::NEG_INFINITY,
                            Vec::new(),
                        ));
                        entry.0 = log_sum_exp(entry.0, next_hyp.score);
                        if next_hyp.score > entry.1 {
                            entry.1 = next_hyp.score;
                            entry.2 = next_hyp.rows;
                        }
                    } else {
                        next_active.push(next_hyp);
                    }
                }
            }
            next_active.sort_by(|a, b| b.score.total_cmp(&a.score));
            next_active.truncate(beam);
            active = next_active;
        }

        let mut results: Vec<(String, f32, Vec<u32>)> = finished
            .into_iter()
            .map(|(text, (sum_logp, _, best_rows))| (text, sum_logp, best_rows))
            .collect();
        results.sort_by(|a, b| b.1.total_cmp(&a.1));
        results.truncate(beam.max(top_k));

        // 4) 语言模型重排（`compose_lm`）：用解码器 LM 模式给每条候选整句打 `log P(sentence | context)`
        if results.len() > 1 && !lm_context_ids.is_empty() && self.lm_rerank_weight > 0.0 {
            let lm_seq = Sequence {
                ids: lm_context_ids.to_vec(),
                units: vec![0; lm_context_ids.len()],
                markers: Vec::new(),
            };
            let lm_h = Self::encode_with_type(host, &lm_seq, state)?;
            let lm_cross = self.build_cross_kv(
                host,
                &lm_h,
                lm_seq.ids.len(),
                &lm_seq.ids,
                lm_seq.ids.len().saturating_sub(1),
                false,
                &mut scratch.q_scratch,
            )?;
            let w = self.lm_rerank_weight;
            for (_, score, rows) in &mut results {
                let lm_logp = self.score_lm_rows(rows, &lm_cross, &tok_view, enc_w, &mut scratch);
                *score += w * lm_logp;
            }
            results.sort_by(|a, b| b.1.total_cmp(&a.1));
        }

        Ok(results
            .into_iter()
            .take(top_k)
            .map(|(text, score, _)| (text, score))
            .collect())
    }

    /// 找出所有能从 `slot_ptr` 起连续匹配 `allowed_sets[slot_ptr..]` 的 `(row, 字符数)`。
    fn matching_tokens(
        &self,
        slot_ptr: usize,
        total_slots: usize,
        allowed_sets: &[HashSet<char>],
    ) -> Vec<(u32, usize)> {
        let remaining = total_slots - slot_ptr;
        let mut out = Vec::new();
        for &first_ch in &allowed_sets[slot_ptr] {
            let Some(bucket) = self.rows.comp_by_first_char.get(&first_ch) else {
                continue;
            };
            for tok in bucket {
                let len = tok.chars.len();
                if len > remaining {
                    continue;
                }
                let ok = tok.chars[1..]
                    .iter()
                    .enumerate()
                    .all(|(offset, ch)| allowed_sets[slot_ptr + 1 + offset].contains(ch));
                if ok {
                    out.push((tok.row, len));
                }
            }
        }
        out
    }

    /// 用解码器 LM 模式对一整句的词元序列 `rows` 做 teacher-forcing 打分。
    fn score_lm_rows(
        &self,
        rows: &[u32],
        cross_kvs: &[CrossKv],
        tok_view: &crate::zhiyi::cpu_fast::ops::MmapView<'_>,
        enc_width: usize,
        scratch: &mut StepScratch,
    ) -> f32 {
        if rows.is_empty() || self.rows.comp_allow_zh.is_empty() {
            return 0.0;
        }
        let start_vec = self.start_lm.as_deref().unwrap_or(&self.start);
        let bias = self.bias_lm.as_deref().unwrap_or(&self.bias);
        let mut kv = SelfKvCache::with_layers(self.layers.len());
        let mut step_input = vec![0f32; self.dim];
        let mut out_q = Vec::with_capacity(enc_width);
        let mut total = 0.0f32;

        for (pos, &target_row) in rows.iter().enumerate() {
            if pos >= self.max_positions {
                break;
            }
            if pos == 0 {
                step_input.copy_from_slice(start_vec);
            } else {
                self.embed_token(rows[pos - 1], tok_view, enc_width, scratch, &mut step_input);
            }
            self.step_readout(&step_input, pos, cross_kvs, &mut kv, scratch, &mut out_q);
            let probs = Self::log_probs_for_rows(tok_view, bias, &out_q, &self.rows.comp_allow_zh);
            if let Some(&(_, lp)) = probs.iter().find(|&&(r, _)| r == target_row) {
                total += lp;
            } else {
                total -= 15.0;
            }
        }
        total
    }
}
