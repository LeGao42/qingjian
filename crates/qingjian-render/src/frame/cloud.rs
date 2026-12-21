//! 云联想微动效的帧状态：供主题在停键等待与云端请求中呈现小巧精致的视觉反馈。

use std::time::{Duration, Instant};

/// 候选窗口顶行呈现的云联想实时阶段。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CloudStatus {
    /// 空闲（未开启、快速盲打中未停顿、或已有结果）。
    #[default]
    Idle,

    /// 停键等待或冷却蓄力中：小云朵随进度缓缓蓄满。
    Waiting {
        started: Instant,

        duration: Duration,

        /// 手动触发（`⌃⌥J`）：跳过快打静默缓冲，立即显现。
        manual: bool,
    },

    /// 云端请求在途：小云朵柔和流光呼吸并伴随三颗微光点涟漪。
    Fetching {
        started: Instant,

        /// 是否从已显现的蓄力云直接衔接：为 `true` 时云朵本体保持连续不透明，不再二次淡入。
        from_waiting: bool,
    },
}

impl CloudStatus {
    /// 是否处于空闲态。
    pub fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }
}
