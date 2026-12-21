//! 选区翻译结果等多行评审文案的折行工具：与渲染器共口径按字宽折行，避免长译文被单行截断。

/// 单行译文评审的最大字宽（em），略小于渲染器候选单行截断上限（30 em），确保折出的每一行都不再被截断。
pub const TRANSLATION_LINE_EMS: f32 = 28.0;

/// 译文评审弹窗最多展示几行（超长译文末尾用「…」收口，回车上屏仍使用完整原译文）。
pub const TRANSLATION_MAX_LINES: usize = 6;

/// ASCII 字符估宽，与 Core / 渲染器保持一致。
const NARROW_EMS: f32 = 0.62;

fn char_ems(c: char) -> f32 {
    if c.is_ascii() { NARROW_EMS } else { 1.0 }
}

/// 将选区翻译结果按 `max_ems` 折成最多 `max_lines` 行，尽量在空格或中文标点处断行；
/// 短文本（无换行且宽度不超过 `max_ems`）直接返回单行，保持原有呈现不变。
pub fn wrap_translation_lines(text: &str, max_ems: f32, max_lines: usize) -> Vec<String> {
    let max_lines = max_lines.max(1);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    let mut truncated = false;

    'outer: for raw_para in normalized.split('\n') {
        let mut rest = raw_para;
        if rest.is_empty() {
            continue;
        }
        while !rest.is_empty() {
            if lines.len() >= max_lines {
                truncated = true;
                break 'outer;
            }
            let (chunk, next) = take_wrapped_line(rest, max_ems);
            lines.push(chunk.to_owned());
            rest = next;
        }
    }

    if lines.is_empty() {
        return vec![text.to_owned()];
    }
    if truncated && let Some(last) = lines.last_mut() {
        append_ellipsis_within(last, max_ems);
    }
    lines
}

fn take_wrapped_line(text: &str, max_ems: f32) -> (&str, &str) {
    let limit = max_ems + 0.01;
    let mut used = 0.0_f32;
    let mut fit_end = 0usize;
    let mut break_at: Option<(usize, usize)> = None;
    let prefer_break_from = max_ems * 0.6;

    for (idx, ch) in text.char_indices() {
        let w = char_ems(ch);
        if used + w > limit {
            break;
        }
        used += w;
        let end = idx + ch.len_utf8();
        fit_end = end;
        if used >= prefer_break_from {
            if ch == ' ' || ch == '\t' {
                break_at = Some((idx, end));
            } else if matches!(
                ch,
                '，' | '。' | '、' | '；' | '：' | '！' | '？' | ',' | ';' | '.'
            ) {
                break_at = Some((end, end));
            }
        }
    }

    if fit_end >= text.len() {
        return (text, "");
    }
    if fit_end == 0 {
        let first_len = text.chars().next().map_or(0, char::len_utf8);
        return (&text[..first_len], &text[first_len..]);
    }
    if let Some((chunk_end, next_start)) = break_at
        && chunk_end > 0
    {
        let next = text[next_start..].trim_start_matches([' ', '\t']);
        return (text[..chunk_end].trim_end_matches([' ', '\t']), next);
    }
    (
        &text[..fit_end],
        text[fit_end..].trim_start_matches([' ', '\t']),
    )
}

fn append_ellipsis_within(line: &mut String, max_ems: f32) {
    let budget = (max_ems - 1.0).max(1.0) + 0.01;
    let mut used = 0.0_f32;
    let mut keep = 0usize;
    for (idx, ch) in line.char_indices() {
        let w = char_ems(ch);
        if used + w > budget {
            break;
        }
        used += w;
        keep = idx + ch.len_utf8();
    }
    line.truncate(keep);
    while line.ends_with([' ', '\t']) {
        line.pop();
    }
    line.push('…');
}

#[cfg(test)]
mod tests {
    use super::{TRANSLATION_LINE_EMS, TRANSLATION_MAX_LINES, wrap_translation_lines};

    #[test]
    fn short_single_line_stays_single_line() {
        assert_eq!(
            wrap_translation_lines("Hello world", TRANSLATION_LINE_EMS, TRANSLATION_MAX_LINES),
            vec!["Hello world"]
        );
        assert_eq!(
            wrap_translation_lines("翻译中…", TRANSLATION_LINE_EMS, TRANSLATION_MAX_LINES),
            vec!["翻译中…"]
        );
    }

    #[test]
    fn long_english_and_chinese_translations_wrap_cleanly() {
        let english = "This is a much longer translated sentence that should wrap cleanly at word boundaries instead of getting clipped";
        let lines = wrap_translation_lines(english, 20.0, 6);
        assert!(lines.len() >= 3, "expected multiple lines: {lines:?}");
        assert!(
            lines
                .iter()
                .all(|l| !l.starts_with(' ') && !l.ends_with(' ')),
            "wrapped lines should not keep edge spaces: {lines:?}"
        );
        assert_eq!(lines.join(" "), english);

        let chinese = "这是一段比较长的中文翻译结果，超过单行上限后应当自动折成多行展示，避免用户还没看完就被省略号截断。";
        let zh_lines = wrap_translation_lines(chinese, 16.0, 6);
        assert!(
            zh_lines.len() >= 3,
            "expected wrapped chinese: {zh_lines:?}"
        );
        assert_eq!(zh_lines.concat(), chinese);
    }

    #[test]
    fn respects_max_lines_with_ellipsis() {
        let huge = "很长的译文".repeat(40);
        let lines = wrap_translation_lines(&huge, 10.0, 3);
        assert_eq!(lines.len(), 3);
        assert!(
            lines[2].ends_with('…'),
            "last line should end with ellipsis: {lines:?}"
        );
    }
}
