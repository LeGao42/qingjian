//! 新一代知意解码器（`zhen-mini-1212` / `zhen-feather-1212` / `ml-flash-1213` / `ml-pumpkin-1214`）：
//! 同一套权重支持整句生成 + LM 重排（`compose_sentences`）与续写 / 标点预测（`next_words`）。

mod compose;
mod layer;
mod load;
mod memory;
mod next_word;
mod rows;

use rayon::prelude::{IntoParallelRefIterator, ParallelIterator};

use self::layer::{CrossKv, DecoderLayerCpu, SelfKvCache, StepScratch};
use self::rows::NextRows;
use crate::NeuralError;
use crate::zhiyi::cpu_fast::ops::{MmapView, QLinearCpu, layer_norm_rows};
use crate::zhiyi::cpu_fast::{CpuForward, CpuState};
use crate::zhiyi::input::Sequence;

/// 新一代知意模型的 CPU 解码器。
pub(super) struct DecoderCpu {
    dim: usize,
    heads: usize,
    head_dim: usize,
    eps: f32,
    max_positions: usize,
    end_row: u32,
    max_word_tokens: usize,

    mem_in_linear: QLinearCpu,
    mem_in_norm_w: Vec<f32>,
    mem_in_norm_b: Vec<f32>,

    mem_proj: Option<QLinearCpu>,
    mem_norm_w: Vec<f32>,
    mem_norm_b: Vec<f32>,
    mem_type: Vec<f32>,

    tok_in: QLinearCpu,
    start: Vec<f32>,
    start_word: Option<Vec<f32>>,
    start_comp: Option<Vec<f32>>,
    start_lm: Option<Vec<f32>>,
    slot_in: Option<QLinearCpu>,
    pos_emb: Vec<f32>,

    layers: Vec<DecoderLayerCpu>,
    out_norm_w: Vec<f32>,
    out_norm_b: Vec<f32>,
    out_linear: QLinearCpu,
    bias: Vec<f32>,
    bias_lm: Option<Vec<f32>>,

    rows: NextRows,
    ngram_salt_offset: i64,
    ngram_use_idmap: bool,
    lm_rerank_weight: f32,
}

impl DecoderCpu {
    /// 跑一遍完整编码器并加上 `type_emb[0]`，返回形状 `[t, enc_width]` 的隐态。
    fn encode_with_type(
        host: &CpuForward,
        sequence: &Sequence,
        state: &mut CpuState,
    ) -> Result<Vec<f32>, NeuralError> {
        let t = sequence.ids.len();
        let w = host.width;
        let first_sep = sequence.ids.iter().position(|&id| id == host.sep_token);
        let block = host.prefix_mask.then(|| first_sep.map_or(t, |s| s + 1));
        host.embed_range(
            &sequence.ids,
            &sequence.units,
            &sequence.markers,
            0,
            t,
            state,
        )?;
        host.run_encoder(t, 0, block, None, 0, None, state);
        let mut h = state.x[..t * w].to_vec();
        for pos in 0..t {
            let dst = &mut h[pos * w..(pos + 1) * w];
            for i in 0..w {
                dst[i] += host.type_emb_choice[i];
            }
        }
        Ok(h)
    }

    /// 将解码器单个输入向量 `input`（长度 `dim`）加上 `pos` 位置嵌入，过全部解码层与输出投影，
    /// 返回与 `tok_embeddings` 同宽的读出查询向量 `out_q`（长度 `enc_width`）。
    #[allow(clippy::too_many_arguments)]
    fn step_readout(
        &self,
        input: &[f32],
        pos: usize,
        cross_kvs: &[CrossKv],
        kv: &mut SelfKvCache,
        scratch: &mut StepScratch,
        out_q: &mut Vec<f32>,
    ) {
        let dim = self.dim;
        let pos_clamped = pos.min(self.max_positions.saturating_sub(1));
        let mut x = vec![0f32; dim];
        let pos_slice = &self.pos_emb[pos_clamped * dim..(pos_clamped + 1) * dim];
        for i in 0..dim {
            x[i] = input[i] + pos_slice[i];
        }
        for (layer_idx, layer) in self.layers.iter().enumerate() {
            layer.step(
                layer_idx,
                &mut x,
                &cross_kvs[layer_idx],
                kv,
                self.heads,
                self.head_dim,
                self.eps,
                scratch,
            );
        }
        scratch.norm.resize(dim, 0.0);
        layer_norm_rows(
            &x,
            1,
            dim,
            &self.out_norm_w,
            Some(&self.out_norm_b),
            self.eps,
            &mut scratch.norm,
        );
        let out_dim = self.out_linear.weight.rows();
        out_q.resize(out_dim, 0.0);
        self.out_linear
            .matmul_into(&scratch.norm, 1, &mut scratch.q_scratch, out_q);
    }

    /// 把输出行号 `row` 的 `tok_embeddings` 行向量经 `next.tok_in` 映射到解码器维度。
    fn embed_token(
        &self,
        row: u32,
        tok_view: &MmapView<'_>,
        enc_width: usize,
        scratch: &mut StepScratch,
        out: &mut [f32],
    ) {
        scratch.norm.resize(enc_width, 0.0);
        tok_view.row_into(row as usize, &mut scratch.norm[..enc_width]);
        self.tok_in
            .matmul_into(&scratch.norm[..enc_width], 1, &mut scratch.q_scratch, out);
    }

    /// 对 `allowed_rows` 计算 `out_q · tok_emb[r] + bias[r]` 并做 `log_softmax`，返回 `(row, logp)`。
    fn log_probs_for_rows(
        tok_view: &MmapView<'_>,
        bias: &[f32],
        out_q: &[f32],
        allowed_rows: &[u32],
    ) -> Vec<(u32, f32)> {
        if allowed_rows.is_empty() {
            return Vec::new();
        }
        let cols = out_q.len();
        let mut raw: Vec<(u32, f32)> =
            if allowed_rows.len() >= 2048 && rayon::current_num_threads() > 1 {
                allowed_rows
                    .par_iter()
                    .map_init(
                        || vec![0f32; cols],
                        |buf, &r| {
                            let b = bias.get(r as usize).copied().unwrap_or(0.0);
                            (r, tok_view.dot_row(r as usize, out_q, buf) + b)
                        },
                    )
                    .collect()
            } else {
                let mut buf = vec![0f32; cols];
                allowed_rows
                    .iter()
                    .map(|&r| {
                        let b = bias.get(r as usize).copied().unwrap_or(0.0);
                        (r, tok_view.dot_row(r as usize, out_q, &mut buf) + b)
                    })
                    .collect()
            };

        let max_v = raw
            .iter()
            .map(|&(_, v)| v)
            .fold(f32::NEG_INFINITY, f32::max);
        let sum_exp: f32 = raw.iter().map(|&(_, v)| (v - max_v).exp()).sum();
        let log_z = max_v + sum_exp.max(1e-30).ln();
        for (_, v) in &mut raw {
            *v -= log_z;
        }
        raw
    }
}

#[inline]
fn log_sum_exp(a: f32, b: f32) -> f32 {
    if a == f32::NEG_INFINITY {
        return b;
    }
    if b == f32::NEG_INFINITY {
        return a;
    }
    let m = a.max(b);
    m + ((a - m).exp() + (b - m).exp()).ln()
}
