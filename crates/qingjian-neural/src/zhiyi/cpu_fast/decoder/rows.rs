//! 解析 `next_rows.json`：统一兼容 32k（Feather / Mini）与 100k（Flash / Pumpkin）两套输出行表，
//! 并建立「首汉字 → 允许的整句词元」倒排索引以加速受读音约束的整句束搜索。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Deserialize;

use crate::NeuralError;
use crate::zhiyi::read_json;

#[derive(Deserialize)]
struct RawNextRows {
    #[serde(default = "default_end")]
    end: u32,

    /// 32k 模型（Feather / Mini）字段。
    #[serde(default)]
    zh: Vec<u32>,

    #[serde(default)]
    en_start: Vec<u32>,

    #[serde(default)]
    en_cont: Vec<u32>,

    #[serde(default)]
    text_zh: Vec<Option<String>>,

    #[serde(default)]
    text_en: Vec<Option<String>>,

    /// 100k 模型（Flash / Pumpkin）字段。
    #[serde(default)]
    allow_zh: Vec<u32>,

    #[serde(default)]
    first_en: Vec<u32>,

    #[serde(default)]
    cont_en: Vec<u32>,

    #[serde(default)]
    comp_allow_zh: Vec<u32>,

    #[serde(default)]
    text: Vec<Option<String>>,

    #[serde(default)]
    pieces: Vec<Option<String>>,

    /// 标点行（`1212/1213/1214` 新增）。
    #[serde(default)]
    marks_zh: Vec<u32>,

    #[serde(default)]
    marks_en: Vec<u32>,
}

fn default_end() -> u32 {
    1
}

/// 整句生成可用的单条汉字词元。
pub(super) struct CompToken {
    pub row: u32,

    pub chars: Box<[char]>,
}

/// 解码器输出行元数据与语言/整句白名单。
pub(super) struct NextRows {
    /// 每行的中文展示文本（下标为输出行号）。
    pub text_zh: Vec<String>,

    /// 每行的英文展示文本（保留前置空格用于词首判断，拼完后去首尾空白）。
    pub text_en: Vec<String>,

    /// 中文续写候选行（不含 `end` 与标点）。
    pub zh_words: Vec<u32>,

    /// 中文标点续写行。
    pub zh_marks: Vec<u32>,

    /// 英文续写首词元行（不含标点）。
    pub en_start: Vec<u32>,

    /// 英文续写续接词元行（不含 `end` 与标点）。
    pub en_cont: Vec<u32>,

    /// 英文标点续写行。
    pub en_marks: Vec<u32>,

    /// 简体中文整句允许的所有词元行（不含 `end`）。
    pub comp_allow_zh: Vec<u32>,

    /// 按首汉字索引的整句词元（仅含纯汉字词元）。
    pub comp_by_first_char: HashMap<char, Vec<CompToken>>,
}

impl NextRows {
    pub fn load(path: &Path, output_rows: usize) -> Result<Self, NeuralError> {
        let raw: RawNextRows = read_json(path)?;
        Ok(Self::from_raw(raw, output_rows))
    }

    fn from_raw(raw: RawNextRows, output_rows: usize) -> Self {
        let row_count = output_rows
            .max(raw.text.len())
            .max(raw.text_zh.len())
            .max(raw.pieces.len());
        let mut text_zh = vec![String::new(); row_count];
        let mut text_en = vec![String::new(); row_count];

        let has_unified_text = !raw.text.is_empty();
        for i in 0..row_count {
            let zh = if !raw.text_zh.is_empty() {
                raw.text_zh.get(i).and_then(|s| s.as_deref())
            } else if has_unified_text {
                raw.text.get(i).and_then(|s| s.as_deref())
            } else {
                raw.pieces.get(i).and_then(|s| s.as_deref())
            };
            if let Some(s) = zh {
                text_zh[i] = s.replace('▁', "");
            }

            let en = if !raw.text_en.is_empty() {
                raw.text_en.get(i).and_then(|s| s.as_deref())
            } else if has_unified_text {
                raw.text.get(i).and_then(|s| s.as_deref())
            } else {
                raw.pieces.get(i).and_then(|s| s.as_deref())
            };
            if let Some(s) = en {
                text_en[i] = s.replace('▁', " ");
            }
        }

        let end = raw.end;
        let zh_mark_set: HashSet<u32> = raw.marks_zh.iter().copied().collect();
        let en_mark_set: HashSet<u32> = raw.marks_en.iter().copied().collect();

        let raw_zh = if !raw.zh.is_empty() {
            raw.zh
        } else {
            raw.allow_zh
        };
        let zh_words: Vec<u32> = raw_zh
            .iter()
            .copied()
            .filter(|&r| r != end && !zh_mark_set.contains(&r) && (r as usize) < row_count)
            .collect();

        let raw_en_start = if !raw.en_start.is_empty() {
            raw.en_start
        } else {
            raw.first_en
        };
        let en_start: Vec<u32> = raw_en_start
            .into_iter()
            .filter(|&r| r != end && !en_mark_set.contains(&r) && (r as usize) < row_count)
            .collect();

        let raw_en_cont = if !raw.en_cont.is_empty() {
            raw.en_cont
        } else {
            raw.cont_en
        };
        let en_cont: Vec<u32> = raw_en_cont
            .into_iter()
            .filter(|&r| r != end && !en_mark_set.contains(&r) && (r as usize) < row_count)
            .collect();

        let zh_marks: Vec<u32> = raw
            .marks_zh
            .into_iter()
            .filter(|&r| r != end && (r as usize) < row_count)
            .collect();
        let en_marks: Vec<u32> = raw
            .marks_en
            .into_iter()
            .filter(|&r| r != end && (r as usize) < row_count)
            .collect();

        let raw_comp = if !raw.comp_allow_zh.is_empty() {
            raw.comp_allow_zh
        } else {
            raw_zh
        };
        let mut comp_allow_zh = Vec::new();
        let mut comp_by_first_char: HashMap<char, Vec<CompToken>> = HashMap::new();
        for r in raw_comp {
            let idx = r as usize;
            if r == end || zh_mark_set.contains(&r) || idx >= row_count {
                continue;
            }
            let s = &text_zh[idx];
            let chars: Vec<char> = s.chars().collect();
            if chars.is_empty() || !chars.iter().all(|&c| is_han(c)) {
                continue;
            }
            comp_allow_zh.push(r);
            comp_by_first_char
                .entry(chars[0])
                .or_default()
                .push(CompToken {
                    row: r,
                    chars: chars.into_boxed_slice(),
                });
        }

        Self {
            text_zh,
            text_en,
            zh_words,
            zh_marks,
            en_start,
            en_cont,
            en_marks,
            comp_allow_zh,
            comp_by_first_char,
        }
    }
}

/// 汉字范围判定（基本区、扩展 A 与兼容区）。
#[inline]
fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
    )
}
