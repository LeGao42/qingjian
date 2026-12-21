//! 常用语与桌面端自定义短语（`[[custom_phrases]]` TOML / Rime TSV）之间的互通导入导出。
//!
//! 导出的 TOML 与桌面设置程序 `qingjian_platform::export_phrases` 格式完全一致，可直接导入桌面端；
//! 导入同时接受桌面端导出的短语 TOML、整份桌面 `config.toml` 里的 `[[custom_phrases]]` 以及 Rime TSV。

use qingjian_core::CustomPhrase;
use qingjian_core::custom_phrase::{DEFAULT_WEIGHT, WEIGHTS, valid_code};
use serde::Serialize;

use super::{DEFAULT_GROUP, Phrase, PhraseBook};

/// 导入短语的结果统计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PhraseImportReport {
    /// 新写入常用语本的条数。
    pub added: usize,

    /// 因重复、未启用、缺输入码或格式无效而跳过的条数。
    pub skipped: usize,
}

#[derive(Serialize)]
struct ExportDocument {
    custom_phrases: Vec<CustomPhrase>,
}

impl PhraseBook {
    /// 将所有带有效输入码的常用语导出为与桌面端完全兼容的 `[[custom_phrases]]` TOML。
    pub fn export_toml(&self) -> String {
        let doc = ExportDocument {
            custom_phrases: self.custom_phrases(),
        };
        let body =
            toml::to_string_pretty(&doc).unwrap_or_else(|_| "custom_phrases = []\n".to_owned());
        format!(
            "# 青简自定义短语，在设置程序「自定义短语」页导入；写法与配置文件里的 [[custom_phrases]] 相同\n\n{body}"
        )
    }

    /// 导入桌面端 TOML（短语导出文件或含 `[[custom_phrases]]` 的 `config.toml`）或 Rime TSV，
    /// 新条目追加进常用语本并一次落盘；已有同码同文本的条目跳过。
    pub fn import_phrases_text(&mut self, source: &str) -> Result<PhraseImportReport, String> {
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let (parsed, mut skipped) = parse_phrases_source(source)?;
        let mut added = 0usize;
        for phrase in parsed {
            if !phrase.enabled || !valid_code(&phrase.code) || phrase.text.trim().is_empty() {
                skipped += 1;
                continue;
            }
            let item = Phrase {
                text: phrase.text,
                group: DEFAULT_GROUP.to_owned(),
                code: phrase.code,
            };
            if self.append_unique(item) {
                added += 1;
            } else {
                skipped += 1;
            }
        }
        if added > 0 {
            self.save().map_err(|error| error.to_string())?;
        }
        Ok(PhraseImportReport { added, skipped })
    }
}

fn parse_phrases_source(source: &str) -> Result<(Vec<CustomPhrase>, usize), String> {
    if let Ok(mut table) = source.parse::<toml::Table>() {
        if let Some(toml::Value::Array(items)) = table.remove("custom_phrases") {
            let mut phrases = Vec::with_capacity(items.len());
            let mut skipped = 0usize;
            for item in items {
                match item.try_into::<CustomPhrase>() {
                    Ok(phrase) => phrases.push(phrase),
                    Err(_) => skipped += 1,
                }
            }
            return Ok((phrases, skipped));
        }
        if !table.is_empty() {
            return Err("文件中没有自定义短语".to_owned());
        }
    }
    parse_tsv(source)
}

fn parse_tsv(source: &str) -> Result<(Vec<CustomPhrase>, usize), String> {
    let mut header = false;
    let mut phrases = Vec::new();
    let mut skipped = 0usize;
    let mut saw_content = false;
    for line in source.lines() {
        let line = line.trim_end_matches('\r');
        if line == "---" {
            header = true;
            continue;
        }
        if header {
            header = line != "...";
            continue;
        }
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        saw_content = true;
        let mut fields = line.split('\t');
        let (Some(text), Some(code)) = (fields.next(), fields.next()) else {
            skipped += 1;
            continue;
        };
        let code = code.trim();
        let weight = fields
            .next()
            .and_then(|w| w.trim().parse::<u64>().ok())
            .map_or(DEFAULT_WEIGHT, |w| {
                w.clamp(u64::from(*WEIGHTS.start()), u64::from(*WEIGHTS.end())) as u32
            });
        if !valid_code(code) || text.trim().is_empty() {
            skipped += 1;
            continue;
        }
        phrases.push(CustomPhrase {
            weight,
            ..CustomPhrase::new(code, text)
        });
    }
    if !saw_content {
        return Err("文件为空或格式不支持".to_owned());
    }
    Ok((phrases, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_export_and_import_round_trip_with_dedup_and_multiline() {
        let mut src = PhraseBook::default();
        src.add("第一行\n第二行", "工作", "dh").unwrap();
        src.add("在开会，稍后回复", "工作", "kh").unwrap();
        src.add("无输入码不导出", "默认", "").unwrap();

        let exported = src.export_toml();
        assert!(exported.contains("[[custom_phrases]]"));
        assert!(exported.contains("code = \"kh\""));
        assert!(!exported.contains("无输入码不导出"));

        let mut dst = PhraseBook::default();
        let report = dst.import_phrases_text(&exported).unwrap();
        assert_eq!(
            report,
            PhraseImportReport {
                added: 2,
                skipped: 0
            }
        );
        assert_eq!(dst.custom_phrases().len(), 2);

        // 再次导入同一份文件全部按重复跳过
        let again = dst.import_phrases_text(&exported).unwrap();
        assert_eq!(
            again,
            PhraseImportReport {
                added: 0,
                skipped: 2
            }
        );
    }

    #[test]
    fn imports_rime_tsv_with_bom_and_header() {
        let tsv = "\u{feff}---\nname: custom\n...\n# 注释\n你好世界\tnhsj\t100\n坏行没有Tab\n";
        let mut book = PhraseBook::default();
        let report = book.import_phrases_text(tsv).unwrap();
        assert_eq!(
            report,
            PhraseImportReport {
                added: 1,
                skipped: 1
            }
        );
        assert_eq!(book.phrases()[0].code, "nhsj");
        assert_eq!(book.phrases()[0].text, "你好世界");
    }
}
