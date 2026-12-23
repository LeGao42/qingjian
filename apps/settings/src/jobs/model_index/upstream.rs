//! 知意上游（Hugging Face `zhiyi-ime`）模型清单的后台拉取与缓存。
//! 缓存存在 `cache/model-index-upstream.json`，下次启动离线也能继续展示与启停已装模型。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use qingjian_download::upstream::{UpstreamModel, fetch_zhiyi_models};
use qingjian_download::{IndexState, Notify, Status};

use super::{Engine, ModelEntry};

const CACHE_FILE: &str = "model-index-upstream.json";

/// 知意上游模型清单的后台任务与状态。
pub struct UpstreamModelIndex {
    cache_dir: Option<PathBuf>,
    state: Arc<Mutex<IndexState<ModelEntry>>>,
    finished: Arc<AtomicBool>,
}

impl UpstreamModelIndex {
    /// 若缓存目录存在上次拉取的上游列表，先读出来兜底，避免首次切换空白闪烁。
    pub fn new(cache_dir: Option<PathBuf>) -> Self {
        let mut state = IndexState::default();
        if let Some(path) = cache_dir.as_deref().map(|dir| dir.join(CACHE_FILE))
            && let Ok(bytes) = std::fs::read(&path)
            && let Ok(models) = serde_json::from_slice::<Vec<UpstreamModel>>(&bytes)
        {
            state.items = convert_models(models);
            state.fetched_at = std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .ok();
        }
        Self {
            cache_dir,
            state: Arc::new(Mutex::new(state)),
            finished: Arc::default(),
        }
    }

    pub fn state(&self) -> IndexState<ModelEntry> {
        self.state
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default()
    }

    pub fn start(&mut self, notify: Option<Notify>) {
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if state.status == Status::Loading {
                return;
            }
            state.status = Status::Loading;
        }
        let state = Arc::clone(&self.state);
        let finished = Arc::clone(&self.finished);
        let cache = self.cache_dir.as_deref().map(|dir| dir.join(CACHE_FILE));
        std::thread::spawn(move || {
            let result = fetch_zhiyi_models();
            if let Ok(mut slot) = state.lock() {
                match result {
                    Ok(models) => {
                        tracing::info!(
                            what = "zhiyi_upstream",
                            count = models.len(),
                            "upstream zhiyi models fetched"
                        );
                        if let Some(path) = &cache
                            && let Ok(bytes) = serde_json::to_vec_pretty(&models)
                        {
                            save_cache(path, &bytes);
                        }
                        slot.items = convert_models(models);
                        slot.fetched_at = Some(SystemTime::now());
                        slot.status = Status::Fetched;
                    }
                    Err(error) => {
                        tracing::warn!(
                            what = "zhiyi_upstream",
                            %error,
                            "upstream zhiyi models not fetched"
                        );
                        slot.status = Status::Failed(error);
                    }
                }
            }
            finished.store(true, Ordering::Relaxed);
            if let Some(notify) = notify {
                notify();
            }
        });
    }

    /// 后台取完了没有（取完后只返回一次 `true`），界面据此重画。
    pub fn take_finished(&self) -> bool {
        self.finished.swap(false, Ordering::Relaxed)
    }
}

/// 切到「知意上游」源时，把上游知意模型与官方清单里的非知意模型（如含章·通变）及本机已装但不在上游列表里的旧知意模型合并。
pub fn merge_with_official(official: &[ModelEntry], upstream: &[ModelEntry]) -> Vec<ModelEntry> {
    merge_with_official_by(official, upstream, ModelEntry::installed)
}

fn merge_with_official_by(
    official: &[ModelEntry],
    upstream: &[ModelEntry],
    is_installed: impl Fn(&ModelEntry) -> bool,
) -> Vec<ModelEntry> {
    let mut out: Vec<ModelEntry> = upstream.to_vec();
    for entry in official {
        let non_zhiyi = entry.engine != Engine::Zhiyi;
        let kept_installed_zhiyi = entry.engine == Engine::Zhiyi
            && is_installed(entry)
            && !upstream.iter().any(|u| u.id == entry.id);
        if non_zhiyi || kept_installed_zhiyi {
            out.push(entry.clone());
        }
    }
    out
}

fn convert_models(models: Vec<UpstreamModel>) -> Vec<ModelEntry> {
    models
        .into_iter()
        .map(ModelEntry::from_upstream)
        .filter(ModelEntry::listed)
        .collect()
}

fn save_cache(path: &Path, bytes: &[u8]) {
    let part = path.with_extension("json.part");
    let saved = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&part, bytes))
        .and_then(|()| std::fs::rename(&part, path));
    if let Err(error) = saved {
        tracing::warn!(
            what = "zhiyi_upstream",
            path = %path.display(),
            %error,
            "upstream model index cache not saved"
        );
        let _ = std::fs::remove_file(&part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qingjian_download::{DirectFile, Install, Listing};

    fn sample_upstream(id: &str, engine_format: u16, tag: &str) -> UpstreamModel {
        UpstreamModel {
            id: id.to_owned(),
            name: format!("知意 {id}"),
            repo: format!("zhiyi-ime/{id}"),
            version: "zhen-mini-1212".to_owned(),
            tag: tag.to_owned(),
            engine_format,
            description: "超轻量循环编码器模型".to_owned(),
            license: "Apache-2.0".to_owned(),
            recommended: false,
            bytes: 15_000_000,
            files: vec![DirectFile {
                name: "model.safetensors".to_owned(),
                urls: vec![
                    "https://hf-mirror.com/zhiyi-ime/demo/resolve/abc/model.safetensors".to_owned(),
                ],
                sha256: Some("a".repeat(64)),
                bytes: 15_000_000,
            }],
        }
    }

    #[test]
    fn upstream_entry_uses_direct_files_accepts_v4_blocks_future_and_tracks_tag() {
        let v4 = ModelEntry::from_upstream(sample_upstream(
            "zhiyi-mini",
            4,
            "upstream-zhiyi-mini-abcdef123456",
        ));
        assert!(v4.listed());
        assert!(!v4.needs_newer_app());
        let target = v4.target().expect("v4 target");
        assert_eq!(target.tag, "upstream-zhiyi-mini-abcdef123456");
        assert!(matches!(
            target.install,
            Install::DirectFiles { ref install_dir, ref files }
                if install_dir == "models/zhiyi-mini" && files.len() == 1
        ));

        let future = ModelEntry::from_upstream(sample_upstream(
            "zhiyi-next",
            99,
            "upstream-zhiyi-next-123456abcdef",
        ));
        assert!(future.listed());
        assert!(future.needs_newer_app());

        let root = std::env::temp_dir().join(format!(
            "qingjian-settings-upstream-tag-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let dir = v4.install_path(&root);
        std::fs::create_dir_all(&dir).unwrap();
        // 从青简官方版切到知意上游源时，旧 tag 触发「更新」提示
        std::fs::write(
            dir.join(qingjian_download::RELEASE_TAG_FILE),
            "zhiyi-mini-2026-11-30",
        )
        .unwrap();
        assert!(v4.outdated_in(&root));

        // 安装上游版本写入上游 tag 后不再提示过期
        std::fs::write(
            dir.join(qingjian_download::RELEASE_TAG_FILE),
            "upstream-zhiyi-mini-abcdef123456",
        )
        .unwrap();
        assert!(!v4.outdated_in(&root));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_keeps_hanzhang_and_installed_legacy_zhiyi() {
        let official = ModelEntry::fallback();
        let upstream = vec![
            ModelEntry::from_upstream(sample_upstream("zhiyi-flash", 4, "upstream-flash-1")),
            ModelEntry::from_upstream(sample_upstream("zhiyi-mini", 4, "upstream-mini-1")),
        ];

        // 假设旧版 zhiyi 已装，其余未装
        let merged = merge_with_official_by(&official, &upstream, |entry| entry.id == "zhiyi");
        let ids: Vec<&str> = merged.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(
            ids,
            ["zhiyi-flash", "zhiyi-mini", "zhiyi", "hanzhang-tongbian"]
        );

        // 上游首次尚未拉回时，保留已装知意模型与含章·通变，避免卡片突然消失
        let while_loading =
            merge_with_official_by(&official, &[], |entry| entry.id == "zhiyi-feather");
        let ids: Vec<&str> = while_loading
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(ids, ["zhiyi-feather", "hanzhang-tongbian"]);
    }
}
