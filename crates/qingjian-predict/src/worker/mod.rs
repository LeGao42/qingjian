//! 后台线程：合并请求、防抖、限频、查缓存、发网络请求、回结果。

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use qingjian_core::{CloudActivity, Prediction, PredictionKind, PredictionRequest};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::{AbortHandle, JoinSet};

use crate::prompt::Reply;

use crate::cache::PredictionCache;
use crate::chat_client::ChatClient;
use crate::error::PredictError;
use crate::pacing::Pacing;
use crate::suspension::Suspension;

#[cfg(test)]
mod tests;

/// 缓存条数。
const CACHE_CAPACITY: usize = 64;

/// 组句 / 问字联想共用槽位；独立翻译不向界面暴露云联想呼吸动效。
const COMPOSITION_SLOT: usize = 2;

/// 自动联想只有等待明显长于普通打字节拍（如冷却倒计时或较长停键等待）时才展示蓄力进度，
/// 避免默认 300ms 停键防抖在连续打字期间反复显隐闪动。
const SHOW_WAITING_THRESHOLD: Duration = Duration::from_millis(500);

/// 自动联想蓄力云的静默缓冲时长（与渲染层一致），用于判断切入 `Fetching` 时蓄力云是否已显现。
const WAITING_QUIET_GRACE: Duration = Duration::from_millis(320);

pub struct Worker {
    /// 请求入口。主线程 drop 掉发送端后线程自然退出。
    requests: UnboundedReceiver<Option<PredictionRequest>>,

    /// 结果出口。
    responses: Sender<Prediction>,

    /// 网络客户端。
    client: ChatClient,

    /// 防抖与最短间隔。
    pacing: Pacing,

    /// 结果缓存。
    cache: PredictionCache,

    /// 余额不足、密钥无效后的暂停。
    suspension: Suspension,

    /// 实时汇报给界面的组句 / 问字联想阶段。
    activity: Arc<Mutex<CloudActivity>>,
}

/// 缓存里存的是解析后的回复。
type Cached = Reply;

fn request_slot(kind: PredictionKind) -> usize {
    match kind {
        PredictionKind::CandidateTranslation => 0,
        PredictionKind::Translate => 1,
        PredictionKind::Compose | PredictionKind::Question => COMPOSITION_SLOT,
    }
}

impl Worker {
    pub fn new(
        requests: UnboundedReceiver<Option<PredictionRequest>>,
        responses: Sender<Prediction>,
        client: ChatClient,
        debounce: Duration,
        min_interval: Duration,
    ) -> Self {
        Self {
            requests,
            responses,
            client,
            pacing: Pacing {
                debounce,
                min_interval,
            },
            cache: PredictionCache::with_capacity(CACHE_CAPACITY),
            suspension: Suspension::default(),
            activity: Arc::new(Mutex::new(CloudActivity::Idle)),
        }
    }

    /// 绑定共享的实时阶段状态，供前端在停键蓄力与请求在途时绘制微动画。
    pub fn with_activity(mut self, activity: Arc<Mutex<CloudActivity>>) -> Self {
        self.activity = activity;
        self
    }

    fn set_activity(&self, state: CloudActivity) {
        if let Ok(mut guard) = self.activity.lock() {
            *guard = state;
        }
    }

    /// 阻塞运行直到发送端全部关闭。
    pub fn run(mut self) -> Result<(), PredictError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(self.run_async());
        Ok(())
    }

    async fn run_async(&mut self) {
        // 每类最多一条在途、一条待发；组句与问字共享槽位，独立翻译不因继续输入而取消。
        let mut pending: [Option<PredictionRequest>; 3] = [None, None, None];
        let mut active: [Option<(AbortHandle, bool)>; 3] = [None, None, None];
        let mut jobs: JoinSet<(PredictionRequest, Result<Cached, PredictError>, Instant)> =
            JoinSet::new();
        let mut last_sent: Option<Instant> = None;
        let mut changed = Instant::now();
        let mut announced_wait: Option<(u64, Instant, bool)> = None;
        loop {
            let mut ready = pending
                .iter()
                .zip(&active)
                .filter_map(|(request, task)| request.as_ref().filter(|_| task.is_none()))
                .peekable();
            let has_ready = ready.peek().is_some();
            let mut delay = Duration::ZERO;
            for request in ready {
                let since_sent = last_sent
                    .filter(|_| self.cache.get(&PredictionCache::key(request)).is_none())
                    .map(|sent| sent.elapsed());
                delay = delay.max(
                    self.pacing
                        .delay(request.manual, changed.elapsed(), since_sent),
                );
            }
            if active[COMPOSITION_SLOT].is_none()
                && let Some(request) = pending[COMPOSITION_SLOT].as_ref()
            {
                let now = Instant::now();
                let cached = self.cache.get(&PredictionCache::key(request)).is_some();
                if !cached && self.suspension.is_active(now) {
                    announced_wait = None;
                    self.set_activity(CloudActivity::Idle);
                } else {
                    let since_sent = last_sent.filter(|_| !cached).map(|sent| sent.elapsed());
                    let wait = self
                        .pacing
                        .delay(request.manual, changed.elapsed(), since_sent);
                    let show_wait =
                        !wait.is_zero() && (request.manual || wait > SHOW_WAITING_THRESHOLD);
                    if show_wait && announced_wait.is_none_or(|(seq, _, _)| seq != request.sequence)
                    {
                        announced_wait = Some((request.sequence, now, request.manual));
                        self.set_activity(CloudActivity::Waiting {
                            sequence: request.sequence,
                            started: now,
                            duration: wait,
                            manual: request.manual,
                        });
                    } else if !show_wait && announced_wait.is_none() {
                        self.set_activity(CloudActivity::Idle);
                    }
                }
            }
            tokio::select! {
            biased;
            message = self.requests.recv() => {
                let Some(message) = message else {
                    self.set_activity(CloudActivity::Idle);
                    return;
                };
                let cancel_composition = match message {
                    Some(request) => {
                        let slot = request_slot(request.kind);
                        pending[slot] = Some(request);
                        changed = Instant::now();
                        if slot == COMPOSITION_SLOT {
                            announced_wait = None;
                            self.set_activity(CloudActivity::Idle);
                        }
                        slot == COMPOSITION_SLOT
                    }
                    None => {
                        // None 沿用清空全部待发请求的语义，但不撤销已发出的独立翻译。
                        pending = [None, None, None];
                        announced_wait = None;
                        self.set_activity(CloudActivity::Idle);
                        true
                    }
                };
                if cancel_composition && let Some((handle, obsolete)) = &mut active[COMPOSITION_SLOT] {
                    *obsolete = true;
                    handle.abort();
                }
            }
            result = jobs.join_next(), if !jobs.is_empty() => {
                match result.expect("nonempty prediction tasks") {
                    Ok((request, reply, start)) => {
                        let slot = request_slot(request.kind);
                        let (_, obsolete) = active[slot].take().expect("active prediction task");
                        if slot == COMPOSITION_SLOT && pending[COMPOSITION_SLOT].is_none() {
                            self.set_activity(CloudActivity::Idle);
                        }
                        if !obsolete {
                            self.finish(&request, reply, start);
                        }
                    }
                    Err(error) => {
                        assert!(error.is_cancelled(), "prediction task panicked: {error}");
                        for (slot, entry) in active.iter_mut().enumerate() {
                            if entry
                                .as_ref()
                                .is_some_and(|(handle, _)| handle.id() == error.id())
                            {
                                *entry = None;
                                if slot == COMPOSITION_SLOT && pending[COMPOSITION_SLOT].is_none() {
                                    self.set_activity(CloudActivity::Idle);
                                }
                            }
                        }
                    }
                }
            }

            _ = tokio::time::sleep(delay), if has_ready => {
                let start = Instant::now();
                for slot in 0..pending.len() {
                    // abort 之后仍等 JoinSet 确认旧 future 已丢弃，不叠发同类付费调用。
                    if active[slot].is_some() {
                        continue;
                    }
                    let Some(request) = pending[slot].take() else {
                        continue;
                    };
                    let wait_origin = if slot == COMPOSITION_SLOT {
                        announced_wait.take()
                    } else {
                        None
                    };
                    if let Some(reply) = self.cache.get(&PredictionCache::key(&request)) {
                        tracing::debug!(sequence = request.sequence, kind = ?request.kind, "Prediction cache hit");
                        if slot == COMPOSITION_SLOT {
                            self.set_activity(CloudActivity::Idle);
                        }
                        self.reply(request.sequence, reply.clone());
                    } else if self.suspension.active(start) {
                        if slot == COMPOSITION_SLOT {
                            self.set_activity(CloudActivity::Idle);
                        }
                        self.give_up(&request);
                    } else {
                        if slot == COMPOSITION_SLOT {
                            let from_waiting = wait_origin.is_some_and(|(seq, waited_at, manual)| {
                                seq == request.sequence
                                    && (manual
                                        || start.saturating_duration_since(waited_at)
                                            >= WAITING_QUIET_GRACE)
                            });
                            self.set_activity(CloudActivity::Fetching {
                                sequence: request.sequence,
                                started: start,
                                from_waiting,
                            });
                        }
                        let client = self.client.clone();
                        let handle = jobs.spawn(async move {
                            let reply = client.complete(&request).await;
                            (request, reply, start)
                        });
                        active[slot] = Some((handle, false));
                        // 取消与失败也消耗间隔；缓存命中不推迟下次网络请求。
                        last_sent = Some(start);
                    }
                }
            }
            }
        }
    }

    fn finish(
        &mut self,
        request: &PredictionRequest,
        result: Result<Cached, PredictError>,
        started: Instant,
    ) {
        match result {
            Ok(reply) => {
                tracing::info!(
                    sequence = request.sequence,
                    elapsed_ms = started.elapsed().as_millis(),
                    words = reply.words.len(),
                    sentence = reply.sentence.is_some(),
                    "Prediction done"
                );
                // 空回复不进缓存：模型偶尔什么都不给（问字尤其），缓存住就等于这个问题以后永远没答案，
                // 用户重打一遍也只会命中缓存（2026-09-07 `?mumumu` 就是这么卡住的）
                if !reply.is_empty() {
                    self.cache
                        .insert(PredictionCache::key(request), reply.clone());
                }
                self.reply(request.sequence, reply);
            }
            Err(error) => {
                if !self.suspension.record(
                    error.is_account_failure(),
                    &error,
                    Instant::now(),
                    "prediction",
                ) {
                    tracing::warn!(sequence = request.sequence, %error, "Prediction failed");
                }
                self.give_up(request);
            }
        }
    }

    /// 没问成（出错、暂停中）：翻译是用户点了在等的，回一条空结果让壳当场说失败，不必干等到超时；联想照旧不回。
    fn give_up(&self, request: &PredictionRequest) {
        if matches!(
            request.kind,
            PredictionKind::Translate | PredictionKind::CandidateTranslation
        ) {
            self.reply(request.sequence, Cached::default());
        }
    }

    fn reply(&self, sequence: u64, reply: Cached) {
        // 接收端没了说明 Predictor 已经被 drop，线程随后也会退出
        let _ = self.responses.send(Prediction {
            sequence,
            words: reply.words,
            sentence: reply.sentence,
        });
    }
}
