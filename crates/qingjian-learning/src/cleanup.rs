//! 学习数据的清理工具：按读音核对并剔除错读音用户词、清空全部学习文件。

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;

use qingjian_core::parser;
use qingjian_core::storage::{read_text_lossy, write_atomic};
use qingjian_core::text::is_han;
use qingjian_dictionary::Dictionary;

/// `FrequencyLearner` 在 `learning/` 目录下落盘的全部学习文件名。
pub const LEARNING_FILES: &[&str] = &[
    "user.tsv",
    "user-words.tsv",
    "user-ngram.tsv",
    "user-choices.tsv",
    "user-demoted.tsv",
    "user-demoted-days.tsv",
    "user-english.tsv",
    "user-typos.tsv",
    "user-days.tsv",
    "user-english-days.tsv",
    "user-typos-days.tsv",
    "user-code-words.tsv",
];

/// 清空 `learning_dir` 下存在的学习数据文件，返回实际删除的文件数。
pub fn reset_learning_files(learning_dir: &Path) -> io::Result<usize> {
    let mut removed = 0;
    for name in LEARNING_FILES {
        let path = learning_dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(removed)
}

/// 按主词库读音核对 `user-words.tsv`，剔除音节不合法、音节数不匹配或与基准词库读音冲突的条目。
///
/// 返回移除的条数；若无异常条目则不碰原文件。
pub fn prune_mismatched_user_words(
    learning_dir: &Path,
    reference: Option<&Dictionary>,
) -> io::Result<usize> {
    let path = learning_dir.join("user-words.tsv");
    let Some(content) = read_text_lossy(&path)? else {
        return Ok(0);
    };
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return Ok(0);
    }

    let mut target_words: HashSet<&str> = HashSet::new();
    for line in &lines {
        if let Some((word, _)) = parse_word_and_pinyin(line) {
            target_words.insert(word);
        }
    }

    let (char_readings, word_readings) = match reference {
        Some(dict) => collect_reference_readings(dict, &target_words),
        None => (HashMap::new(), HashMap::new()),
    };

    let mut kept = Vec::with_capacity(lines.len());
    let mut removed = 0usize;
    for line in &lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            kept.push(*line);
            continue;
        }
        let Some((word, pinyin)) = parse_word_and_pinyin(line) else {
            removed += 1;
            continue;
        };
        if is_valid_user_word(
            word,
            pinyin,
            reference.is_some(),
            &char_readings,
            &word_readings,
        ) {
            kept.push(*line);
        } else {
            removed += 1;
        }
    }

    if removed > 0 {
        let mut out = kept.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        write_atomic(&path, |writer| {
            use std::io::Write;
            writer.write_all(out.as_bytes())
        })?;
    }
    Ok(removed)
}

fn parse_word_and_pinyin(line: &str) -> Option<(&str, &str)> {
    let mut cols = line.split('\t');
    let word = cols.next()?.trim();
    let pinyin = cols.next()?.trim();
    (!word.is_empty() && !pinyin.is_empty()).then_some((word, pinyin))
}

type CharReadings<'a> = HashMap<char, HashSet<&'a str>>;
type WordReadings<'a> = HashMap<&'a str, HashSet<&'a str>>;

fn collect_reference_readings<'a>(
    dict: &'a Dictionary,
    target_words: &HashSet<&str>,
) -> (CharReadings<'a>, WordReadings<'a>) {
    let mut char_readings: HashMap<char, HashSet<&'a str>> = HashMap::new();
    let mut word_readings: HashMap<&'a str, HashSet<&'a str>> = HashMap::new();
    for entry in dict.entries() {
        let mut chars = entry.text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next())
            && is_han(ch)
            && !entry.pinyin.contains(' ')
        {
            char_readings.entry(ch).or_default().insert(entry.pinyin);
        }
        if target_words.contains(entry.text) {
            word_readings
                .entry(entry.text)
                .or_default()
                .insert(entry.pinyin);
        }
    }
    (char_readings, word_readings)
}

fn is_valid_user_word(
    word: &str,
    pinyin: &str,
    has_reference: bool,
    char_readings: &HashMap<char, HashSet<&str>>,
    word_readings: &HashMap<&str, HashSet<&str>>,
) -> bool {
    let syllables: Vec<&str> = pinyin.split_whitespace().collect();
    if syllables.is_empty() {
        return false;
    }
    // 1) 若主词库已经收录这个词，要求读音与主词库里的至少一种合法读音一致（拦下「我的 wo di」这类云端错标）
    if has_reference
        && let Some(canonical) = word_readings.get(word)
        && !canonical.is_empty()
    {
        let normalized = syllables.join(" ");
        return canonical.contains(normalized.as_str());
    }
    // 2) 逐段对齐：汉字须对应合法音节（且主词库认识该字时须命中其读音），字母数字段须照原文匹配
    let mut rest = word;
    let mut has_han = false;
    for syl in &syllables {
        rest = rest.trim_start_matches(' ');
        let Some(ch) = rest.chars().next() else {
            return false;
        };
        if is_han(ch) {
            if !parser::is_syllable(syl) {
                return false;
            }
            if has_reference
                && let Some(readings) = char_readings.get(&ch)
                && !readings.contains(syl)
            {
                return false;
            }
            has_han = true;
            rest = &rest[ch.len_utf8()..];
        } else {
            let len = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
            if len == 0 || !rest[..len].eq_ignore_ascii_case(syl) {
                return false;
            }
            rest = &rest[len..];
        }
    }
    rest.is_empty() && has_han
}

#[cfg(test)]
mod tests {
    use qingjian_core::Learner;

    use super::*;
    use crate::FrequencyLearner;

    #[test]
    fn prune_removes_mismatched_and_keeps_valid_user_words() {
        let dir =
            std::env::temp_dir().join(format!("qingjian-prune-user-words-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let dict = Dictionary::parse(concat!(
            "我\two\t5000\n",
            "的\tde\t5000\n",
            "的\tdi\t100\n",
            "我的\two de\t4000\n",
            "青\tqing\t1000\n",
            "简\tjian\t1000\n",
            "好\thao\t3000\n",
        ))
        .unwrap();

        let path = dir.join("user-words.tsv");
        std::fs::write(
            &path,
            concat!(
                "我的\two di\t100\n",
                "青简\tqing jian\t100\n",
                "好\txxx\t100\n",
                "青简\tqing hao\t100\n",
                "好\thao hao\t100\n",
            ),
        )
        .unwrap();

        let removed = prune_mismatched_user_words(&dir, Some(&dict)).unwrap();
        assert_eq!(removed, 4);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "青简\tqing jian\t100\n"
        );

        // 再次核对无残留错误项
        assert_eq!(prune_mismatched_user_words(&dir, Some(&dict)).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_learning_files_removes_known_tables_and_leaves_unrelated_files() {
        let dir =
            std::env::temp_dir().join(format!("qingjian-reset-learning-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(dir.join("user.tsv"), "你好\t10\n").unwrap();
        std::fs::write(dir.join("user-words.tsv"), "青简\tqing jian\t100\n").unwrap();
        std::fs::write(dir.join("keep.txt"), "safe").unwrap();

        assert_eq!(reset_learning_files(&dir).unwrap(), 2);
        assert!(!dir.join("user.tsv").exists());
        assert!(!dir.join("user-words.tsv").exists());
        assert!(dir.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn running_input_method(name: &str) -> (std::path::PathBuf, FrequencyLearner) {
        let dir = std::env::temp_dir().join(format!("qingjian-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut learner = FrequencyLearner::from_path(dir.join("user.tsv")).unwrap();
        learner.learn_word("我的", &["wo".into(), "di".into()]);
        learner.demote("wd", "我的");
        learner.flush();
        assert!(dir.join("user-words.tsv").exists());
        (dir, learner)
    }

    /// 输入法开着时在设置里重置：它内存里的旧数据不能随下一次落盘写回来。
    #[test]
    fn reset_is_not_undone_by_a_running_input_method() {
        let (dir, mut learner) = running_input_method("reset-running");
        reset_learning_files(&dir).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);

        learner.learn_word("青简", &["qing".into(), "jian".into()]);
        learner.flush();
        learner.learn_word("输入", &["shu".into(), "ru".into()]);
        learner.flush();

        let words = std::fs::read_to_string(dir.join("user-words.tsv")).unwrap_or_default();
        assert!(!words.contains("我的"), "重置前的词被写回来了：{words}");
        assert!(words.contains("输入"), "重置后学到的词应保留：{words}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 清理错读音的用户词同理：清掉的不写回来，新学的不丢。
    #[test]
    fn pruned_words_are_not_restored_by_a_running_input_method() {
        let (dir, mut learner) = running_input_method("prune-running");
        let dict = Dictionary::parse("我的\two de\t4000\n").unwrap();
        assert_eq!(prune_mismatched_user_words(&dir, Some(&dict)).unwrap(), 1);

        learner.learn_word("青简", &["qing".into(), "jian".into()]);
        learner.flush();

        let words = std::fs::read_to_string(dir.join("user-words.tsv")).unwrap();
        assert!(!words.contains("我的"), "清掉的词被写回来了：{words}");
        assert!(words.contains("青简"), "新学的词应保留：{words}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
