//! 交给渲染器的候选窗弹性滞回宽度约束参数（点）。

/// 交给渲染器的本帧宽度约束参数（均为点）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WidthConstraint {
    /// 保底最小宽度；`None` 表示不约束（符号面板 / 矩阵）。
    pub min_width: Option<f32>,

    /// 超出保底后的步进分档。
    pub step: Option<f32>,

    /// 当前保持的宽度（传给渲染器做滞回判断）。
    pub hold: Option<f32>,

    /// 触发回缩前的滞回宽容差。
    pub shrink_slack: f32,
}
