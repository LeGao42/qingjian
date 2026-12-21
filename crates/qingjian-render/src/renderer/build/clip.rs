//! 候选文字、释义注记与顶行补全的显示截断：只改画出来的样子，上屏的仍是全文（壳按序号上屏，不读这里的文字）。
//! 字宽按壳估矩阵列宽的同一套算：汉字一个字宽、ASCII 不到一个。

use std::borrow::Cow;

use crate::frame::{Frame, Tone};

/// 一条候选最多画几个字宽，超出截尾加「…」。很长的自定义短语（整段回复、模板）不截会把候选窗撑得比屏幕还宽、
/// 一条占满；30 个字宽约是横排一页 5 条常见候选的总宽，整句候选要敲上百个字母才到这么长。
const MAX_TEXT_EMS: f32 = 30.0;

/// 单条候选释义 / 译文注记最多画几个字宽，超出截尾加「…」：
/// 足够完整展示常规 2–3 条义项与音标，同时挡住词典或模型返回超长释义把候选窗撑满整屏。
const MAX_ANNOTATION_EMS: f32 = 34.0;

/// 顶部拼音行右侧云端整句补全最多画几个字宽，超出截尾加「…」。
const MAX_SENTENCE_EMS: f32 = 42.0;

/// ASCII 字符按几个字宽算，与 Core 估列宽的 `NARROW_EMS` 一致。
const NARROW_EMS: f32 = 0.62;

fn char_ems(c: char) -> f32 {
    if c.is_ascii() { NARROW_EMS } else { 1.0 }
}

/// 候选文字、释义注记或顶部补全里有换行、制表符或超出上限的，换成单行截断后的帧；都不用改时原样借出。
pub(super) fn shown(frame: &Frame) -> Cow<'_, Frame> {
    let fixed_texts: Vec<(usize, String)> = frame
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| single_line(&row.text, MAX_TEXT_EMS).map(|text| (i, text)))
        .collect();
    let fixed_annotations: Vec<(usize, Vec<(String, Tone)>)> = frame
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| {
            clip_annotation(&row.annotation, MAX_ANNOTATION_EMS).map(|ann| (i, ann))
        })
        .collect();
    let fixed_sentence = frame
        .sentence
        .as_deref()
        .and_then(|s| single_line(s, MAX_SENTENCE_EMS));
    if fixed_texts.is_empty() && fixed_annotations.is_empty() && fixed_sentence.is_none() {
        return Cow::Borrowed(frame);
    }
    let mut frame = frame.clone();
    for (i, text) in fixed_texts {
        frame.rows[i].show_text(text);
    }
    for (i, annotation) in fixed_annotations {
        frame.rows[i].annotation = annotation;
    }
    if let Some(sentence) = fixed_sentence {
        frame.sentence = Some(sentence);
    }
    Cow::Owned(frame)
}

/// 画成一行：换行画成「↵」、制表符画成「⇥」（多行短语照原样排会把一格撑高），再按 `limit` 截断；
/// 不用改时返回 `None`。
fn single_line(text: &str, limit: f32) -> Option<String> {
    if !text.contains(['\n', '\r', '\t']) {
        return clipped(text, limit);
    }
    let flat = text
        .replace("\r\n", "↵")
        .replace(['\n', '\r'], "↵")
        .replace('\t', "⇥");
    Some(clipped(&flat, limit).unwrap_or(flat))
}

/// 超过 `limit` 个字宽的截尾加「…」（「…」本身占一个字宽）；放得下返回 `None`。
pub(super) fn clipped(text: &str, limit: f32) -> Option<String> {
    // 估宽是浮点累加，留一点余量免得刚好放得下的也被截
    let limit = limit + 0.01;
    if text.chars().map(char_ems).sum::<f32>() <= limit {
        return None;
    }
    let mut used = 1.0;
    let kept: String = text
        .chars()
        .take_while(|&c| {
            used += char_ems(c);
            used <= limit
        })
        .collect();
    Some(format!("{kept}…"))
}

/// 释义 / 译文注记按总字宽截断，保留各段色调与义项分隔；超出时去掉末尾悬空的分隔符再补「…」。
/// 不含换行且放得下时返回 `None`，热路径零分配。
fn clip_annotation(segments: &[(String, Tone)], limit: f32) -> Option<Vec<(String, Tone)>> {
    if segments.is_empty() {
        return None;
    }
    let has_control = segments
        .iter()
        .any(|(text, _)| text.contains(['\n', '\r', '\t']));
    let total_ems: f32 = segments
        .iter()
        .flat_map(|(text, _)| text.chars())
        .map(char_ems)
        .sum();
    let bound = limit + 0.01;
    if !has_control && total_ems <= bound {
        return None;
    }

    let flattened: Vec<(String, Tone)> = segments
        .iter()
        .map(|(text, tone)| {
            if text.contains(['\n', '\r', '\t']) {
                let clean = text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ");
                (clean, *tone)
            } else {
                (text.clone(), *tone)
            }
        })
        .collect();
    let flat_ems: f32 = flattened
        .iter()
        .flat_map(|(text, _)| text.chars())
        .map(char_ems)
        .sum();
    if flat_ems <= bound {
        return Some(flattened);
    }

    let budget = (limit - 1.0).max(1.0) + 0.01;
    let mut used = 0.0_f32;
    let mut out: Vec<(String, Tone)> = Vec::with_capacity(flattened.len() + 1);
    for (text, tone) in flattened {
        let seg_ems: f32 = text.chars().map(char_ems).sum();
        if used + seg_ems <= budget {
            used += seg_ems;
            out.push((text, tone));
            continue;
        }
        if tone != Tone::Separator {
            let mut kept = String::new();
            for ch in text.chars() {
                let w = char_ems(ch);
                if used + w > budget {
                    break;
                }
                used += w;
                kept.push(ch);
            }
            let trimmed = kept.trim_end();
            if !trimmed.is_empty() {
                out.push((trimmed.to_owned(), tone));
            }
        }
        break;
    }
    while let Some((last_text, last_tone)) = out.last() {
        if *last_tone == Tone::Separator || last_text.trim().is_empty() {
            out.pop();
        } else {
            break;
        }
    }
    out.push(("…".to_owned(), Tone::Faint));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::{MAX_ANNOTATION_EMS, MAX_TEXT_EMS, clip_annotation, clipped, shown, single_line};
    use crate::frame::{Frame, Row, Tone};

    #[test]
    fn long_candidates_are_clipped_to_the_column() {
        assert_eq!(clipped("你好", 4.0), None);
        assert_eq!(clipped("你好世界", 4.0), None);
        assert_eq!(clipped("你好世界啊", 4.0).as_deref(), Some("你好世…"));
        assert_eq!(clipped("hello", 4.0), None);
        assert_eq!(clipped("historical", 4.0).as_deref(), Some("hist…"));
    }

    #[test]
    fn multi_line_phrases_are_drawn_on_one_line() {
        assert_eq!(
            single_line("甲\r\n乙\t丙", 30.0).as_deref(),
            Some("甲↵乙⇥丙")
        );
        assert_eq!(
            single_line("一二三\n四五六", 4.0).as_deref(),
            Some("一二三…")
        );
        assert_eq!(single_line("普通候选", 30.0), None);
    }

    #[test]
    fn only_long_rows_change() {
        let long = "长".repeat(40);
        let frame = Frame {
            rows: vec![Row::plain(0, "短语"), Row::plain(1, long.clone())],
            ..Frame::default()
        };
        let shown = shown(&frame);
        assert_eq!(shown.rows[0], frame.rows[0]);
        assert_eq!(
            shown.rows[1].text,
            format!("{}…", "长".repeat(MAX_TEXT_EMS as usize - 1))
        );
        let short = Frame {
            rows: vec![Row::plain(0, "短语")],
            ..Frame::default()
        };
        assert!(matches!(
            super::shown(&short),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    #[test]
    fn long_annotations_clip_cleanly_without_dangling_separator() {
        let short = vec![
            ("n. ".to_owned(), Tone::Pos),
            ("development".to_owned(), Tone::Gloss),
        ];
        assert_eq!(clip_annotation(&short, MAX_ANNOTATION_EMS), None);

        let long = vec![
            ("n. ".to_owned(), Tone::Pos),
            ("development".to_owned(), Tone::Gloss),
            (" · ".to_owned(), Tone::Separator),
            ("v. ".to_owned(), Tone::Pos),
            (
                "a very long dictionary gloss explanation that keeps going forever".to_owned(),
                Tone::Gloss,
            ),
        ];
        let clipped = clip_annotation(&long, 12.0).expect("should clip long annotation");
        assert_eq!(clipped.last(), Some(&("…".to_owned(), Tone::Faint)));
        assert!(
            clipped.len() >= 2 && clipped[clipped.len() - 2].1 != Tone::Separator,
            "should not leave a dangling separator before ellipsis: {clipped:?}"
        );

        let mut row = Row::plain(0, "开发");
        row.annotation = long;
        let frame = Frame {
            rows: vec![row],
            ..Frame::default()
        };
        let out = shown(&frame);
        assert_eq!(
            out.rows[0].annotation.last(),
            Some(&("…".to_owned(), Tone::Faint))
        );
    }
}
