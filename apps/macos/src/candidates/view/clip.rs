//! AppKit 逐项绘制退路的显示截断（与 `qingjian-render` 口径对齐）：
//! 防止超长自定义短语、词典释义或云端整句把系统绘制路径的候选窗撑出屏幕。

use super::Frame;
use super::Tone;

const SYSTEM_MAX_TEXT_EMS: f32 = 30.0;
const SYSTEM_MAX_ANNOTATION_EMS: f32 = 34.0;
const SYSTEM_MAX_SENTENCE_EMS: f32 = 42.0;
const SYSTEM_NARROW_EMS: f32 = 0.62;

fn system_char_ems(c: char) -> f32 {
    if c.is_ascii() { SYSTEM_NARROW_EMS } else { 1.0 }
}

fn clip_system_text(text: &str, limit: f32) -> String {
    let flat = if text.contains(['\n', '\r', '\t']) {
        text.replace("\r\n", "↵")
            .replace(['\n', '\r'], "↵")
            .replace('\t', "⇥")
    } else {
        text.to_owned()
    };
    if flat.chars().map(system_char_ems).sum::<f32>() <= limit + 0.01 {
        return flat;
    }
    let mut used = 1.0;
    let kept: String = flat
        .chars()
        .take_while(|&c| {
            used += system_char_ems(c);
            used <= limit + 0.01
        })
        .collect();
    format!("{kept}…")
}

fn clip_system_annotation(segments: &[(String, Tone)], limit: f32) -> Vec<(String, Tone)> {
    let total: f32 = segments
        .iter()
        .flat_map(|(s, _)| s.chars())
        .map(system_char_ems)
        .sum();
    if total <= limit + 0.01 && !segments.iter().any(|(s, _)| s.contains(['\n', '\r', '\t'])) {
        return segments.to_vec();
    }
    let budget = (limit - 1.0).max(1.0) + 0.01;
    let mut used = 0.0_f32;
    let mut out = Vec::with_capacity(segments.len() + 1);
    for (text, tone) in segments {
        let clean = text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ");
        let w: f32 = clean.chars().map(system_char_ems).sum();
        if used + w <= budget {
            used += w;
            out.push((clean, *tone));
            continue;
        }
        if *tone != Tone::Separator {
            let mut kept = String::new();
            for ch in clean.chars() {
                let cw = system_char_ems(ch);
                if used + cw > budget {
                    break;
                }
                used += cw;
                kept.push(ch);
            }
            let trimmed = kept.trim_end();
            if !trimmed.is_empty() {
                out.push((trimmed.to_owned(), *tone));
            }
        }
        break;
    }
    while let Some((last, tone)) = out.last() {
        if *tone == Tone::Separator || last.trim().is_empty() {
            out.pop();
        } else {
            break;
        }
    }
    out.push(("…".to_owned(), Tone::Faint));
    out
}

pub(super) fn clip_system_frame(frame: &Frame) -> Frame {
    let mut out = frame.clone();
    for row in &mut out.rows {
        row.text = clip_system_text(&row.text, SYSTEM_MAX_TEXT_EMS);
        if !row.annotation.is_empty() {
            row.annotation = clip_system_annotation(&row.annotation, SYSTEM_MAX_ANNOTATION_EMS);
        }
    }
    if let Some(sentence) = &out.sentence {
        out.sentence = Some(clip_system_text(sentence, SYSTEM_MAX_SENTENCE_EMS));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Tone, clip_system_annotation, clip_system_text};

    #[test]
    fn system_fallback_clips_long_text_and_annotation() {
        assert_eq!(clip_system_text("普通候选", 30.0), "普通候选");
        assert!(clip_system_text(&"长".repeat(40), 10.0).ends_with('…'));

        let long = vec![
            ("n. ".to_owned(), Tone::Pos),
            ("development".to_owned(), Tone::Gloss),
            (" · ".to_owned(), Tone::Separator),
            ("very long second sense explanation".to_owned(), Tone::Gloss),
        ];
        let clipped = clip_system_annotation(&long, 12.0);
        assert_eq!(clipped.last(), Some(&("…".to_owned(), Tone::Faint)));
        assert_ne!(clipped[clipped.len() - 2].1, Tone::Separator);
    }
}
