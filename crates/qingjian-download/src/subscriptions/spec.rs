//! 在线词库订阅的规格定义：来源（GitHub 仓库目录或远程单文件链接）与服务端点配置。

use crate::path::{is_safe_name, is_safe_rel_path};

use super::SyncError;

/// 单条在线词库订阅。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    /// 订阅唯一标识，用作落盘 `.qj` 的主干或前缀。
    pub id: String,

    /// 展示名称（写进 `.qj` 元数据与进度报告）。
    pub name: String,

    /// 是否启用；关闭时同步跳过它。
    pub enabled: bool,

    /// 远程来源。
    pub source: Source,

    /// 写入 `.qj` 元数据的许可证（SPDX 标识）；空串表示未知。
    pub license: String,
}

/// 订阅的远程来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// GitHub 仓库里的一个目录及选中的词库文件名列表。
    GithubDir {
        /// `owner/repo`。
        repo: String,

        /// 分支名（如 `main`）。
        branch: String,

        /// 仓库内相对目录（如 `cn_dicts`，根目录可为空）。
        path: String,

        /// 勾选的文件名列表（如 `["base.dict.yaml", "8105.dict.yaml"]`）。
        files: Vec<String>,
    },

    /// 单个远程词库文件链接（`.dict.yaml` / `.tsv` / `.txt` / `.qj` / `.qjz`）。
    Url { url: String },
}

/// GitHub API 与 Raw 文件的服务端基址；测试里指向本地 mock 服务器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub github_api: String,

    pub github_raw: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            github_api: "https://api.github.com".to_owned(),
            github_raw: "https://raw.githubusercontent.com".to_owned(),
        }
    }
}

impl Subscription {
    /// 校验标识、仓库、目录与文件名，防路径穿越或非法链接。
    pub fn validate(&self) -> Result<(), SyncError> {
        if !is_safe_id(&self.id) {
            return Err(SyncError::InvalidSpec(format!("unsafe id `{}`", self.id)));
        }
        match &self.source {
            Source::GithubDir {
                repo,
                branch,
                path,
                files,
            } => {
                let Some((owner, name)) = repo.split_once('/') else {
                    return Err(SyncError::InvalidSpec(format!("invalid repo `{repo}`")));
                };
                if name.contains('/') || !is_safe_name(owner) || !is_safe_name(name) {
                    return Err(SyncError::InvalidSpec(format!("invalid repo `{repo}`")));
                }
                if !is_safe_name(branch) {
                    return Err(SyncError::InvalidSpec(format!("invalid branch `{branch}`")));
                }
                if !path.is_empty() && !is_safe_rel_path(path) {
                    return Err(SyncError::InvalidSpec(format!("invalid path `{path}`")));
                }
                for file in files {
                    if !is_safe_name(file) {
                        return Err(SyncError::InvalidSpec(format!("invalid file `{file}`")));
                    }
                }
            }
            Source::Url { url } => {
                let allowed = url.starts_with("https://")
                    || url.starts_with("http://127.0.0.1")
                    || url.starts_with("http://localhost");
                if !allowed || url.chars().any(char::is_whitespace) {
                    return Err(SyncError::InvalidSpec(format!("invalid url `{url}`")));
                }
            }
        }
        Ok(())
    }

    /// 仓库里单个文件落盘后的 `.qj` 主干名（不含 `.qj`）。
    pub fn stem_for_file(&self, file: &str) -> String {
        format!("{}-{}", self.id, strip_extension(file))
    }

    /// 这条订阅当前勾选的全部 `.qj` 主干名。
    pub fn output_stems(&self) -> Vec<String> {
        match &self.source {
            Source::GithubDir { files, .. } => {
                files.iter().map(|file| self.stem_for_file(file)).collect()
            }
            Source::Url { .. } => vec![self.id.clone()],
        }
    }
}

/// 去掉常见词库扩展名。
pub(crate) fn strip_extension(file_name: &str) -> &str {
    for suffix in [
        ".dict.yaml",
        ".yaml",
        ".yml",
        ".tsv",
        ".txt",
        ".scel",
        ".qjz",
        ".qj",
    ] {
        if let Some(stem) = file_name.strip_suffix(suffix)
            && !stem.is_empty()
        {
            return stem;
        }
    }
    file_name
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
