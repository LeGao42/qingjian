//! 后台定时检查与更新订阅词库的调度器：壳在自己的定时器里调 [`poll`](Self::poll)，到点起一次性后台线程同步，不阻塞输入。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use qingjian_dictionary::Dictionary;

use super::{Endpoints, Subscription, SyncState, sync_subscriptions};

/// 一天的秒数。
const SECS_PER_DAY: u64 = 24 * 60 * 60;

/// 进程刚启动时先缓一小段再检查，避免抢占冷启动资源。
const STARTUP_DELAY: Duration = Duration::from_secs(20);

/// 同步失败（断网、超时）后的最短重试间隔。
const RETRY_INTERVAL_SECS: u64 = 60 * 60;

/// 后台周期检查在线词库订阅的调度器，风格与 `qingjian_update::Checker` 对齐。
pub struct SubscriptionChecker {
    state_path: PathBuf,

    dicts_dir: PathBuf,

    state: Arc<Mutex<SyncState>>,

    in_flight: Arc<AtomicBool>,

    attempted_at: Arc<AtomicU64>,

    started_at: Instant,
}

impl SubscriptionChecker {
    pub fn new(state_path: PathBuf, dicts_dir: PathBuf) -> Self {
        let state = SyncState::load(&state_path);
        Self {
            state: Arc::new(Mutex::new(state)),
            state_path,
            dicts_dir,
            in_flight: Arc::new(AtomicBool::new(false)),
            attempted_at: Arc::new(AtomicU64::new(0)),
            started_at: Instant::now(),
        }
    }

    /// 给定上次检查时间与自动检查周期（天，0 = 仅手动），判断是否已到点。
    pub fn is_due(checked_at: u64, now: u64, interval_days: u32) -> bool {
        if interval_days == 0 {
            return false;
        }
        let interval = u64::from(interval_days).saturating_mul(SECS_PER_DAY);
        checked_at == 0 || now.saturating_sub(checked_at) >= interval
    }

    /// 到点就在后台线程同步一次启用中的订阅：周期大于 0、有启用订阅、启动已过缓冲期、距上次尝试超 1 小时且当前无在飞任务。
    pub fn poll(
        &self,
        interval_days: u32,
        subscriptions: &[Subscription],
        load_references: impl FnOnce() -> Vec<Dictionary> + Send + 'static,
    ) {
        if interval_days == 0 || !subscriptions.iter().any(|sub| sub.enabled) {
            return;
        }
        if self.started_at.elapsed() < STARTUP_DELAY {
            return;
        }
        if self.in_flight.load(Ordering::Acquire) {
            return;
        }
        let now = SyncState::now();
        let retry_ok =
            now.saturating_sub(self.attempted_at.load(Ordering::Relaxed)) >= RETRY_INTERVAL_SECS;
        if !retry_ok {
            return;
        }
        let cached_due = {
            let guard = self.lock();
            Self::is_due(guard.checked_at, now, interval_days)
        };
        if !cached_due {
            return;
        }
        // 设置程序可能刚手动同步过：起线程前先从盘重读一次，免得重复检查
        let disk_state = SyncState::load(&self.state_path);
        let disk_due = Self::is_due(disk_state.checked_at, now, interval_days);
        *self.lock() = disk_state;
        if !disk_due {
            return;
        }
        if self.in_flight.swap(true, Ordering::AcqRel) {
            return;
        }
        self.attempted_at.store(now, Ordering::Relaxed);
        let subs = subscriptions.to_vec();
        let state_path = self.state_path.clone();
        let dicts_dir = self.dicts_dir.clone();
        let state = Arc::clone(&self.state);
        let in_flight = Arc::clone(&self.in_flight);
        std::thread::spawn(move || {
            let mut loader = Some(load_references);
            let mut load = || loader.take().map_or_else(Vec::new, |f| f());
            let mut ignore = |_| {};
            let report = sync_subscriptions(
                &subs,
                &dicts_dir,
                &state_path,
                &Endpoints::default(),
                &mut load,
                &mut ignore,
            );
            tracing::info!(
                checked = report.checked,
                updated = report.updated,
                unchanged = report.unchanged,
                failed = report.failed.len(),
                "background dictionary subscription check finished"
            );
            let updated_state = SyncState::load(&state_path);
            *state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = updated_state;
            in_flight.store(false, Ordering::Release);
        });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SyncState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
