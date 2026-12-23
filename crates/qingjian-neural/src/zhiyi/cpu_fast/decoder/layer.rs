//! 解码器层实现：统一支持标准因果自注意力层、无自注意力轻量层（Flash 1213）
//! 以及带余弦交叉注意力与可学温度的轻量层（Pumpkin 1214）。

use crate::hanzhang::{axpy_f32, dot_f32};
use crate::zhiyi::cpu_fast::ops::{QLinearCpu, layer_norm_rows};
use crate::zhiyi::cpu_fast::q8_row::QuantScratch;

/// 温度上限 `ln(100)`（Pumpkin 1214 余弦交叉注意力）。
pub(super) const MAX_LOGIT_SCALE: f32 = 4.605_170_2;

/// 单层解码器的因果自注意力权重。
pub(super) struct SelfAttnCpu {
    pub norm1_w: Vec<f32>,
    pub norm1_b: Vec<f32>,
    pub in_proj: QLinearCpu,
    pub out_proj: QLinearCpu,
}

/// 单层解码器（标准层或轻量层）。
pub(super) struct DecoderLayerCpu {
    /// 轻量层为 `None`（跳过自注意力与 KV 缓存）。
    pub self_attn: Option<SelfAttnCpu>,

    pub norm2_w: Vec<f32>,
    pub norm2_b: Vec<f32>,

    /// `multihead_attn.in_proj` 的 Q 片段（`dim × dim`）。
    pub cross_q: QLinearCpu,

    /// `multihead_attn.in_proj` 的 K/V 片段（`2*dim × dim`），整段记忆一次性投影。
    pub cross_kv: QLinearCpu,

    pub cross_out: QLinearCpu,

    /// 余弦交叉注意力各头温度 `exp(min(logit_scale[h], ln 100))`；普通点积注意力为 `None`。
    pub cosine_scales: Option<Vec<f32>>,

    pub norm3_w: Vec<f32>,
    pub norm3_b: Vec<f32>,
    pub linear1: QLinearCpu,
    pub linear2: QLinearCpu,
    pub ffn_dim: usize,
}

/// 针对一次编码器记忆预计算好的单层交叉注意力 `(K, V)`（均为 `[heads, mem_len, head_dim]`）。
/// 余弦层的 `k` 已逐头单位化，步进时无需重复求范数。
pub(super) struct CrossKv {
    pub k: Vec<f32>,
    pub v: Vec<f32>,
    pub mem_len: usize,
}

/// 单条束搜索假设的自注意力 KV 缓存（仅为有自注意力的层分配）。
#[derive(Clone, Default)]
pub(super) struct SelfKvCache {
    /// 与 `layers` 同长；轻量层为空 `Vec`。非空层按 `[step, dim]` 顺序追加。
    pub k: Vec<Vec<f32>>,
    pub v: Vec<Vec<f32>>,
}

impl SelfKvCache {
    pub fn with_layers(count: usize) -> Self {
        Self {
            k: vec![Vec::new(); count],
            v: vec![Vec::new(); count],
        }
    }
}

/// 单步解码可复用缓冲，避免束搜索内层频繁堆分配。
#[derive(Default)]
pub(super) struct StepScratch {
    pub norm: Vec<f32>,
    pub qkv: Vec<f32>,
    pub attn: Vec<f32>,
    pub proj: Vec<f32>,
    pub ffn: Vec<f32>,
    pub scores: Vec<f32>,
    pub q_scratch: QuantScratch,
}

impl DecoderLayerCpu {
    /// 预计算整段记忆 `[mem_len, dim]` 在本层的交叉注意力 `(K, V)`。
    pub fn project_memory(
        &self,
        memory: &[f32],
        mem_len: usize,
        heads: usize,
        head_dim: usize,
        scratch: &mut QuantScratch,
    ) -> CrossKv {
        let dim = heads * head_dim;
        let mut kv_interleaved = vec![0f32; mem_len * 2 * dim];
        self.cross_kv
            .matmul_into(memory, mem_len, scratch, &mut kv_interleaved);

        let mut k = vec![0f32; heads * mem_len * head_dim];
        let mut v = vec![0f32; heads * mem_len * head_dim];
        let cosine = self.cosine_scales.is_some();

        for pos in 0..mem_len {
            let base = pos * 2 * dim;
            for h in 0..heads {
                let h_off = h * head_dim;
                let dst_off = (h * mem_len + pos) * head_dim;
                let k_dst = &mut k[dst_off..dst_off + head_dim];
                k_dst.copy_from_slice(&kv_interleaved[base + h_off..base + h_off + head_dim]);
                if cosine {
                    normalize_unit(k_dst);
                }
                v[dst_off..dst_off + head_dim].copy_from_slice(
                    &kv_interleaved[base + dim + h_off..base + dim + h_off + head_dim],
                );
            }
        }
        CrossKv { k, v, mem_len }
    }

    /// 推进一步（长度 1 的输入 `x: &mut [f32]`），就地更新 `x` 并将新 K/V 追加到 `kv`。
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &self,
        layer_idx: usize,
        x: &mut [f32],
        cross: &CrossKv,
        kv: &mut SelfKvCache,
        heads: usize,
        head_dim: usize,
        eps: f32,
        s: &mut StepScratch,
    ) {
        let dim = heads * head_dim;
        let inv_sqrt_hd = 1.0 / (head_dim as f32).sqrt();

        s.norm.resize(dim, 0.0);
        s.attn.resize(dim, 0.0);
        s.proj.resize(dim, 0.0);

        // 1) 因果自注意力（仅标准层）
        if let Some(sa) = &self.self_attn {
            layer_norm_rows(x, 1, dim, &sa.norm1_w, Some(&sa.norm1_b), eps, &mut s.norm);
            s.qkv.resize(3 * dim, 0.0);
            sa.in_proj
                .matmul_into(&s.norm, 1, &mut s.q_scratch, &mut s.qkv);
            let q = &s.qkv[..dim];
            let k_new = &s.qkv[dim..2 * dim];
            let v_new = &s.qkv[2 * dim..3 * dim];

            let k_hist = &mut kv.k[layer_idx];
            let v_hist = &mut kv.v[layer_idx];
            k_hist.extend_from_slice(k_new);
            v_hist.extend_from_slice(v_new);
            let steps = k_hist.len() / dim;

            s.attn.fill(0.0);
            s.scores.resize(steps, 0.0);
            for h in 0..heads {
                let h_off = h * head_dim;
                let q_h = &q[h_off..h_off + head_dim];
                let mut max_s = f32::NEG_INFINITY;
                for t in 0..steps {
                    let k_h = &k_hist[t * dim + h_off..t * dim + h_off + head_dim];
                    let val = dot_f32(q_h, k_h) * inv_sqrt_hd;
                    if val > max_s {
                        max_s = val;
                    }
                    s.scores[t] = val;
                }
                let sum = softmax_in_place(&mut s.scores, max_s);
                let inv_sum = 1.0 / sum;
                let dst = &mut s.attn[h_off..h_off + head_dim];
                for t in 0..steps {
                    let w = s.scores[t] * inv_sum;
                    let v_h = &v_hist[t * dim + h_off..t * dim + h_off + head_dim];
                    axpy_f32(dst, v_h, w);
                }
            }
            sa.out_proj
                .matmul_into(&s.attn, 1, &mut s.q_scratch, &mut s.proj);
            for i in 0..dim {
                x[i] += s.proj[i];
            }
        }

        // 2) 交叉注意力（点积或余弦归一化）
        layer_norm_rows(
            x,
            1,
            dim,
            &self.norm2_w,
            Some(&self.norm2_b),
            eps,
            &mut s.norm,
        );
        s.qkv.resize(dim, 0.0);
        self.cross_q
            .matmul_into(&s.norm, 1, &mut s.q_scratch, &mut s.qkv[..dim]);
        let mlen = cross.mem_len;
        s.attn.fill(0.0);
        s.scores.resize(mlen, 0.0);

        for h in 0..heads {
            let h_off = h * head_dim;
            let q_h = &mut s.qkv[h_off..h_off + head_dim];
            let scale = match &self.cosine_scales {
                Some(scales) => {
                    normalize_unit(q_h);
                    scales[h]
                }
                None => inv_sqrt_hd,
            };
            let k_base = h * mlen * head_dim;
            let v_base = h * mlen * head_dim;
            let mut max_s = f32::NEG_INFINITY;
            for j in 0..mlen {
                let k_j = &cross.k[k_base + j * head_dim..k_base + (j + 1) * head_dim];
                let val = dot_f32(q_h, k_j) * scale;
                if val > max_s {
                    max_s = val;
                }
                s.scores[j] = val;
            }
            let sum = softmax_in_place(&mut s.scores, max_s);
            let inv_sum = 1.0 / sum;
            let dst = &mut s.attn[h_off..h_off + head_dim];
            for j in 0..mlen {
                let w = s.scores[j] * inv_sum;
                let v_j = &cross.v[v_base + j * head_dim..v_base + (j + 1) * head_dim];
                axpy_f32(dst, v_j, w);
            }
        }
        self.cross_out
            .matmul_into(&s.attn, 1, &mut s.q_scratch, &mut s.proj);
        for i in 0..dim {
            x[i] += s.proj[i];
        }

        // 3) 前馈网络（ReLU）
        layer_norm_rows(
            x,
            1,
            dim,
            &self.norm3_w,
            Some(&self.norm3_b),
            eps,
            &mut s.norm,
        );
        s.ffn.resize(self.ffn_dim, 0.0);
        self.linear1
            .matmul_into(&s.norm, 1, &mut s.q_scratch, &mut s.ffn);
        for v in &mut s.ffn[..self.ffn_dim] {
            if *v < 0.0 {
                *v = 0.0;
            }
        }
        self.linear2
            .matmul_into(&s.ffn, 1, &mut s.q_scratch, &mut s.proj);
        for i in 0..dim {
            x[i] += s.proj[i];
        }
    }
}

#[inline]
fn normalize_unit(v: &mut [f32]) {
    let norm_sq = dot_f32(v, v);
    let inv = 1.0 / norm_sq.sqrt().max(1e-12);
    for x in v {
        *x *= inv;
    }
}

#[inline]
fn softmax_in_place(scores: &mut [f32], max_s: f32) -> f32 {
    let mut sum = 0.0f32;
    for s in scores.iter_mut() {
        let e = (*s - max_s).exp();
        *s = e;
        sum += e;
    }
    sum.max(1e-30)
}
