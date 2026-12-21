//! 单条在线词库订阅配置（`[[dictionaries.subscriptions]]`）与雾凇拼音等预设构造。
//!
//! 仓库内不随包任何第三方 GPL 词库数据；预设只记录公开仓库地址与文件名，运行期由用户本机在线拉取。

use serde::{Deserialize, Serialize};

use super::DictSubscriptionKind;

/// 雾凇拼音预设的订阅标识。
pub const RIME_ICE_ID: &str = "rime-ice";

/// 雾凇拼音上游仓库（`owner/repo`）。
pub const RIME_ICE_REPO: &str = "iDvel/rime-ice";

/// 雾凇拼音默认分支。
pub const RIME_ICE_BRANCH: &str = "main";

/// 雾凇拼音词库目录。
pub const RIME_ICE_PATH: &str = "cn_dicts";

/// 雾凇拼音许可证（上游声明 GPL-3.0）。
pub const RIME_ICE_LICENSE: &str = "GPL-3.0-or-later";

/// 雾凇拼音默认勾选的词库文件。
pub const RIME_ICE_DEFAULT_FILES: [&str; 4] = [
    "base.dict.yaml",
    "ext.dict.yaml",
    "others.dict.yaml",
    "8105.dict.yaml",
];

/// 雾凇拼音可供用户按需勾选的全部词库文件（`tencent.dict.yaml` 缺省不勾，勾上时按随包词库派生读音）。
pub const RIME_ICE_AVAILABLE_FILES: [&str; 5] = [
    "base.dict.yaml",
    "ext.dict.yaml",
    "others.dict.yaml",
    "8105.dict.yaml",
    "tencent.dict.yaml",
];

/// 不能作为订阅产出文件名主干的保留名，避免与随包或内置约定混淆。
const RESERVED_IDS: [&str; 3] = ["base", "general", "idioms"];

/// 一条在线词库订阅。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DictSubscription {
    /// 订阅唯一标识，用作落盘 `.qj` 的文件名前缀（仅 ASCII 字母、数字、`-`、`_`）。
    pub id: String,

    /// 展示名称。
    pub name: String,

    /// 是否参与同步与启用；关闭时保留配置并跳过自动检查。
    pub enabled: bool,

    /// 订阅来源类型。
    pub kind: DictSubscriptionKind,

    /// GitHub 仓库（`owner/repo`），仅 `github_dir` 用。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repo: String,

    /// GitHub 分支名，仅 `github_dir` 用。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub branch: String,

    /// 仓库内的相对目录（如 `cn_dicts`），仅 `github_dir` 用。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,

    /// 要拉取的文件名列表，仅 `github_dir` 用。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,

    /// 远程词库文件直链（`https://...`），仅 `url` 用。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,

    /// 写入 `.qj` 元数据的许可证（SPDX 标识）；留空表示未知。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub license: String,
}

impl Default for DictSubscription {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            kind: DictSubscriptionKind::Url,
            repo: String::new(),
            branch: String::new(),
            path: String::new(),
            files: Vec::new(),
            url: String::new(),
            license: String::new(),
        }
    }
}

impl DictSubscription {
    /// 雾凇拼音（Rime Ice）预设：默认勾选 `base` / `ext` / `others` / `8105` 四份词库。
    pub fn rime_ice(name: impl Into<String>) -> Self {
        Self {
            id: RIME_ICE_ID.to_owned(),
            name: name.into(),
            enabled: true,
            kind: DictSubscriptionKind::GithubDir,
            repo: RIME_ICE_REPO.to_owned(),
            branch: RIME_ICE_BRANCH.to_owned(),
            path: RIME_ICE_PATH.to_owned(),
            files: RIME_ICE_DEFAULT_FILES
                .iter()
                .map(|file| (*file).to_owned())
                .collect(),
            url: String::new(),
            license: RIME_ICE_LICENSE.to_owned(),
        }
    }

    /// 从用户输入的一条远程链接建单文件订阅；自动把 GitHub / Gitee 的 `blob` 页面链接换算成直链。
    pub fn from_url(raw: &str, existing_ids: &[&str]) -> Option<Self> {
        let normalized = normalize_remote_url(raw)?;
        let raw_name = url_stem(&normalized);
        let name = if raw_name.is_empty() {
            normalized.clone()
        } else {
            raw_name.clone()
        };
        let id = unique_slug(&raw_name, existing_ids);
        Some(Self {
            id,
            name,
            enabled: true,
            kind: DictSubscriptionKind::Url,
            repo: String::new(),
            branch: String::new(),
            path: String::new(),
            files: Vec::new(),
            url: normalized,
            license: String::new(),
        })
    }

    /// 是不是雾凇拼音预设条目。
    pub fn is_rime_ice(&self) -> bool {
        self.id == RIME_ICE_ID
            || (self.kind == DictSubscriptionKind::GithubDir && self.repo == RIME_ICE_REPO)
    }

    /// 单个远程文件落进 `custom/dicts/` 时的文件名主干（不含 `.qj`）。
    pub fn stem_for_file(&self, file: &str) -> String {
        let base = strip_dict_extension(file);
        format!("{}-{base}", self.id)
    }

    /// 这条订阅当前勾选的全部 `.qj` 文件名主干。
    pub fn output_stems(&self) -> Vec<String> {
        match self.kind {
            DictSubscriptionKind::GithubDir => self
                .files
                .iter()
                .map(|file| self.stem_for_file(file))
                .collect(),
            DictSubscriptionKind::Url => vec![self.id.clone()],
        }
    }

    /// 供安全检查：id 与文件路径都不含路径穿越，来源字段完整。
    pub fn is_valid(&self) -> bool {
        if !is_safe_id(&self.id) {
            return false;
        }
        match self.kind {
            DictSubscriptionKind::GithubDir => {
                is_valid_repo(&self.repo)
                    && is_safe_segment(&self.branch)
                    && is_safe_rel_dir(&self.path)
                    && self.files.iter().all(|file| is_safe_filename(file))
            }
            DictSubscriptionKind::Url => is_https_url(&self.url),
        }
    }
}

/// 规范化用户粘贴的远程链接：只接受 `https://`，把 GitHub / Gitee 的 `blob` 页面链接换算成原始文件直链。
pub fn normalize_remote_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !is_https_url(trimmed) {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("https://github.com/") {
        let parts: Vec<&str> = rest.splitn(5, '/').collect();
        if parts.len() == 5 && parts[2] == "blob" && !parts[4].is_empty() {
            return Some(format!(
                "https://raw.githubusercontent.com/{}/{}/{}/{}",
                parts[0], parts[1], parts[3], parts[4]
            ));
        }
    }
    if let Some(rest) = trimmed.strip_prefix("https://gitee.com/") {
        let parts: Vec<&str> = rest.splitn(5, '/').collect();
        if parts.len() == 5 && parts[2] == "blob" && !parts[4].is_empty() {
            return Some(format!(
                "https://gitee.com/{}/{}/raw/{}/{}",
                parts[0], parts[1], parts[3], parts[4]
            ));
        }
    }
    Some(trimmed.to_owned())
}

/// 去掉常见词库扩展名，与 `qingjian-dictionary` 保持一致。
pub fn strip_dict_extension(file_name: &str) -> &str {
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

fn is_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if rest.is_empty() || url.chars().any(char::is_whitespace) {
        return false;
    }
    let host = rest.split('/').next().unwrap_or("");
    !host.is_empty() && host.contains('.')
}

fn is_valid_repo(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    !name.contains('/') && is_safe_segment(owner) && is_safe_segment(name)
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_safe_rel_dir(path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    path.split('/').all(is_safe_segment)
}

fn is_safe_filename(name: &str) -> bool {
    !name.contains('/') && !name.contains('\\') && is_safe_segment(name)
}

fn url_stem(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let last = without_query.rsplit('/').next().unwrap_or("");
    strip_dict_extension(last).to_owned()
}

fn unique_slug(raw: &str, existing_ids: &[&str]) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 40 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() || RESERVED_IDS.contains(&slug) {
        if slug.is_empty() {
            "sub-dict".to_owned()
        } else {
            format!("sub-{slug}")
        }
    } else {
        slug.to_owned()
    };
    if !existing_ids.contains(&base.as_str()) {
        return base;
    }
    for n in 2..=9999 {
        let candidate = format!("{base}-{n}");
        if !existing_ids.contains(&candidate.as_str()) {
            return candidate;
        }
    }
    format!("{base}-extra")
}
