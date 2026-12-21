//! 指针按下与拖动时交给元素的状态：根坐标像素位置、是否正在拖、连击次数、是否按住 Shift。

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerDrag {
    pub x: f32,

    pub y: f32,

    /// `false` 是刚刚按下，`true` 是按住拖动过程中。
    pub dragging: bool,

    /// 连续点击次数：1 单击、2 双击、3 三击。
    pub clicks: u8,

    /// 按下或拖动时是否按住 Shift。
    pub shift: bool,
}
