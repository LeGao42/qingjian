//! 在线词库订阅的后台同步任务：在独立线程里拉取并编译词库，实时回报进度并叫醒设置窗口。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bamboo_slip::Waker;
use qingjian_download::subscriptions::{
    Endpoints, STATE_FILE, Source, Subscription, SyncError, SyncProgress, SyncReport, SyncState,
    sync_subscriptions,
};
use qingjian_platform::{DictSubscription, DictSubscriptionKind};

use crate::i18n::{tr, tr_args};
use crate::jobs::download::{cache_dir, describe};
use crate::library::Kind;

/// 订阅同步任务状态与缓存落盘视图。
pub struct DictSyncJob {
    state_path: Option<PathBuf>,

    state: SyncState,

    running: bool,

    progress: Arc<Mutex<Option<SyncProgress>>>,

    result: Arc<Mutex<Option<SyncReport>>>,
}

impl DictSyncJob {
    /// 启动时读一次缓存文件，界面立刻能显示上次检查与各订阅的同步时间。
    pub fn load() -> Self {
        let state_path = cache_dir().map(|dir| dir.join(STATE_FILE));
        let state = state_path
            .as_deref()
            .map(SyncState::load)
            .unwrap_or_default();
        Self {
            state_path,
            state,
            running: false,
            progress: Arc::new(Mutex::new(None)),
            result: Arc::new(Mutex::new(None)),
        }
    }

    /// 重读缓存文件：后台输入法自动同步过之后，重新进入词库页立即看到最新状态。
    pub fn refresh_state(&mut self) {
        if let Some(path) = &self.state_path {
            self.state = SyncState::load(path);
        }
    }

    pub fn running(&self) -> bool {
        self.running
    }

    pub fn progress(&self) -> Option<SyncProgress> {
        self.progress.lock().ok()?.clone()
    }

    pub fn state(&self) -> &SyncState {
        &self.state
    }

    /// 删掉一条订阅时，同步清理它的缓存记录。
    pub fn forget(&mut self, id: &str) {
        if self.state.entries.remove(id).is_some()
            && let Some(path) = &self.state_path
            && let Err(error) = self.state.save(path)
        {
            tracing::warn!(%error, "failed to prune removed subscription state");
        }
    }

    /// 启动一次后台同步；`only_id` 为 `None` 时同步全部启用中的订阅。
    pub fn start(
        &mut self,
        subscriptions: &[DictSubscription],
        only_id: Option<&str>,
        waker: Option<Waker>,
    ) -> Result<(), String> {
        if self.running {
            return Ok(());
        }
        let dicts_dir = Kind::Dictionary
            .user_dir()
            .ok_or_else(|| tr("common.no_data_dir").to_owned())?;
        let state_path = self
            .state_path
            .clone()
            .ok_or_else(|| tr("common.no_data_dir").to_owned())?;
        let targets: Vec<Subscription> = subscriptions
            .iter()
            .filter(|sub| sub.enabled && only_id.is_none_or(|id| sub.id == id))
            .map(to_spec)
            .collect();
        if targets.is_empty() {
            return Err(tr("dictionaries.sub_sync_none").to_owned());
        }
        self.running = true;
        if let Ok(mut slot) = self.progress.lock() {
            *slot = None;
        }
        let progress_slot = Arc::clone(&self.progress);
        let result_slot = Arc::clone(&self.result);
        std::thread::spawn(move || {
            let mut load_refs = crate::library::reference_dictionaries;
            let mut on_progress = |progress: SyncProgress| {
                if let Ok(mut slot) = progress_slot.lock() {
                    *slot = Some(progress);
                }
                if let Some(waker) = &waker {
                    waker.wake();
                }
            };
            let report = sync_subscriptions(
                &targets,
                &dicts_dir,
                &state_path,
                &Endpoints::default(),
                &mut load_refs,
                &mut on_progress,
            );
            if let Ok(mut slot) = progress_slot.lock() {
                *slot = None;
            }
            if let Ok(mut slot) = result_slot.lock() {
                *slot = Some(report);
            }
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        Ok(())
    }

    /// 取回完成的同步结果，刷新本地缓存状态。
    pub fn finish(&mut self) -> Option<SyncReport> {
        let report = self.result.lock().ok()?.take()?;
        self.running = false;
        self.refresh_state();
        Some(report)
    }

    /// 把同步报告格式化成一行用户可读提示。
    pub fn format_report(report: &SyncReport) -> String {
        if report.checked == 0 {
            return tr("dictionaries.sub_sync_none").to_owned();
        }
        if !report.failed.is_empty() {
            let (name, error) = &report.failed[0];
            return tr_args(
                "dictionaries.sub_sync_failed",
                &[("name", name), ("error", &describe_sync_error(error))],
            );
        }
        if report.updated > 0 {
            return tr_args("dictionaries.sub_sync_updated", &[("n", &report.updated)]);
        }
        tr("dictionaries.sub_sync_uptodate").to_owned()
    }
}

/// 把配置项转换成下载器用的规格。
pub fn to_spec(sub: &DictSubscription) -> Subscription {
    let source = match sub.kind {
        DictSubscriptionKind::GithubDir => Source::GithubDir {
            repo: sub.repo.clone(),
            branch: sub.branch.clone(),
            path: sub.path.clone(),
            files: sub.files.clone(),
        },
        DictSubscriptionKind::Url => Source::Url {
            url: sub.url.clone(),
        },
    };
    Subscription {
        id: sub.id.clone(),
        name: sub.name.clone(),
        enabled: sub.enabled,
        source,
        license: sub.license.clone(),
    }
}

/// 同步错误按当前界面语言转成简短说明。
pub fn describe_sync_error(error: &SyncError) -> String {
    match error {
        SyncError::Http(download) => describe(download),
        SyncError::Compile { file, reason } => tr_args(
            "dictionaries.sub_compile_failed",
            &[("file", file), ("error", reason)],
        ),
        SyncError::GithubResponse(detail)
        | SyncError::InvalidSpec(detail)
        | SyncError::Io(detail) => detail.clone(),
    }
}
