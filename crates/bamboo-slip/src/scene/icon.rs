//! 矢量小图标：使用方实现这个 trait 自己画，引擎只负责把它放进盒子（边长 `size`，垂直居中、靠左）。

use std::fmt::Debug;
use std::time::{Duration, Instant};

use crate::canvas::Canvas;
use crate::color::Color;

pub trait Icon: Debug + Send + Sync {
    /// 在左上角 `(x, y)`、边长 `size`（像素）的方块里画（静止态或减少动态效果时的退路）。
    fn draw(&self, canvas: &mut Canvas, x: f32, y: f32, size: f32, color: Color);

    /// 随时间变化的图标画法；缺省直接调用 [`Self::draw`]。
    fn draw_at(&self, canvas: &mut Canvas, x: f32, y: f32, size: f32, color: Color, _now: Instant) {
        self.draw(canvas, x, y, size, color);
    }

    /// 图标是否会随时间重绘（为 `true` 时舞台将其视为局部重绘节点）。
    fn is_dynamic(&self) -> bool {
        false
    }

    /// 图标在 `now` 时刻是否还要继续重绘：返回下帧间隔，已静止返回 `None`。
    fn next_frame(&self, _now: Instant) -> Option<Duration> {
        None
    }
}
