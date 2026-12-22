//! 候选窗内容区四边外侧的可见伸出量（投影与外探装饰）。

/// 内容区四边伸出去、看得见的距离（非负；与内容区同单位）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Overhang {
    pub left: f64,

    pub top: f64,

    pub right: f64,

    pub bottom: f64,
}

impl Overhang {
    pub const ZERO: Self = Self {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    };

    pub fn new(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        Self {
            left: left.max(0.0),
            top: top.max(0.0),
            right: right.max(0.0),
            bottom: bottom.max(0.0),
        }
    }
}
