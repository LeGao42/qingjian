//! 鼠标点候选窗口：位图渲染器直接给点击区域，AppKit 系统绘制按排版尺寸反算候选格；
//! 符号面板自己认格子与标签（见 `panel.rs`），翻译框里按下就开始拖选、Shift 点击扩选区。

use objc2::DefinedClass;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventPhase};
use objc2_foundation::NSPoint;
use qingjian_platform::LayoutMode;
use qingjian_render::HitTarget;

use super::{CandidateView, HIGHLIGHT_INSET, INDEX_GAP};
use crate::candidates::PanelMouse;

/// 触控板双指在候选窗上滑过这段距离（点）翻一页：既轻快又不至于一滑飞过好几页。
const CANDIDATE_SCROLL_THRESHOLD: f64 = 28.0;

/// 点中候选或译词时调的回调。
pub type ClickHandler = Box<dyn Fn(HitTarget)>;

/// 符号面板里点中格子或标签时调的回调。
pub type PanelMouseHandler = Box<dyn Fn(PanelMouse)>;

impl CandidateView {
    pub fn set_click_handler(&self, handler: ClickHandler) {
        *self.ivars().on_click.borrow_mut() = Some(handler);
    }

    pub fn set_panel_mouse_handler(&self, handler: PanelMouseHandler) {
        *self.ivars().on_panel_mouse.borrow_mut() = Some(handler);
    }

    pub(super) fn clicked(&self, event: &NSEvent) {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        if self.ivars().frame.borrow().is_panel() {
            let hit = match self.panel_hit(point, event.clickCount() >= 2) {
                Some(PanelMouse::Caret { position, .. }) => {
                    self.ivars().drag.set(Some(position));
                    let extend = event.modifierFlags().contains(NSEventModifierFlags::Shift);
                    Some(PanelMouse::Caret { position, extend })
                }
                hit => hit,
            };
            if let (Some(hit), Some(handler)) = (hit, &*self.ivars().on_panel_mouse.borrow()) {
                tracing::debug!(?hit, "点击符号面板");
                handler(hit);
            }
            return;
        }
        // 先放掉位图的借用：回调里上屏会重画这个视图
        let target = self
            .ivars()
            .bitmap
            .borrow()
            .as_ref()
            .and_then(|bitmap| bitmap.hit(point))
            .or_else(|| self.system_candidate_at(point).map(HitTarget::Candidate));
        let Some(target) = target else {
            return;
        };
        tracing::debug!(?target, "点击候选窗口");
        if let Some(handler) = &*self.ivars().on_click.borrow() {
            handler(target);
        }
    }

    /// AppKit 系统绘制没有位图渲染器提供的点击区域，按同一套排版尺寸反算候选格。
    pub(super) fn system_candidate_at(&self, point: NSPoint) -> Option<usize> {
        let frame = self.ivars().frame.borrow();
        let theme = self.theme();
        let body_y = theme.padding + self.top_line_size(&frame).1;
        if point.y < body_y {
            return None;
        }
        let offset = match self.ivars().layout.get() {
            LayoutMode::Vertical => {
                let row_height = self.columns(&frame.rows).row_height;
                let visual =
                    (row_height > 0.0).then(|| ((point.y - body_y) / row_height) as usize)?;
                vertical_row_index(visual, frame.rows.len(), frame.reversed)?
            }
            LayoutMode::Horizontal if frame.columns > 0 => {
                let cells = self.matrix_cells(&frame);
                if cells.row_height <= 0.0 {
                    return None;
                }
                let row = ((point.y - body_y) / cells.row_height) as usize;
                let origin = theme.padding + HIGHLIGHT_INSET;
                let x = point.x - origin;
                if x < 0.0 {
                    return None;
                }
                let mut left = 0.0;
                let mut column = None;
                for (index, width) in cells.column_widths.iter().enumerate() {
                    if x >= left && x <= left + width + HIGHLIGHT_INSET * 2.0 {
                        column = Some(index);
                        break;
                    }
                    left += width + theme.column_gap;
                }
                row * frame.columns + column?
            }
            LayoutMode::Horizontal => {
                let (items, row_height) = self.items(&frame.rows);
                if row_height <= 0.0 || point.y > body_y + row_height {
                    return None;
                }
                let mut left = theme.padding;
                let mut found = None;
                for (index, item) in items.iter().enumerate() {
                    let width =
                        item.index_width + INDEX_GAP + item.text_width + HIGHLIGHT_INSET * 2.0;
                    if point.x >= left && point.x <= left + width {
                        found = Some(index);
                        break;
                    }
                    left += width + theme.column_gap;
                }
                found?
            }
        };
        frame
            .rows
            .get(offset)
            .filter(|row| !row.text.is_empty())
            .map(|_| offset)
    }

    /// 滚轮 / 触控板：符号面板里逐行滚动；普通候选窗里翻页（触控板忽略惯性阶段，免得一滑飞过多页）。
    pub(super) fn scrolled(&self, event: &NSEvent) {
        let (is_panel, is_horizontal_row) = {
            let frame = self.ivars().frame.borrow();
            (
                frame.is_panel(),
                !frame.is_panel()
                    && self.ivars().layout.get() == LayoutMode::Horizontal
                    && frame.columns == 0,
            )
        };
        if !is_panel {
            self.scrolled_candidates(event, is_horizontal_row);
            return;
        }
        let delta = event.scrollingDeltaY();
        let rows = if event.hasPreciseScrollingDeltas() {
            let total = self.ivars().scroll_rest.get() + delta;
            let rows = (total / self.panel_row_height()).trunc();
            self.ivars()
                .scroll_rest
                .set(total - rows * self.panel_row_height());
            rows
        } else {
            delta.signum() * delta.abs().ceil()
        };
        // 往上滑（delta 为正）是看上面的内容，视口往上
        let rows = -rows as isize;
        if rows == 0 {
            return;
        }
        if let Some(handler) = &*self.ivars().on_panel_mouse.borrow() {
            handler(PanelMouse::Scroll(rows));
        }
    }

    fn scrolled_candidates(&self, event: &NSEvent, horizontal_row: bool) {
        if !event.momentumPhase().is_empty() {
            return;
        }
        let phase = event.phase();
        if phase.contains(NSEventPhase::Began)
            || phase.contains(NSEventPhase::Ended)
            || phase.contains(NSEventPhase::Cancelled)
        {
            self.ivars().scroll_rest.set(0.0);
        }
        let delta = dominant_scroll_delta(
            event.scrollingDeltaX(),
            event.scrollingDeltaY(),
            horizontal_row,
        );
        let mut rest = self.ivars().scroll_rest.get();
        let step = candidate_scroll_step(&mut rest, delta, event.hasPreciseScrollingDeltas());
        self.ivars().scroll_rest.set(rest);
        if step == 0 {
            return;
        }
        if let Some(handler) = &*self.ivars().on_click.borrow() {
            let dir = step.signum();
            for _ in 0..step.unsigned_abs() {
                handler(HitTarget::Page(dir));
            }
        }
    }
}

/// 单行横排候选窗同时接受双指上下滑与左右滑，取位移更大的一轴；竖排与多行矩阵按竖向滚。
fn dominant_scroll_delta(dx: f64, dy: f64, horizontal_row: bool) -> f64 {
    if horizontal_row && dx.abs() > dy.abs() {
        dx
    } else {
        dy
    }
}

/// 候选窗滚动换算成翻页步数（`+1` 下一页、`-1` 上一页）：触控板按阈值累计，鼠标滚轮一格一页。
fn candidate_scroll_step(rest: &mut f64, delta: f64, precise: bool) -> isize {
    if delta == 0.0 {
        return 0;
    }
    if !precise {
        *rest = 0.0;
        return if delta < 0.0 { 1 } else { -1 };
    }
    if (*rest > 0.0 && delta < 0.0) || (*rest < 0.0 && delta > 0.0) {
        *rest = 0.0;
    }
    let total = *rest + delta;
    let pages = (total / CANDIDATE_SCROLL_THRESHOLD).trunc();
    *rest = total - pages * CANDIDATE_SCROLL_THRESHOLD;
    -(pages as isize)
}

/// 竖排第 `visual` 行（从顶往下数）对应的候选下标；倒着排时最底一行才是 0 号候选。
fn vertical_row_index(visual: usize, count: usize, reversed: bool) -> Option<usize> {
    if visual >= count {
        return None;
    }
    Some(if reversed { count - 1 - visual } else { visual })
}

#[cfg(test)]
mod tests {
    use super::{
        CANDIDATE_SCROLL_THRESHOLD, candidate_scroll_step, dominant_scroll_delta,
        vertical_row_index,
    };

    #[test]
    fn maps_visual_row_in_normal_and_reversed_order() {
        assert_eq!(vertical_row_index(0, 5, false), Some(0));
        assert_eq!(vertical_row_index(4, 5, false), Some(4));
        assert_eq!(vertical_row_index(5, 5, false), None);

        assert_eq!(vertical_row_index(0, 5, true), Some(4));
        assert_eq!(vertical_row_index(4, 5, true), Some(0));
        assert_eq!(vertical_row_index(5, 5, true), None);
        assert_eq!(vertical_row_index(0, 0, true), None);
    }

    #[test]
    fn candidate_scroll_turns_pages_for_wheel_and_trackpad() {
        let mut rest = 0.0;
        // 鼠标滚轮往下滚（delta < 0）翻下一页，往上滚翻上一页
        assert_eq!(candidate_scroll_step(&mut rest, -1.0, false), 1);
        assert_eq!(candidate_scroll_step(&mut rest, 1.0, false), -1);

        // 触控板累计超过阈值才翻页，反向时清零残余
        assert_eq!(
            candidate_scroll_step(&mut rest, -CANDIDATE_SCROLL_THRESHOLD * 0.6, true),
            0
        );
        assert_eq!(
            candidate_scroll_step(&mut rest, -CANDIDATE_SCROLL_THRESHOLD * 0.6, true),
            1
        );
        assert_eq!(
            candidate_scroll_step(&mut rest, CANDIDATE_SCROLL_THRESHOLD * 1.1, true),
            -1
        );

        // 横排单行兼容左右滑，竖排只认竖向
        assert_eq!(dominant_scroll_delta(-20.0, -5.0, true), -20.0);
        assert_eq!(dominant_scroll_delta(-20.0, -5.0, false), -5.0);
    }
}
