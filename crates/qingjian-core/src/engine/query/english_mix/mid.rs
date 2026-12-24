//! 「拼音头 + 英文中段 + 拼音尾」的中英混输：`woyongrustxiedaima` → 我用rust写代码、
//! `yongdockerbushuhenfangbian` → 用Docker部署很方便。
//!
//! 仅在整段输入无法直接切成完整无残缺拼音时触发，避免对正常纯中文输入引入额外扫描开销；
//! 若整段也能靠简拼硬切成拼音，与纯拼音读法按静态语言模型比分后才胜出。

use std::time::{Duration, Instant};

use crate::engine::query::english_mix::{
    english_log_prob, is_known_acronym, is_two_letter_acronym, personal_english_bonus,
    plain_partial_omission_penalty,
};
use crate::engine::{
    ENGLISH_SWITCH_PENALTY, Learner, MIN_COMPLETION_LETTERS, MIN_ENGLISH_TAIL_HEAD_LETTERS,
    MIN_ENGLISH_TAIL_LETTERS, MIN_PINYIN_LIKE_TAIL_LETTERS,
};
use crate::english::adapt_mixed_case;
use crate::sentence::Conversion;
use crate::{Candidate, CandidateKind, CandidateList, Engine, Query, Timings, parser};

/// 句中英文混输扫描的最大作用域长度：覆盖整句常见长度，同时将枚举上限封死在常量级。
const MAX_MID_SCOPE_LEN: usize = 64;

/// 句中英文词的最长长度上限，防止无意义的超长切片枚举。
const MAX_MID_WORD_LEN: usize = 24;

/// 「拼音头 + 英文中段 + 拼音尾」的切法：`woyongrustxiedaima` 切成 `woyong` + `rust` + `xiedaima`。
/// 见 [`Engine::split_english_mid`]。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EnglishMid {
    /// 拼音头占作用域开头多少字节。
    pub head_len: usize,

    /// 拼音尾从作用域第几个字节开始（`head_len..tail_start` 是英文中段）。
    pub tail_start: usize,

    /// 英文中段对应的词，按词表写法（`rust` → rust、`github` → GitHub）。
    pub word: String,

    /// 整段字母也能读成拼音（含简拼）：两种读法要比分（[`Engine::mixed_mid_beats_plain`]）。
    pub competes: bool,

    /// 全拼下可与整段拼写纠错比分：至少四个字母，或为随包词表里的已知缩写。
    pub(in crate::engine) competes_with_correction: bool,

    /// 个人英文词表里的使用次数加成（nat），比分时叠在 `log_prob` 上。
    pub(in crate::engine) personal_bonus: f64,

    /// 这个英文词的静态 log 概率（按随包词表词频估），比分用。
    pub log_prob: f64,
}

impl Engine {
    /// 整段输入中间是不是夹了一个英文词、前后各接完整拼音：
    /// `woyongrustxiedaima` → 我用 + rust + 写代码；双拼同理。
    pub(crate) fn split_english_mid(&self, scope: &str) -> Option<EnglishMid> {
        let mid = self.exact_english_mid(scope)?;
        if self.shuangpin.is_none() && self.active_correction(scope).is_some() {
            return None;
        }
        Some(mid)
    }

    /// 与 [`Self::exact_english_tail`] 对称：不调 `active_correction`，供纠错比分阶段复用避免递归。
    pub(super) fn exact_english_mid(&self, scope: &str) -> Option<EnglishMid> {
        if !self.english_in_chinese
            || self.zhuyin
            || scope.len() < MIN_ENGLISH_TAIL_HEAD_LETTERS * 2 + MIN_ENGLISH_TAIL_LETTERS
            || scope.len() > MAX_MID_SCOPE_LEN
        {
            return None;
        }
        let shuangpin = self.shuangpin.as_deref();
        let valid_chars = match shuangpin {
            Some(layout) => scope.chars().all(|c| layout.is_key(c)),
            None => scope.bytes().all(|b| b.is_ascii_lowercase()),
        };
        if !valid_chars {
            return None;
        }
        let lists = self.english_lists();
        if lists.is_empty() {
            return None;
        }
        if self
            .english
            .as_ref()
            .is_some_and(|words| words.get(scope).is_some())
        {
            return None;
        }
        // 整段本身已是无残缺完整拼音时立刻早退：正常纯中文打字零额外循环开销，也不误拆干净中文整句。
        let full_is_clean = if shuangpin.is_some() {
            self.shuangpin_mixed_is_complete(scope)
        } else {
            self.is_fully_segmentable(scope)
        };
        if full_is_clean {
            return None;
        }
        if scope.len() >= MIN_COMPLETION_LETTERS
            && lists
                .iter()
                .any(|words| !words.complete(scope, 1).is_empty())
        {
            return None;
        }
        let personal = self.learner.user_english();
        let bundled = self.english.as_ref();
        let max_mid_len = (scope.len() - MIN_ENGLISH_TAIL_HEAD_LETTERS * 2).min(MAX_MID_WORD_LEN);
        let mut head_ok = [None; MAX_MID_SCOPE_LEN + 1];
        let mut tail_ok = [None; MAX_MID_SCOPE_LEN + 1];
        let mut competes: Option<bool> = None;

        for mid_len in (MIN_ENGLISH_TAIL_LETTERS..=max_mid_len).rev() {
            let max_head = scope.len() - mid_len - MIN_ENGLISH_TAIL_HEAD_LETTERS;
            for head_len in MIN_ENGLISH_TAIL_HEAD_LETTERS..=max_head {
                let tail_start = head_len + mid_len;
                let mid = &scope[head_len..tail_start];
                if !mid.bytes().all(|b| b.is_ascii_lowercase()) {
                    continue;
                }
                let Some(words) = lists.iter().find(|words| words.get(mid).is_some()) else {
                    continue;
                };
                let Some(word) = words.get(mid) else {
                    continue;
                };
                let bundled_word = bundled.and_then(|words| words.get(mid));
                let known_acronym = is_known_acronym(mid, bundled_word);
                if mid_len == MIN_ENGLISH_TAIL_LETTERS && !is_two_letter_acronym(mid, Some(word)) {
                    continue;
                }
                let mid_is_pinyin = match shuangpin {
                    Some(layout) => {
                        layout.decode_fuzzy(mid, &self.fuzzy).is_complete()
                            || (self.shuangpin_full_pinyin && parser::is_fully_segmentable(mid))
                    }
                    None => parser::is_fully_segmentable(mid),
                };
                if mid_is_pinyin && !known_acronym {
                    continue;
                }
                let head_valid = *head_ok[head_len].get_or_insert_with(|| {
                    let head = &scope[..head_len];
                    if shuangpin.is_some() {
                        self.shuangpin_mixed_is_complete(head)
                    } else {
                        self.is_fully_segmentable(head)
                    }
                });
                if !head_valid {
                    continue;
                }
                let tail_valid = *tail_ok[tail_start].get_or_insert_with(|| {
                    let tail = &scope[tail_start..];
                    if shuangpin.is_some() {
                        self.shuangpin_mixed_is_complete(tail)
                    } else {
                        self.is_fully_segmentable(tail)
                    }
                });
                if !tail_valid {
                    continue;
                }
                let competes = *competes.get_or_insert_with(|| {
                    if shuangpin.is_some() {
                        false
                    } else {
                        self.segment(scope).is_ok()
                    }
                });
                let long_mid = mid_len >= MIN_PINYIN_LIKE_TAIL_LETTERS;
                if shuangpin.is_some() && !long_mid && self.active_correction(scope).is_some() {
                    continue;
                }
                let personal_uses = personal.and_then(|words| words.frequency(mid));
                return Some(EnglishMid {
                    head_len,
                    tail_start,
                    word: word.to_owned(),
                    competes,
                    competes_with_correction: long_mid || known_acronym,
                    personal_bonus: personal_english_bonus(personal_uses),
                    log_prob: english_log_prob(bundled.and_then(|words| words.frequency(mid))),
                });
            }
        }
        None
    }

    pub(super) fn mixed_mid_score_against_correction(&self, scope: &str) -> Option<f64> {
        if self.shuangpin.is_some() {
            return None;
        }
        let mid = self.exact_english_mid(scope)?;
        if !mid.competes_with_correction {
            return None;
        }
        self.mixed_mid_score(scope, &mid)
    }

    fn mixed_mid_score(&self, scope: &str, mid: &EnglishMid) -> Option<f64> {
        let head_segs = self.segment_for_english_tail(&scope[..mid.head_len])?;
        let tail_segs = self.segment_for_english_tail(&scope[mid.tail_start..])?;
        let (_, head) = self.best_static_conversion(&head_segs, false)?;
        let (_, tail) = self.best_static_conversion(&tail_segs, false)?;
        if head.has_placeholder() || tail.has_placeholder() {
            return None;
        }
        let comparable = |c: &Conversion| c.static_score - c.penalty;
        Some(
            comparable(&head) + mid.log_prob + mid.personal_bonus + comparable(&tail)
                - ENGLISH_SWITCH_PENALTY,
        )
    }

    /// 整段也能靠简拼读成拼音时，「拼音头 + 英文中段 + 拼音尾」与整段纯拼音比分。
    pub(in crate::engine::query) fn mixed_mid_beats_plain(
        &self,
        scope: &str,
        mid: &EnglishMid,
    ) -> bool {
        let Some(plain_segmentations) = self.segment_for_english_tail(scope) else {
            return false;
        };
        if self.has_chosen_plain_word(scope, &plain_segmentations) {
            return false;
        }
        let (Some(mixed), Some((plain_seg, plain))) = (
            self.mixed_mid_score(scope, mid),
            self.best_static_conversion(&plain_segmentations, true),
        ) else {
            return false;
        };
        let mid_len = mid.tail_start.saturating_sub(mid.head_len);
        // 2 字母中段且纯拼音恰好尊重头尾两处边界（如 `wo'shi'm'd'zhen'de`）时不扣省略罚分，保护中文双声母简拼。
        let respects_both = mid_len <= MIN_ENGLISH_TAIL_LETTERS && {
            let mut offset = 0;
            let mut saw_head = false;
            let mut saw_tail = false;
            for s in &plain_seg.syllables {
                offset += s.text.len();
                if offset == mid.head_len {
                    saw_head = true;
                }
                if offset == mid.tail_start {
                    saw_tail = true;
                }
            }
            saw_head && saw_tail
        };
        let abbr_penalty = if self.shuangpin.is_none() && !respects_both {
            plain_partial_omission_penalty(plain_seg, None)
        } else {
            0.0
        };
        let plain_score = plain.static_score - plain.penalty - abbr_penalty;
        tracing::debug!(
            word = %mid.word,
            plain = %plain.text,
            plain_score,
            abbr_penalty,
            mid_log_prob = mid.log_prob,
            mixed,
            wins = mixed > plain_score,
            "mixed mid vs plain score"
        );
        mixed > plain_score
    }

    /// 「拼音头 + 英文中段 + 拼音尾」查询（`woyongrustxiedaima` → 我用rust写代码）：
    /// 首位为混合整句（吃掉整段），整段也能读成拼音时第 2 位兜底放纯拼音首选，
    /// 其后附带头段中文候选（支持先选头段、留「英文 + 拼音尾」继续由句首英文混输接手）。
    pub(in crate::engine::query) fn query_english_mid(
        &self,
        keys: &str,
        mid: &EnglishMid,
        rest: &str,
        start: Instant,
    ) -> Option<Query> {
        let head_keys = &keys[..mid.head_len];
        let mid_keys = &keys[mid.head_len..mid.tail_start];
        let tail_keys = &keys[mid.tail_start..];
        let head_segs = self.segment_for_english_tail(head_keys)?;
        let tail_segs = self.segment_for_english_tail(tail_keys)?;
        let head_best = self.sentence_segmentation(&head_segs, true)?;
        let tail_best = self.sentence_segmentation(&tail_segs, true)?;
        let head_conv = self.convert_sentence_guarded(head_best, true, false)?;
        let tail_conv = self.convert_sentence_guarded(tail_best, true, false)?;
        if head_conv.has_placeholder() || tail_conv.has_placeholder() {
            return None;
        }
        let display_mid = self.display_mid_word(mid);
        let mut syllables =
            Vec::with_capacity(head_conv.syllables.len() + 1 + tail_conv.syllables.len());
        syllables.extend(head_conv.syllables.iter().cloned());
        syllables.push(mid_keys.to_owned());
        syllables.extend(tail_conv.syllables.iter().cloned());
        let mixed = Candidate {
            text: format!("{}{}{}", head_conv.text, display_mid, tail_conv.text),
            kind: CandidateKind::Sentence,
            syllables,
            reading: None,
            translation: None,
            aux_code: None,
            comment: None,
        };
        let parse = start.elapsed();

        let rank_start = Instant::now();
        let mut items = vec![mixed];
        if mid.competes
            && let Some(full_segs) = self.segment_for_english_tail(keys)
            && let Some(full_best) = self.sentence_segmentation(&full_segs, true)
            && let Some(plain) = self
                .sentence_paths(&full_best.patterns(), false, false, 1)
                .into_iter()
                .next()
                .filter(|c| !c.has_placeholder())
            && !items.iter().any(|item| item.text == plain.text)
        {
            items.push(Candidate {
                kind: if plain.word_count() >= 2 {
                    CandidateKind::Sentence
                } else {
                    CandidateKind::Chinese
                },
                text: plain.text,
                syllables: plain.syllables,
                reading: None,
                translation: None,
                aux_code: None,
                comment: None,
            });
        }
        // 附带头段中文候选：选它只消费拼音头，剩余「英文 + 拼音尾」自动落入句首英文混输
        if !items.iter().any(|item| item.text == head_conv.text) {
            items.push(Candidate {
                kind: if head_conv.word_count() >= 2 {
                    CandidateKind::Sentence
                } else {
                    CandidateKind::Chinese
                },
                text: head_conv.text,
                syllables: head_conv.syllables,
                reading: None,
                translation: None,
                aux_code: None,
                comment: None,
            });
        }
        self.insert_shortcuts(&mut items, keys);
        self.insert_emoji(&mut items);
        self.insert_keyword_shortcuts(&mut items);
        let rank = rank_start.elapsed();

        let head_display = self
            .best_decoded(head_keys)
            .map_or_else(|| head_best.spelled(), |d| d.marked());
        let tail_display = self
            .best_decoded(tail_keys)
            .map_or_else(|| tail_best.spelled(), |d| d.marked());
        let typed_display = Some(format!("{head_display}'{mid_keys}'{tail_display}"));
        Some(Query {
            segmentations: Vec::new(),
            spelled: 0,
            candidates: CandidateList { items },
            tail: String::new(),
            text: self.composition.text().to_owned(),
            cursor: self.composition.cursor(),
            rest: rest.to_owned(),
            decoded_keys: self.shuangpin.is_some() || self.zhuyin,
            shuangpin_raw_preedit: self.shuangpin.is_some() && self.shuangpin_raw_preedit,
            shuangpin_raw_window: self.shuangpin.is_some() && self.shuangpin_raw_window,
            typed_display,
            typed_case: None,
            pinyin_choices: Vec::new(),
            correction: None,
            aux: self.aux_segment(),
            syllable_aux: Vec::new(),
            held: String::new(),
            timings: Timings {
                parse,
                lookup: Duration::ZERO,
                rank,
            },
        })
    }

    fn display_mid_word(&self, mid: &EnglishMid) -> String {
        if self.shuangpin.is_none() && self.composition.has_shifted() {
            let typed_scope = self.composition.typed_scope();
            typed_scope
                .get(mid.head_len..mid.tail_start)
                .map_or_else(|| mid.word.clone(), |raw| adapt_mixed_case(&mid.word, raw))
        } else {
            mid.word.clone()
        }
    }
}
