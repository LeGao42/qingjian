//! 把在线词库订阅列表原子写回 `config.toml` 的 `[[dictionaries.subscriptions]]`，保留注释与其余分节。

use std::path::Path;

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use super::DictSubscription;
use crate::config::{Config, TEMPLATE, section_table, write_file};
use crate::error::ConfigError;

impl Config {
    /// 保存 `[dictionaries]` 下的在线词库订阅列表；列表为空时删掉该键，文件保持干净。
    pub fn set_dict_subscriptions(
        path: &Path,
        subscriptions: &[DictSubscription],
    ) -> Result<(), ConfigError> {
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => TEMPLATE.to_owned(),
            Err(source) => {
                return Err(ConfigError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        let mut document: DocumentMut = source.parse().map_err(|source| ConfigError::Edit {
            path: path.to_owned(),
            source: Box::new(source),
        })?;
        let dicts = section_table(&mut document, "dictionaries");
        if subscriptions.is_empty() {
            dicts.remove("subscriptions");
        } else {
            let mut tables = ArrayOfTables::new();
            for sub in subscriptions {
                let mut table = Table::new();
                table["id"] = value(sub.id.as_str());
                table["name"] = value(sub.name.as_str());
                table["enabled"] = value(sub.enabled);
                table["kind"] = value(sub.kind.key());
                if !sub.repo.is_empty() {
                    table["repo"] = value(sub.repo.as_str());
                }
                if !sub.branch.is_empty() {
                    table["branch"] = value(sub.branch.as_str());
                }
                if !sub.path.is_empty() {
                    table["path"] = value(sub.path.as_str());
                }
                if !sub.files.is_empty() {
                    let mut files = Array::new();
                    for file in &sub.files {
                        files.push(file.as_str());
                    }
                    table["files"] = value(files);
                }
                if !sub.url.is_empty() {
                    table["url"] = value(sub.url.as_str());
                }
                if !sub.license.is_empty() {
                    table["license"] = value(sub.license.as_str());
                }
                tables.push(table);
            }
            dicts["subscriptions"] = Item::ArrayOfTables(tables);
        }
        write_file(path, &document.to_string())
    }
}
