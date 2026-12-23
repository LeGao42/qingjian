//! 解码器记忆构造：把编码器输出 `h = enc_out + type_emb[0]` 投影到解码器维度，
//! 追加 4 个共享 n-gram 记忆位置，并一次性算好各层的交叉注意力 `(K, V)`。

use super::DecoderCpu;
use super::layer::CrossKv;
use crate::NeuralError;
use crate::zhiyi::cpu_fast::CpuForward;
use crate::zhiyi::cpu_fast::ops::layer_norm_rows;
use crate::zhiyi::cpu_fast::q8_row::QuantScratch;

impl DecoderCpu {
    /// 从编码器隐态 `h_enc`（形状 `[t, enc_width]`，已加 `type_emb[0]`）构造解码器交叉注意力缓存。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_cross_kv(
        &self,
        host: &CpuForward,
        h_enc: &[f32],
        t: usize,
        ids: &[u32],
        gap: usize,
        has_right: bool,
        scratch: &mut QuantScratch,
    ) -> Result<Vec<CrossKv>, NeuralError> {
        let dim = self.dim;
        let extra = usize::from(self.mem_proj.is_some() && host.ngram.is_some()) * 4;
        let mem_len = t + extra;

        let mut projected = vec![0f32; t * dim];
        self.mem_in_linear
            .matmul_into(h_enc, t, scratch, &mut projected);

        let mut memory = vec![0f32; mem_len * dim];
        layer_norm_rows(
            &projected,
            t,
            dim,
            &self.mem_in_norm_w,
            Some(&self.mem_in_norm_b),
            self.eps,
            &mut memory[..t * dim],
        );

        if extra == 4
            && let (Some(mem_proj), Some(ngram)) = (&self.mem_proj, &host.ngram)
        {
            let ng_rows = ngram.decoder_rows(
                &host.st,
                ids,
                gap,
                has_right,
                self.ngram_salt_offset,
                self.ngram_use_idmap,
            )?;
            let mut ng_flat = [0f32; 4 * 64];
            for (j, row) in ng_rows.iter().enumerate() {
                ng_flat[j * 64..(j + 1) * 64].copy_from_slice(row);
            }
            let mut ng_proj = vec![0f32; 4 * dim];
            mem_proj.matmul_into(&ng_flat, 4, scratch, &mut ng_proj);
            for j in 0..4 {
                let dst = &mut ng_proj[j * dim..(j + 1) * dim];
                let typ = &self.mem_type[j * dim..(j + 1) * dim];
                for i in 0..dim {
                    dst[i] += typ[i];
                }
            }
            layer_norm_rows(
                &ng_proj,
                4,
                dim,
                &self.mem_norm_w,
                Some(&self.mem_norm_b),
                self.eps,
                &mut memory[t * dim..],
            );
        }

        let cross_kvs = self
            .layers
            .iter()
            .map(|layer| layer.project_memory(&memory, mem_len, self.heads, self.head_dim, scratch))
            .collect();
        Ok(cross_kvs)
    }
}
