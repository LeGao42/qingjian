//! 云联想请求的实时阶段：供界面在停键等待、冷却蓄力与网络请求中呈现细腻的微动画。

use std::time::{Duration, Instant};

/// 当前组句 / 问字云联想所处的阶段（不含独立选区翻译与候选译词生成）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CloudActivity {
    /// 未等待、未请求，或结果已返回。
    #[default]
    Idle,

    /// 停键防抖或最短间隔冷却中：`started` 起经过 `duration` 后发出网络请求。
    Waiting {
        /// 对应本次提交的请求序号。
        sequence: u64,

        /// 本轮等待的起点。
        started: Instant,

        /// 预计等待总时长（停键防抖与冷却剩余的较大值）。
        duration: Duration,

        /// 手动触发（`⌃⌥J`）：界面跳过快打静默缓冲，立即给反馈。
        manual: bool,
    },

    /// 网络请求已在途，等待云端返回。
    Fetching {
        /// 对应本次请求序号。
        sequence: u64,

        /// 请求发出的时刻。
        started: Instant,

        /// 是否刚从已可见的蓄力云衔接过来：为 `true` 时云朵本体保持连续不透明，避免切换眨眼。
        from_waiting: bool,
    },
}

impl CloudActivity {
    /// 是否处于空闲态。
    pub fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }
}
