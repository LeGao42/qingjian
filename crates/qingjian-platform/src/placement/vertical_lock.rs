//! 单次组句会话内的上下边锁定：靠近屏底打字、翻页或云联想补词使窗口高度波动时，
//! 避免候选窗在光标上方与下方来回翻跳。

use super::{Placed, VerticalSide};

/// 会话内的上下侧记忆：一旦翻到光标上方，只要上方仍放得下且光标未大幅跳走，就维持在上方。
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct VerticalLock {
    /// 当前锁定的上下侧；未定或已重置时为 `None`。
    side: Option<VerticalSide>,

    /// 上一帧光标顶边，用于识别换输入框或大幅滚动。
    last_anchor_top: Option<f64>,
}

impl VerticalLock {
    /// 清空本段会话记下的上下侧（窗口收起、切排布、换主题或切面板时调）。
    pub fn reset(&mut self) {
        self.side = None;
        self.last_anchor_top = None;
    }

    /// 返回本帧优先尝试的上下侧；若光标纵向跳跃超过 `jump_threshold`，先解除锁定重新按默认（下方优先）算。
    pub fn preferred(&mut self, anchor_top: f64, jump_threshold: f64) -> Option<VerticalSide> {
        if let Some(prev) = self.last_anchor_top
            && (anchor_top - prev).abs() > jump_threshold
        {
            self.side = None;
        }
        self.side
    }

    /// 记下本帧摆位结果，供下一帧保持同一侧。
    pub fn observe(&mut self, anchor_top: f64, placed: Placed) {
        self.last_anchor_top = Some(anchor_top);
        self.side = placed.side;
    }
}
