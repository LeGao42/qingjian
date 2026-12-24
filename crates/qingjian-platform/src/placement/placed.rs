//! 候选窗摆位结果：内容区左上角坐标（向下为正）以及是否落在光标上方。

use super::VerticalSide;

/// 一次摆位计算的结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// 内容区左边缘坐标。
    pub x: f64,

    /// 内容区顶边缘坐标（向下为正）。
    pub y: f64,

    /// 内容区整体是否位于光标行上方（用于竖排上方倒排与方向键翻转）。
    pub above: bool,

    /// 本次是否明确落在了光标上方或下方；极窄屏退回兜底夹紧时为 `None`。
    pub side: Option<VerticalSide>,
}

#[cfg(windows)]
impl Placed {
    /// 内容区左上角的物理像素坐标。
    pub fn origin_px(&self) -> (i32, i32) {
        (self.x.round() as i32, self.y.round() as i32)
    }
}
