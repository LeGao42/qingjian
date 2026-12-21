//! 在线词库订阅同步的错误类型；英文文案仅进日志，界面文案由各端按界面语言翻译。

use crate::DownloadError;

/// 一次订阅同步里可能出现的失败。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    #[error("invalid subscription spec: {0}")]
    InvalidSpec(String),

    #[error("network request failed: {0}")]
    Http(#[from] DownloadError),

    #[error("unexpected GitHub API response: {0}")]
    GithubResponse(String),

    #[error("failed to compile {file}: {reason}")]
    Compile { file: String, reason: String },

    #[error("filesystem error: {0}")]
    Io(String),
}
