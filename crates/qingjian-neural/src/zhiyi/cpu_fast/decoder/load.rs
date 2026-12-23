//! 从 safetensors 与 `next_rows.json` 加载新一代知意解码器权重。

use std::path::Path;

use candle_core::safetensors::MmapedSafetensors;

use super::DecoderCpu;
use super::layer::{DecoderLayerCpu, MAX_LOGIT_SCALE, SelfAttnCpu};
use super::rows::NextRows;
use crate::NeuralError;
use crate::zhiyi::cpu_fast::config::{Config, NextWordConfig};
use crate::zhiyi::cpu_fast::ops::{QLinearCpu, read_f32_vec};

impl DecoderCpu {
    /// 尝试加载解码器；旧模型没有 `next_word` 配置或缺少 `next_rows.json` / `next.mem_in.0.weight` 时返回 `Ok(None)`。
    pub fn try_load(
        dir: &Path,
        st: &MmapedSafetensors,
        config: &Config,
    ) -> Result<Option<Self>, NeuralError> {
        let Some(cfg) = config.next_word.as_ref() else {
            return Ok(None);
        };
        if st.get("next.mem_in.0.weight").is_err() || st.get("next.start").is_err() {
            return Ok(None);
        }
        let rows_name = cfg.rows_file.as_deref().unwrap_or("next_rows.json");
        let rows_path = dir.join(rows_name);
        if !rows_path.is_file() {
            return Ok(None);
        }
        let rows = NextRows::load(&rows_path, cfg.output_rows)?;
        let decoder = load_weights(st, config, cfg, rows)?;
        Ok(Some(decoder))
    }
}

fn load_weights(
    st: &MmapedSafetensors,
    config: &Config,
    cfg: &NextWordConfig,
    rows: NextRows,
) -> Result<DecoderCpu, NeuralError> {
    let dim = cfg.dim;
    let heads = cfg.head_count;
    if heads == 0 || !dim.is_multiple_of(heads) {
        return Err(NeuralError::Corrupt("invalid decoder head configuration"));
    }
    let head_dim = dim / heads;
    let q4_0 = &config.q4_0;

    let mem_in_linear =
        QLinearCpu::load(st, "next.mem_in.0.weight", Some("next.mem_in.0.bias"), q4_0)?;
    let mem_in_norm_w = read_f32_vec(st, "next.mem_in.1.weight")?;
    let mem_in_norm_b = read_f32_vec(st, "next.mem_in.1.bias")?;

    let (mem_proj, mem_norm_w, mem_norm_b, mem_type) = if st.get("next.mem_proj.weight").is_ok() {
        (
            Some(QLinearCpu::load(
                st,
                "next.mem_proj.weight",
                Some("next.mem_proj.bias"),
                q4_0,
            )?),
            read_f32_vec(st, "next.mem_norm.weight")?,
            read_f32_vec(st, "next.mem_norm.bias")?,
            read_f32_vec(st, "next.mem_type")?,
        )
    } else {
        (None, Vec::new(), Vec::new(), Vec::new())
    };

    let tok_in = QLinearCpu::load(st, "next.tok_in.weight", Some("next.tok_in.bias"), q4_0)?;
    let start = read_f32_vec(st, "next.start")?;
    let start_word = st
        .get("next.start_word")
        .ok()
        .map(|_| read_f32_vec(st, "next.start_word"))
        .transpose()?;
    let start_comp = st
        .get("next.start_comp")
        .ok()
        .map(|_| read_f32_vec(st, "next.start_comp"))
        .transpose()?;
    let start_lm = st
        .get("next.start_lm")
        .ok()
        .map(|_| read_f32_vec(st, "next.start_lm"))
        .transpose()?;
    let slot_in = st
        .get("next.slot_in.weight")
        .ok()
        .map(|_| QLinearCpu::load(st, "next.slot_in.weight", Some("next.slot_in.bias"), q4_0))
        .transpose()?;
    let pos_emb = read_f32_vec(st, "next.pos.weight")?;

    let use_cosine = cfg
        .light_cross_attention
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains("cosine"));

    let mut layers = Vec::with_capacity(cfg.block_count);
    for i in 0..cfg.block_count {
        let p = format!("next.layers.{i}");
        let is_light = cfg.light_layers.contains(&i)
            || st.get(&format!("{p}.self_attn.in_proj_weight")).is_err();
        let self_attn = if is_light {
            None
        } else {
            Some(SelfAttnCpu {
                norm1_w: read_f32_vec(st, &format!("{p}.norm1.weight"))?,
                norm1_b: read_f32_vec(st, &format!("{p}.norm1.bias"))?,
                in_proj: QLinearCpu::load(
                    st,
                    &format!("{p}.self_attn.in_proj_weight"),
                    Some(&format!("{p}.self_attn.in_proj_bias")),
                    q4_0,
                )?,
                out_proj: QLinearCpu::load(
                    st,
                    &format!("{p}.self_attn.out_proj.weight"),
                    Some(&format!("{p}.self_attn.out_proj.bias")),
                    q4_0,
                )?,
            })
        };

        let cross_w = format!("{p}.multihead_attn.in_proj_weight");
        let cross_b = format!("{p}.multihead_attn.in_proj_bias");
        let cross_q = QLinearCpu::load_row_range(st, &cross_w, Some(&cross_b), 0, dim, q4_0)?;
        let cross_kv =
            QLinearCpu::load_row_range(st, &cross_w, Some(&cross_b), dim, 2 * dim, q4_0)?;
        let cross_out = QLinearCpu::load(
            st,
            &format!("{p}.multihead_attn.out_proj.weight"),
            Some(&format!("{p}.multihead_attn.out_proj.bias")),
            q4_0,
        )?;

        let scale_name = format!("{p}.multihead_attn.logit_scale");
        let cosine_scales = if (is_light && use_cosine) || st.get(&scale_name).is_ok() {
            let raw = read_f32_vec(st, &scale_name)?;
            if raw.len() != heads {
                return Err(NeuralError::Corrupt("decoder logit_scale length mismatch"));
            }
            Some(
                raw.into_iter()
                    .map(|s| s.min(MAX_LOGIT_SCALE).exp())
                    .collect(),
            )
        } else {
            None
        };

        let linear1 = QLinearCpu::load(
            st,
            &format!("{p}.linear1.weight"),
            Some(&format!("{p}.linear1.bias")),
            q4_0,
        )?;
        let ffn_dim = linear1.weight.rows();
        let linear2 = QLinearCpu::load(
            st,
            &format!("{p}.linear2.weight"),
            Some(&format!("{p}.linear2.bias")),
            q4_0,
        )?;

        layers.push(DecoderLayerCpu {
            self_attn,
            norm2_w: read_f32_vec(st, &format!("{p}.norm2.weight"))?,
            norm2_b: read_f32_vec(st, &format!("{p}.norm2.bias"))?,
            cross_q,
            cross_kv,
            cross_out,
            cosine_scales,
            norm3_w: read_f32_vec(st, &format!("{p}.norm3.weight"))?,
            norm3_b: read_f32_vec(st, &format!("{p}.norm3.bias"))?,
            linear1,
            linear2,
            ffn_dim,
        });
    }

    let out_norm_w = read_f32_vec(st, "next.out.0.weight")?;
    let out_norm_b = read_f32_vec(st, "next.out.0.bias")?;
    let out_linear = QLinearCpu::load(st, "next.out.1.weight", Some("next.out.1.bias"), q4_0)?;
    let bias = read_f32_vec(st, "next.bias")?;
    let bias_lm = st
        .get("next.bias_lm")
        .ok()
        .map(|_| read_f32_vec(st, "next.bias_lm"))
        .transpose()?;

    let (ngram_salt_offset, ngram_use_idmap) = config
        .ngram
        .as_ref()
        .and_then(|ng| ng.decoder.as_ref())
        .map(|d| (d.salt_offset, d.old_ids))
        .unwrap_or((0, false));

    let lm_rerank_weight = default_lm_rerank_weight(&config.name);

    Ok(DecoderCpu {
        dim,
        heads,
        head_dim,
        eps: cfg.layer_norm_epsilon,
        max_positions: cfg.max_positions,
        end_row: cfg.end_row,
        max_word_tokens: cfg.max_word_tokens.max(1),
        mem_in_linear,
        mem_in_norm_w,
        mem_in_norm_b,
        mem_proj,
        mem_norm_w,
        mem_norm_b,
        mem_type,
        tok_in,
        start,
        start_word,
        start_comp,
        start_lm,
        slot_in,
        pos_emb,
        layers,
        out_norm_w,
        out_norm_b,
        out_linear,
        bias,
        bias_lm,
        rows,
        ngram_salt_offset,
        ngram_use_idmap,
        lm_rerank_weight,
    })
}

/// 各代知意模型官方推荐的 `compose_lm` 简体语言模型重排权重。
fn default_lm_rerank_weight(model_name: &str) -> f32 {
    let lower = model_name.to_ascii_lowercase();
    if lower.contains("mini") {
        1.0
    } else if lower.contains("feather") {
        0.5
    } else {
        0.4
    }
}
