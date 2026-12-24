//! 注音敲的声调对到整句的音节上。

use crate::Engine;

impl Engine {
    /// 注音每个音节敲的声调：`patterns` 就是当前输入解出来的那串音节（或其开头一段）时才给，
    /// 纠错、英文尾段等换过切分的给空，免得声调错位到别的音节上。
    pub(super) fn sentence_tones(
        &self,
        patterns: &[qingjian_dictionary::SyllablePattern<'_>],
    ) -> Vec<Option<u8>> {
        let Some(decoded) = self.decode(self.composition.scope()) else {
            return Vec::new();
        };
        let Some(segmentation) = decoded.segmentation() else {
            return Vec::new();
        };
        let aligned = patterns.len() <= segmentation.syllables.len()
            && patterns
                .iter()
                .zip(&segmentation.syllables)
                .all(|(pattern, syllable)| pattern.text == syllable.text);
        if aligned { decoded.tones() } else { Vec::new() }
    }
}
