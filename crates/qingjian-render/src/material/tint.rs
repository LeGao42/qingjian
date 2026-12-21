//! 材质窗口底层的着色：纯色或自上而下的竖直渐变，供壳在系统材质层上随窗口变形同步绘制。

use bamboo_slip::Color;

#[derive(Debug, Clone, PartialEq)]
pub enum MaterialTint {
    Solid(Color),

    /// 自上而下的线性渐变，色标位置在 `0.0..=1.0`。
    VerticalGradient(Vec<(Color, f32)>),
}
