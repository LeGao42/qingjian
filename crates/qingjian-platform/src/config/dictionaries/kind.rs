//! 在线词库订阅的来源类型：GitHub 仓库目录或单个远程词库文件链接。

use serde::{Deserialize, Serialize};

/// 订阅来源类型。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictSubscriptionKind {
    /// GitHub 仓库里的词库目录（例如 `iDvel/rime-ice` 的 `cn_dicts/`），按最新提交判断是否有更新。
    GithubDir,

    /// 单个远程词库文件链接（`.dict.yaml` / `.tsv` / `.txt` / `.qj` / `.qjz`），按 ETag / Last-Modified 判断更新。
    #[default]
    Url,
}

impl DictSubscriptionKind {
    /// 写入 `config.toml` 的枚举键名。
    pub fn key(self) -> &'static str {
        match self {
            Self::GithubDir => "github_dir",
            Self::Url => "url",
        }
    }
}
