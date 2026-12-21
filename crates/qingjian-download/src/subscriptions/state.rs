//! 在线词库订阅的落盘状态（`cache/dict-subscriptions.json`）：上次检查时间、各订阅的修订号、ETag、已装主干名与最近错误。

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// 缓存目录下的状态文件名。
pub const STATE_FILE: &str = "dict-subscriptions.json";

/// 所有在线词库订阅的共享同步状态。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncState {
    /// 最近一次完成检查的时间（Unix 秒）；`0` 表示从未检查。
    pub checked_at: u64,

    /// 按订阅 `id` 索引的同步记录。
    pub entries: BTreeMap<String, EntryState>,
}

/// 单条订阅的同步记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EntryState {
    /// 上游修订标识（GitHub 提交哈希或文件摘要标识）。
    pub revision: String,

    /// GitHub Commits API 或单文件链接的 `ETag`。
    pub etag: Option<String>,

    /// 单文件链接的 `Last-Modified`。
    pub last_modified: Option<String>,

    /// 最近一次成功同步的时间（Unix 秒）；`0` 表示尚未同步成功过。
    pub synced_at: u64,

    /// 该订阅当前在词库目录里维护的 `.qj` 主干名列表（不含 `.qj`），用于取消勾选时清理旧文件。
    pub files: Vec<String>,

    /// 各子文件最近一次下载返回的 `ETag`（键为文件名），更新提交时未改动的子文件直接 304 跳过。
    pub file_etags: BTreeMap<String, String>,

    /// 各子文件最近一次编译后的词条数（键为主干名），跳过 304 的文件仍能汇总总词条数。
    pub file_entries: BTreeMap<String, usize>,

    /// 该订阅所有已同步词库的总词条数。
    pub entries_count: usize,

    /// 最近一次同步失败原因；成功后清零。
    pub last_error: Option<String>,
}

impl SyncState {
    /// 读落盘状态；文件不存在或损坏时退回空状态（下次重新同步即可恢复）。
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_else(|error| {
            tracing::warn!(path = %path.display(), %error, "subscription state unreadable, resetting");
            Self::default()
        })
    }

    /// 原子落盘：写同目录临时文件再改名，避免读端看到半份 JSON。
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let temp = path.with_extension(format!("json.tmp.{}", std::process::id()));
        std::fs::write(&temp, body)?;
        std::fs::rename(&temp, path)?;
        Ok(())
    }

    /// 当前 Unix 时间戳（秒）。
    pub fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs())
    }
}

impl EntryState {
    /// 修订号的短展示形式（GitHub 40 位哈希截前 7 位，其它按原样）。
    pub fn short_revision(&self) -> &str {
        if self.revision.len() >= 7 && self.revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            &self.revision[..7]
        } else {
            &self.revision
        }
    }
}
