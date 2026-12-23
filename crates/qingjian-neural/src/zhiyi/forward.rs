use super::input::Sequence;
use crate::NeuralError;

/// 模型的前向：一条输入序列 → 每个候选标记一个分。分词、对齐与序列拼法共用，只有这一步不同。
pub(super) trait Forward: Send + Sync {
    fn logits(&self, sequence: &Sequence) -> Result<Vec<f32>, NeuralError>;

    /// composition 头：每个音节槽位一行字表大小的 logits；没有这个头的实现返回 `None`。
    fn char_logits(&self, _sequence: &Sequence) -> Result<Option<Vec<Vec<f32>>>, NeuralError> {
        Ok(None)
    }

    /// 带音节白名单的 composition 头：只计算 `allowed[slot]` 指定列（其余列可填负无穷），避免无谓的全字表点积。
    fn char_logits_masked(
        &self,
        sequence: &Sequence,
        allowed: &[Option<&[u32]>],
    ) -> Result<Option<Vec<Vec<f32>>>, NeuralError> {
        let _ = allowed;
        self.char_logits(sequence)
    }

    /// 整句前向是否原生接受无候选的 `<bos> 前缀+上文 <eos> <mask>×音节 <eos>` 序列。
    fn uses_compose_prefix(&self) -> bool {
        false
    }

    /// 新一代知意解码器是否可用（`1212/1213/1214` 整句生成、LM 重排与续写）。
    fn has_decoder(&self) -> bool {
        false
    }

    /// 解码器整句生成 + LM 重排：输入编码器整句序列、LM 上文序列、每个音节允许的汉字集合、束宽与返回条数。
    fn decode_compose(
        &self,
        _compose_seq: &Sequence,
        _lm_context_ids: &[u32],
        _allowed_chars: &[Vec<char>],
        _beam: usize,
        _top_k: usize,
    ) -> Result<Vec<(String, f32)>, NeuralError> {
        Ok(Vec::new())
    }

    /// 解码器续写与标点预测：输入上文块（含可选 `<mask>` 句中缺口）及约束选项，返回 `(词或标点, logp)`。
    fn decode_next_words(
        &self,
        _context_ids: &[u32],
        _english: bool,
        _min_chars: usize,
        _word_mode: bool,
        _marks: bool,
        _top_k: usize,
    ) -> Result<Vec<(String, f32)>, NeuralError> {
        Ok(Vec::new())
    }
}
