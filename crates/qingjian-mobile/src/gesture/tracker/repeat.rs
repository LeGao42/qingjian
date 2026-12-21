//! 退格长按阶梯连删状态：400ms 起判 → 50ms 逐字 → 800ms 后 25ms 快速逐字 → 1800ms 后 80ms 逐词。

/// 退格长按启动连删前的首次等待时间（毫秒）。
pub(in crate::gesture::tracker) const REPEAT_INITIAL_MS: u64 = 400;

/// 阶段一（400ms–800ms）退格连删的逐字间隔（毫秒）。
pub(in crate::gesture::tracker) const REPEAT_SLOW_MS: u64 = 50;

/// 按住满该时长后切入阶段二快速逐字（毫秒）。
pub(in crate::gesture::tracker) const REPEAT_FAST_AFTER_MS: u64 = 800;

/// 阶段二（800ms–1800ms）退格连删的快速逐字间隔（毫秒）。
pub(in crate::gesture::tracker) const REPEAT_FAST_MS: u64 = 25;

/// 按住满该时长后升档阶段三逐词删（毫秒）。
pub(in crate::gesture::tracker) const REPEAT_WORD_AFTER_MS: u64 = 1800;

/// 阶段三（>= 1800ms）退格连删的逐词间隔（毫秒）。
pub(in crate::gesture::tracker) const REPEAT_WORD_MS: u64 = 80;

/// 长按连删至少触发这么多次后，松手才在候选条提供「撤销」（按下 + 3 次连发 = 至少删 4 步）。
const REPEAT_UNDO_MIN_FIRES: u32 = 3;

/// 正在进行的退格长按连删追踪态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gesture::tracker) struct BackspaceRepeat {
    /// 按住删除键的手指 id。
    pub(in crate::gesture::tracker) pointer_id: u64,

    /// 手指按下的时间戳（毫秒）。
    pub(in crate::gesture::tracker) started_ms: u64,

    /// 下一次连删触发的时间戳（毫秒）。
    pub(in crate::gesture::tracker) next_fire_ms: u64,

    /// 已经由定时器触发的连删次数。
    pub(in crate::gesture::tracker) fired_count: u32,
}

impl BackspaceRepeat {
    pub(in crate::gesture::tracker) fn start(pointer_id: u64, now_ms: u64) -> Self {
        Self {
            pointer_id,
            started_ms: now_ms,
            next_fire_ms: now_ms.saturating_add(REPEAT_INITIAL_MS),
            fired_count: 0,
        }
    }

    /// 推进一拍并排好下一次触发时间；返回 `true` 表示已升档为逐词删，`false` 表示逐字删。
    pub(in crate::gesture::tracker) fn advance(&mut self, now_ms: u64) -> bool {
        let elapsed = now_ms.saturating_sub(self.started_ms);
        self.fired_count = self.fired_count.saturating_add(1);
        if elapsed >= REPEAT_WORD_AFTER_MS {
            self.next_fire_ms = now_ms.saturating_add(REPEAT_WORD_MS);
            true
        } else if elapsed >= REPEAT_FAST_AFTER_MS {
            self.next_fire_ms = now_ms.saturating_add(REPEAT_FAST_MS);
            false
        } else {
            self.next_fire_ms = now_ms.saturating_add(REPEAT_SLOW_MS);
            false
        }
    }

    /// 是否已删掉足够长的一段、松手值得挂「撤销」。
    pub(in crate::gesture::tracker) fn should_offer_undo(&self) -> bool {
        self.fired_count >= REPEAT_UNDO_MIN_FIRES
    }
}
