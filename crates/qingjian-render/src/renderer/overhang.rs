//! 位图在内容区四边伸出去的可见投影与装饰尺寸（像素）。

/// 内容区四边外侧能看清的像素数（投影外圈淡到看不出的那截不算）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VisibleOverhang {
    /// 内容区左侧伸出的像素数。
    pub left: u32,

    /// 内容区上沿伸出的像素数。
    pub top: u32,

    /// 内容区右侧伸出的像素数。
    pub right: u32,

    /// 内容区下沿伸出的像素数。
    pub bottom: u32,
}
