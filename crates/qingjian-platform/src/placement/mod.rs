//! 浮窗摆在屏幕哪里：候选窗与符号面板贴着光标行（[`place`]，连同上下边锁定与弹性滞回锁宽）、
//! 键位提示贴着候选窗、右键菜单贴着鼠标。
//!
//! 坐标一律 y 向下；左下为原点的平台把 y 取负再传。单位由壳定（macOS 是点，Windows 是物理像素），同一次调用里一致即可。

mod key_hint;
mod overhang;
mod placed;
mod pointer;
mod rect;
mod side;
#[cfg(test)]
mod tests;
mod vertical_lock;
mod width_constraint;
mod width_lock;

pub use key_hint::{KEY_HINT_GAP, KeyHintSide, beside_candidates};
pub use overhang::Overhang;
pub use placed::Placed;
pub use pointer::at_pointer;
pub use rect::Rect;
pub use side::VerticalSide;
pub use vertical_lock::VerticalLock;
pub use width_constraint::WidthConstraint;
pub use width_lock::{
    HORIZONTAL_MIN_WIDTH, SHRINK_SLACK, VERTICAL_MIN_WIDTH, WIDTH_STEP, WidthLock,
};

/// 光标纵向一次跳超过这个距离（逻辑点）时解除上下边锁定，按新位置重新选边。
pub const VERTICAL_JUMP_RESET: f64 = 80.0;

/// 在给定屏幕工作区 `work` 内放置内容区 `content = (width, height)`：
///
/// - 水平优先对齐光标左边缘，并尽量连同左右可见伸出（阴影 / 外探立绘）一起夹在工作区内；
///   工作区比整体更窄时退回只保内容区不出屏。
/// - 垂直优先按 `preferred`（默认下方优先）尝试让「内容区 + 四边可见伸出」完整落入工作区；
///   上下都因伸出放不下时退回只保内容区不盖光标且不出屏；仍放不下则就近夹入工作区，宁可盖光标也不出屏。
pub fn place(
    content: (f64, f64),
    anchor: Rect,
    work: Rect,
    gap: f64,
    overhang: Overhang,
    preferred: Option<VerticalSide>,
) -> Placed {
    let width = content.0.max(0.0);
    let height = content.1.max(0.0);
    let gap = gap.max(0.0);
    let left_ov = overhang.left.max(0.0);
    let top_ov = overhang.top.max(0.0);
    let right_ov = overhang.right.max(0.0);
    let bottom_ov = overhang.bottom.max(0.0);

    let x = if left_ov + width + right_ov <= work.width() {
        let min_x = work.left + left_ov;
        let max_x = (work.right - width - right_ov).max(min_x);
        anchor.left.clamp(min_x, max_x)
    } else {
        let min_x = work.left;
        let max_x = (work.right - width).max(min_x);
        anchor.left.clamp(min_x, max_x)
    };

    let below_y = anchor.bottom + gap + top_ov;
    let above_y = anchor.top - gap - bottom_ov - height;

    let below_full = below_y - top_ov >= work.top && below_y + height + bottom_ov <= work.bottom;
    let above_full = above_y - top_ov >= work.top && above_y + height + bottom_ov <= work.bottom;
    let below_content = below_y >= work.top && below_y + height <= work.bottom;
    let above_content = above_y >= work.top && above_y + height <= work.bottom;

    let order = match preferred {
        Some(VerticalSide::Above) => [VerticalSide::Above, VerticalSide::Below],
        Some(VerticalSide::Below) | None => [VerticalSide::Below, VerticalSide::Above],
    };

    let chosen = order
        .into_iter()
        .find(|&side| match side {
            VerticalSide::Below => below_full,
            VerticalSide::Above => above_full,
        })
        .or_else(|| {
            order.into_iter().find(|&side| match side {
                VerticalSide::Below => below_content,
                VerticalSide::Above => above_content,
            })
        });

    let (y, side) = match chosen {
        Some(VerticalSide::Below) => (below_y, Some(VerticalSide::Below)),
        Some(VerticalSide::Above) => (above_y, Some(VerticalSide::Above)),
        None => {
            // 上下都放不下：按目标位置就近夹在工作区上下边界之间（屏幕顶栏附近贴顶、极矮屏或底栏贴底）
            let max_y = (work.bottom - height).max(work.top);
            (below_y.clamp(work.top, max_y), None)
        }
    };
    let above = y + height <= anchor.top;
    Placed { x, y, above, side }
}
