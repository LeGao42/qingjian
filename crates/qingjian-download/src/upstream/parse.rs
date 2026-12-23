//! 解析 Hugging Face `/api/models/<repo>?blobs=true` 响应与上游 `config.json`，
//! 抽出所需运行时文件清单、精确 SHA-256 与引擎格式兼容级别。

use serde::Deserialize;

use super::catalog::UpstreamSpec;
use super::model::UpstreamModel;
use crate::{DirectFile, DownloadError, is_safe_name};

/// 推理必须具备的核心文件。
const REQUIRED_FILES: [&str; 4] = [
    "model.safetensors",
    "config.json",
    "tokenizer.json",
    "unified_vocab.json",
];

/// 若上游仓库存在则一并下载的辅助文件（解码器行表、候选分词器、许可证）。
const OPTIONAL_FILES: [&str; 3] = ["next_rows.json", "tokenizer.candidates.json", "LICENSE"];

/// 遇到此版引擎不认识的未来架构时返回该格式号，让设置页提示「需要新版输入法」而不强行下载。
pub(super) const FUTURE_ENGINE_FORMAT: u16 = 99;

#[derive(Deserialize)]
pub(super) struct HfModelInfo {
    pub sha: String,

    #[serde(default, rename = "lastModified")]
    pub last_modified: String,

    #[serde(default)]
    pub siblings: Vec<HfSibling>,
}

#[derive(Deserialize)]
pub(super) struct HfSibling {
    pub rfilename: String,

    #[serde(default)]
    pub size: u64,

    #[serde(default)]
    pub lfs: Option<HfLfs>,
}

#[derive(Deserialize)]
pub(super) struct HfLfs {
    pub sha256: String,

    #[serde(default)]
    pub size: u64,
}

#[derive(Deserialize, Default)]
struct UpstreamConfigProbe {
    #[serde(default)]
    architecture: String,

    #[serde(default)]
    name: String,

    #[serde(default)]
    license: String,

    #[serde(default)]
    encoder: Option<EncoderProbe>,

    #[serde(default)]
    next_word: Option<NextWordProbe>,
}

#[derive(Deserialize, Default)]
struct EncoderProbe {
    #[serde(default, rename = "loop")]
    loop_cfg: Option<serde_json::Value>,
}

#[derive(Deserialize, Default)]
struct NextWordProbe {
    #[serde(default)]
    light_cross_attention: Option<String>,
}

pub(super) fn parse_model_info(bytes: &[u8]) -> Result<HfModelInfo, DownloadError> {
    let info: HfModelInfo =
        serde_json::from_slice(bytes).map_err(|e| DownloadError::BadIndex(e.to_string()))?;
    if info.sha.len() < 7 || !info.sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(DownloadError::BadIndex(
            "upstream model sha is missing or malformed".to_owned(),
        ));
    }
    Ok(info)
}

/// 综合 Hugging Face 文件清单与 `config.json` 构造一条 [`UpstreamModel`]。
pub(super) fn build_upstream_model(
    spec: UpstreamSpec,
    info: &HfModelInfo,
    config_bytes: Option<&[u8]>,
    hosts: &[String],
) -> Result<UpstreamModel, DownloadError> {
    let probe: UpstreamConfigProbe = config_bytes
        .and_then(|b| serde_json::from_slice(b).ok())
        .unwrap_or_default();

    let sha = info.sha.as_str();
    let short_sha = &sha[..sha.len().min(12)];
    let tag = format!("upstream-{}-{short_sha}", spec.id);

    let mut files = Vec::new();
    let mut total_bytes = 0u64;

    for &name in REQUIRED_FILES.iter().chain(OPTIONAL_FILES.iter()) {
        let required = REQUIRED_FILES.contains(&name);
        let Some(sibling) = info.siblings.iter().find(|s| s.rfilename == name) else {
            if required {
                return Err(DownloadError::BadManifest(format!(
                    "upstream {} missing required file {name}",
                    spec.repo
                )));
            }
            continue;
        };
        if !is_safe_name(&sibling.rfilename) {
            return Err(DownloadError::BadManifest(format!(
                "unsafe upstream file name {}",
                sibling.rfilename
            )));
        }
        let size = sibling
            .lfs
            .as_ref()
            .filter(|lfs| lfs.size > 0)
            .map_or(sibling.size, |lfs| lfs.size);
        if size == 0 {
            return Err(DownloadError::BadManifest(format!(
                "upstream {} file {name} has zero size",
                spec.repo
            )));
        }
        let sha256 = sibling
            .lfs
            .as_ref()
            .map(|lfs| lfs.sha256.to_ascii_lowercase());
        if let Some(hash) = &sha256
            && (hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(DownloadError::BadManifest(format!(
                "upstream {} file {name} has malformed sha256",
                spec.repo
            )));
        }
        let urls = hosts
            .iter()
            .map(|host| format!("{host}/{}/resolve/{sha}/{name}", spec.repo))
            .collect();
        total_bytes = total_bytes
            .checked_add(size)
            .ok_or_else(|| DownloadError::BadManifest("upstream size overflow".to_owned()))?;
        files.push(DirectFile {
            name: name.to_owned(),
            urls,
            bytes: size,
            sha256,
        });
    }

    let engine_format = detect_engine_format(&probe);
    let version = format_version(&probe.name, &info.last_modified, short_sha);
    let license = if probe.license.is_empty() {
        "Apache-2.0".to_owned()
    } else {
        probe.license
    };

    Ok(UpstreamModel {
        id: spec.id.to_owned(),
        name: spec.name.to_owned(),
        repo: spec.repo.to_owned(),
        version,
        tag,
        engine_format,
        description: spec.description.to_owned(),
        license,
        recommended: spec.recommended,
        bytes: total_bytes,
        files,
    })
}

/// 根据上游 `config.json` 推导所需最低引擎格式版本：
/// 未知架构或未知交叉注意力变体一律标为 [`FUTURE_ENGINE_FORMAT`]，避免旧引擎误下载崩溃。
fn detect_engine_format(probe: &UpstreamConfigProbe) -> u16 {
    if !probe.architecture.is_empty() && probe.architecture != "zhiyi-unified" {
        return FUTURE_ENGINE_FORMAT;
    }
    if let Some(nw) = &probe.next_word
        && let Some(kind) = nw.light_cross_attention.as_deref()
        && !kind.to_ascii_lowercase().contains("cosine")
    {
        return FUTURE_ENGINE_FORMAT;
    }
    let has_loop = probe
        .encoder
        .as_ref()
        .is_some_and(|enc| enc.loop_cfg.is_some());
    if has_loop || probe.next_word.is_some() {
        4
    } else {
        3
    }
}

/// 从 `config.json` 的 `name`（如 `"Zhiyi zhen-feather-1212 (4-bit)"`）提炼简洁版本名，缺省退回日期或短哈希。
fn format_version(config_name: &str, last_modified: &str, short_sha: &str) -> String {
    let trimmed = config_name.trim();
    let stripped = trimmed
        .strip_prefix("Zhiyi ")
        .or_else(|| trimmed.strip_prefix("知意 "))
        .unwrap_or(trimmed);
    let clean = stripped.split(" (").next().unwrap_or(stripped).trim();
    if !clean.is_empty() {
        return clean.to_owned();
    }
    if last_modified.len() >= 10 {
        return last_modified[..10].to_owned();
    }
    short_sha.to_owned()
}
