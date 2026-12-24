//! 指针事件：移动更新悬停，按下捕获并给焦点，抬起时还在捕获的元素上就算一次点击；能拖动的元素按下与按住移动时都收到位置。

use std::time::{Duration, Instant};

use super::Interaction;
use crate::ui::{PointerDrag, Response, TouchEvent, TouchPhase, WindowRegion};

/// 判定双击 / 三击的最大间隔。
const MULTI_CLICK_WINDOW: Duration = Duration::from_millis(450);

/// 判定双击 / 三击的最大位移（像素）。
const MULTI_CLICK_DISTANCE: f32 = 10.0;

/// 双击 / 三击后视为开始拖动的最小位移（像素），防止手抖把刚选好的词抹掉。
const MULTI_CLICK_DRAG_THRESHOLD: f32 = 4.0;

/// 双击判定间隔。
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

impl<M: Clone> Interaction<M> {
    pub(super) fn pointer_moved(&mut self, pointer: Option<(f32, f32)>) -> Response<M> {
        self.pointer = pointer;
        let mut response = Response::new();
        response.changed = self.rehover();
        response.changed |= self.drag_scrollbar();
        self.drag(&mut response);
        self.pointer_drag(&mut response, true);
        response
    }

    pub(super) fn pointer_down(&mut self) -> Response<M> {
        let mut response = Response::new();
        // 焦点不动：拖滚动条时搜索框还接着能打字
        if self.press_scrollbar() {
            response.changed = true;
            return response;
        }
        self.record_click();
        let path: Vec<usize> = match self.hovered.first() {
            Some(&key) => self.chain(self.index.get(&key).copied()).collect(),
            None => Vec::new(),
        };
        // 最近的带点击消息、拖动、指针拖选或窗口按钮的元素捕获指针；它被禁用就谁都不捕获，不往上漏给外层
        self.pressed = path
            .iter()
            .map(|&position| &self.elements[position])
            .find(|element| {
                element.interact.has_pointer_action()
                    || element.interact.drag.is_some()
                    || element.interact.pointer.is_some()
                    || element
                        .interact
                        .window_region
                        .is_some_and(WindowRegion::is_button)
            })
            .filter(|element| !element.interact.disabled)
            .map(|element| element.key);
        let keeps_focus = path
            .iter()
            .map(|&position| &self.elements[position])
            .any(|element| element.interact.keep_focus && !element.interact.disabled);
        let next = if keeps_focus {
            None
        } else {
            self.focus_for_press(&path)
        };
        let moved = match next {
            Some(focused) => self.set_focus(focused, &mut response),
            None => false,
        };
        self.drag(&mut response);
        self.pointer_drag(&mut response, false);
        response.changed = self.pressed.is_some() || moved || self.focus_visible;
        self.focus_visible = false;
        response
    }

    pub(super) fn pointer_up(&mut self) -> Response<M> {
        let mut response = Response::new();
        self.press_origin = None;
        let Some(key) = self.pressed.take() else {
            return response;
        };
        response.changed = true;
        if !self.hovered.contains(&key) {
            return response;
        }
        let modifiers = self.modifiers;
        let Some(element) = self
            .element(key)
            .filter(|element| !element.interact.disabled)
        else {
            return response;
        };
        let click = element
            .interact
            .click_with
            .as_ref()
            .map(|handler| handler(modifiers))
            .or_else(|| element.interact.click.clone());
        let double_click = element.interact.double_click.clone();
        if let Some(message) = click {
            response.messages.push(message);
        }
        let plain = !modifiers.shift && !modifiers.command && !modifiers.alt;
        if plain && let Some(message) = double_click {
            let now = Instant::now();
            let hit = self.last_click.is_some_and(|(prev, at)| {
                prev == key && now.duration_since(at) <= DOUBLE_CLICK_WINDOW
            });
            if hit {
                self.last_click = None;
                response.messages.push(message);
            } else {
                self.last_click = Some((key, now));
            }
        } else {
            self.last_click = None;
        }
        response
    }

    pub(super) fn touch(&mut self, touch: TouchEvent) -> Response<M> {
        match touch.phase {
            TouchPhase::Down => {
                if self.active_touch.is_some() {
                    return Response::new();
                }
                self.active_touch = Some(touch.id);
                let mut response = self.pointer_moved(Some((touch.x, touch.y)));
                let down = self.pointer_down();
                response.changed |= down.changed;
                response.messages.extend(down.messages);
                response
            }
            TouchPhase::Move => {
                if self.active_touch != Some(touch.id) {
                    return Response::new();
                }
                self.pointer_moved(Some((touch.x, touch.y)))
            }
            TouchPhase::Up => {
                if self.active_touch != Some(touch.id) {
                    return Response::new();
                }
                self.active_touch = None;
                let mut response = self.pointer_moved(Some((touch.x, touch.y)));
                let up = self.pointer_up();
                response.changed |= up.changed;
                response.messages.extend(up.messages);
                // 触屏抬手后不保留悬停态
                let leave = self.pointer_moved(None);
                response.changed |= leave.changed;
                response.messages.extend(leave.messages);
                response
            }
            TouchPhase::Cancel => {
                if self.active_touch != Some(touch.id) {
                    return Response::new();
                }
                self.active_touch = None;
                let had_pressed = self.pressed.take().is_some();
                let mut response = self.pointer_moved(None);
                response.changed |= had_pressed;
                response
            }
        }
    }

    pub(super) fn secondary_down(&mut self) -> Response<M> {
        let mut response = Response::new();
        let Some(pointer) = self.pointer else {
            return response;
        };
        let start = self
            .hovered
            .first()
            .and_then(|key| self.index.get(key).copied());
        let message = self
            .chain(start)
            .map(|position| &self.elements[position].interact)
            .filter(|interact| !interact.disabled)
            .find_map(|interact| interact.secondary.as_ref())
            .map(|handler| handler(pointer));
        response.messages.extend(message);
        response
    }

    /// 捕获指针的元素能拖动时，按指针的横向位置要一条消息。
    fn drag(&self, response: &mut Response<M>) {
        let (Some(key), Some((x, _))) = (self.pressed, self.pointer) else {
            return;
        };
        let Some(element) = self
            .element(key)
            .filter(|element| element.interact.draggable())
        else {
            return;
        };
        let (left, _, width, _) = element.rect();
        let fraction = if width > 0.0 {
            ((x - left) / width).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if let Some(message) = element
            .interact
            .drag
            .as_ref()
            .and_then(|drag| drag(fraction))
        {
            response.messages.push(message);
            response.changed = true;
        }
    }

    /// 记录本次按下位置与连击次数（1 → 2 → 3 → 1）。
    fn record_click(&mut self) {
        let now = Instant::now();
        let Some((x, y)) = self.pointer else {
            self.press_origin = None;
            self.press_clicks = 1;
            self.last_press = None;
            return;
        };
        let clicks = match self.last_press {
            Some((prev_time, (px, py), prev_clicks))
                if now.saturating_duration_since(prev_time) <= MULTI_CLICK_WINDOW
                    && (x - px).hypot(y - py) <= MULTI_CLICK_DISTANCE =>
            {
                if prev_clicks >= 3 {
                    1
                } else {
                    prev_clicks + 1
                }
            }
            _ => 1,
        };
        self.press_origin = Some((x, y));
        self.press_clicks = clicks;
        self.last_press = Some((now, (x, y), clicks));
    }

    /// 捕获指针的元素接管指针按下与拖选时，送出根坐标位置、连击数与修饰键。
    fn pointer_drag(&self, response: &mut Response<M>, dragging: bool) {
        let (Some(key), Some((x, y))) = (self.pressed, self.pointer) else {
            return;
        };
        let Some(element) = self
            .element(key)
            .filter(|element| element.interact.handles_pointer())
        else {
            return;
        };
        if dragging
            && self.press_clicks >= 2
            && self
                .press_origin
                .is_some_and(|(ox, oy)| (x - ox).hypot(y - oy) <= MULTI_CLICK_DRAG_THRESHOLD)
        {
            return;
        }
        let drag = PointerDrag {
            x,
            y,
            dragging,
            clicks: self.press_clicks,
            shift: self.modifiers.shift,
        };
        let rects = |target| self.rect(target);
        if let Some(message) = element
            .interact
            .pointer
            .as_ref()
            .and_then(|handler| handler(&drag, &rects))
        {
            response.messages.push(message);
            response.changed = true;
        }
    }
}
