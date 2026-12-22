//! 候选窗相对光标行的上下侧。

/// 候选窗摆在光标行的哪一侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerticalSide {
    Below,

    Above,
}
