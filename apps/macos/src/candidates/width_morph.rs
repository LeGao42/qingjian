//! 候选窗口宽度液态变形过渡：在系统材质主题下，窗口需要扩宽时以 120 ms ease-out 平滑伸展材质层与裁剪框，
//! 避免透明面板每帧重新分配离屏缓冲、也不拉伸文字位图；尊重系统的「减少动态效果」。

use std::cell::RefCell;
use std::rc::{Rc, Weak as RcWeak};
use std::time::{Duration, Instant};

use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSPanel, NSView, NSWorkspace};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSTimer};

use super::backdrop::{Backdrop, BackdropLayout, SHADOW_PAD_X, set_clip_mask};
use super::bounds::ViewBounds;
use super::view::CandidateView;

/// 扩宽变形时长：起步迅捷，新字出现不显局促。
const EXPAND_DURATION: Duration = Duration::from_millis(115);

/// 收缩变形时长：删除长句回缩时略更柔和流畅，呈现液态收拢质感。
const SHRINK_DURATION: Duration = Duration::from_millis(175);

/// 定时器间隔（8 ms ≈ 120 Hz，仅在 120 ms 变形期间运行，结束后立即销毁）。
const MORPH_INTERVAL: Duration = Duration::from_millis(8);

/// 宽度或坐标差小于 1 pt 时直接落位，不起动画。
const MIN_DELTA: f64 = 1.0;

/// 光标横坐标一次跳超过这个距离（换了输入框或窗口）时直接落位，不拖着候选框横穿屏幕。
const MAX_ANCHOR_JUMP: f64 = 80.0;

/// 屏幕坐标系下候选内容区的水平范围。
#[derive(Debug, Clone, Copy, PartialEq)]
struct HorizontalSpan {
    content_x: f64,

    width: f64,
}

impl HorizontalSpan {
    fn right(self) -> f64 {
        self.content_x + self.width
    }

    fn lerp(self, to: Self, progress: f64) -> Self {
        let t = ease_out_cubic(progress);
        Self {
            content_x: self.content_x + (to.content_x - self.content_x) * t,
            width: self.width + (to.width - self.width) * t,
        }
    }
}

/// 这一帧该如何处理宽度变化。
#[derive(Debug, Clone, Copy, PartialEq)]
enum MorphPlan {
    /// 直接落位，不做变形动画。
    Immediate,

    /// 正在飞向同一目标宽度，保留原有进度继续滑完。
    Continue {
        started: Instant,
        from: HorizontalSpan,
        to: HorizontalSpan,
    },

    /// 从当前视觉位置起一段新的变形过渡。
    Start {
        started: Instant,
        from: HorizontalSpan,
        to: HorizontalSpan,
    },
}

/// 本次 `show` 交给变形控制器的目标布局信息。
pub struct MorphTarget {
    /// 本帧候选视图与内容区（点）。
    pub bounds: ViewBounds,

    /// 材质布局算出的目标面板大小与候选视图偏移。
    pub backdrop: BackdropLayout,

    /// 目标内容区在屏幕上的左下角坐标。
    pub content_origin: NSPoint,

    /// 目标面板在屏幕上的矩形。
    pub panel_frame: NSRect,

    /// 当前光标横坐标，用来识别换框大跳。
    pub anchor_x: f64,

    /// 材质圆角（点）；无系统材质时为 `None`。
    pub material_radius: Option<f64>,

    /// 允许执行平滑变形（非首次弹出、非面板、非矩阵、有系统材质）。
    pub allow_morph: bool,
}

/// 正在播的一段宽度变形状态。
struct ActiveMorph {
    started: Instant,

    duration: Duration,

    from: HorizontalSpan,

    to: HorizontalSpan,

    /// 变形期间面板左边缘在屏幕上的坐标。
    union_panel_x: f64,

    /// 变形结束后面板要回落到的精确矩形（当并集宽于目标时才需要收边）。
    target_panel_frame: NSRect,

    needs_panel_trim: bool,

    /// 面板容器里内容区底边的局部 Y 坐标。
    content_y_local: f64,

    /// 目标内容区高度（点）。
    content_height: f64,

    /// 候选视图的目标尺寸与内容区偏移。
    bounds: ViewBounds,

    /// 目标候选视图在容器里的常规偏移。
    target_offset: NSPoint,

    /// 材质圆角（点）。
    corner_radius: f64,

    panel: Option<Weak<NSPanel>>,

    material_view: Option<Weak<NSView>>,

    surface_view: Weak<NSView>,

    content_clip: Weak<NSView>,

    candidate: Weak<CandidateView>,
}

impl ActiveMorph {
    fn sample(&self, now: Instant) -> (HorizontalSpan, f64) {
        let elapsed = now.saturating_duration_since(self.started);
        let progress = (elapsed.as_secs_f64() / self.duration.as_secs_f64()).clamp(0.0, 1.0);
        (self.from.lerp(self.to, progress), progress)
    }

    fn apply_span(&self, span: HorizontalSpan) {
        let local_x = span.content_x - self.union_panel_x;
        let rect = NSRect::new(
            NSPoint::new(local_x, self.content_y_local),
            NSSize::new(span.width.max(1.0), self.content_height),
        );
        if let Some(material) = self.material_view.as_ref().and_then(Weak::load) {
            material.setFrame(rect);
        }
        if let Some(surface) = self.surface_view.load() {
            surface.setFrame(rect);
        }
        if let Some(clip) = self.content_clip.load() {
            set_clip_mask(&clip, true, self.corner_radius);
            clip.setFrame(rect);
        }
        if let Some(candidate) = self.candidate.load() {
            candidate.setFrame(NSRect::new(
                NSPoint::new(-self.bounds.content.origin.x, -self.bounds.content.origin.y),
                self.bounds.size,
            ));
        }
    }

    fn finish(&self) {
        let final_material_rect = NSRect::new(
            NSPoint::new(
                self.target_offset.x + self.bounds.content.origin.x,
                self.target_offset.y + self.bounds.content.origin.y,
            ),
            self.bounds.content.size,
        );
        if let Some(material) = self.material_view.as_ref().and_then(Weak::load) {
            material.setFrame(final_material_rect);
        }
        if let Some(surface) = self.surface_view.load() {
            surface.setFrame(final_material_rect);
        }
        if let Some(clip) = self.content_clip.load() {
            set_clip_mask(&clip, false, 0.0);
            clip.setFrame(NSRect::new(self.target_offset, self.bounds.size));
        }
        if let Some(candidate) = self.candidate.load() {
            candidate.setFrame(NSRect::new(NSPoint::ZERO, self.bounds.size));
        }
        if self.needs_panel_trim
            && let Some(panel) = self.panel.as_ref().and_then(Weak::load)
        {
            panel.setFrame_display(self.target_panel_frame, true);
        }
    }
}

#[derive(Default)]
struct MorphRuntime {
    /// 最近一次上屏的视觉水平范围。
    current: Option<HorizontalSpan>,

    /// 上一次渲染时的光标横坐标。
    last_anchor_x: Option<f64>,

    /// 正在进行的宽度变形。
    active: Option<ActiveMorph>,

    /// 驱动变形的 120 Hz 定时器；无变形时为 `None`。
    timer: Option<Retained<NSTimer>>,
}

impl MorphRuntime {
    fn stop_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }

    fn step(&mut self, now: Instant) {
        let Some(active) = self.active.as_ref() else {
            self.stop_timer();
            return;
        };
        let (span, progress) = active.sample(now);
        self.current = Some(span);
        if progress >= 1.0 {
            let active = self.active.take().expect("checked above");
            self.current = Some(active.to);
            active.finish();
            self.stop_timer();
        } else {
            active.apply_span(span);
        }
    }
}

pub struct WidthMorph {
    runtime: Rc<RefCell<MorphRuntime>>,
}

impl Default for WidthMorph {
    fn default() -> Self {
        Self {
            runtime: Rc::new(RefCell::new(MorphRuntime::default())),
        }
    }
}

impl Drop for WidthMorph {
    fn drop(&mut self) {
        self.reset();
    }
}

impl WidthMorph {
    /// 安排这一帧的面板与内部视图位置；返回应设置给 `NSPanel` 的矩形。
    pub fn prepare(
        &mut self,
        mtm: MainThreadMarker,
        backdrop: &Backdrop,
        target: MorphTarget,
    ) -> NSRect {
        let now = Instant::now();
        let target_span = HorizontalSpan {
            content_x: target.content_origin.x,
            width: target.bounds.content.size.width,
        };
        let allow = target.allow_morph
            && target.material_radius.is_some()
            && backdrop.material_view().is_some()
            && !reduce_motion();

        let mut rt = self.runtime.borrow_mut();
        let previous = rt
            .active
            .as_ref()
            .map(|active| active.sample(now).0)
            .or(rt.current);
        let in_flight = rt
            .active
            .as_ref()
            .map(|active| (active.started, active.from, active.to));
        let plan = compute_plan(
            previous,
            in_flight,
            rt.last_anchor_x,
            target.anchor_x,
            target_span,
            allow,
            now,
        );
        rt.last_anchor_x = Some(target.anchor_x);

        match plan {
            MorphPlan::Immediate => {
                rt.stop_timer();
                rt.active = None;
                rt.current = Some(target_span);
                backdrop.settle_content(target.backdrop.offset, target.bounds);
                target.panel_frame
            }
            MorphPlan::Continue { started, from, to } | MorphPlan::Start { started, from, to } => {
                let duration = morph_duration(from, to);
                let union = union_panel_rect(from, to, target.panel_frame);
                let needs_panel_trim = !rects_close(union, target.panel_frame);
                let active = ActiveMorph {
                    started,
                    duration,
                    from,
                    to,
                    union_panel_x: union.origin.x,
                    target_panel_frame: target.panel_frame,
                    needs_panel_trim,
                    content_y_local: target.content_origin.y - union.origin.y,
                    content_height: target.bounds.content.size.height,
                    bounds: target.bounds,
                    target_offset: target.backdrop.offset,
                    corner_radius: target.material_radius.unwrap_or(0.0),
                    panel: None,
                    material_view: backdrop.material_view().map(Weak::from),
                    surface_view: Weak::from(backdrop.surface_view()),
                    content_clip: Weak::from(backdrop.content_clip()),
                    candidate: Weak::from(backdrop.candidate()),
                };
                let (span, progress) = active.sample(now);
                if progress >= 1.0 {
                    rt.stop_timer();
                    rt.active = None;
                    rt.current = Some(to);
                    backdrop.settle_content(target.backdrop.offset, target.bounds);
                    return target.panel_frame;
                }
                active.apply_span(span);
                rt.current = Some(span);
                rt.active = Some(active);
                if rt.timer.is_none() {
                    let ticker = MorphTicker::new(mtm, Rc::downgrade(&self.runtime));
                    // SAFETY: 选择子 `tick:` 由 MorphTicker 实现，签名符合 NSTimer 回调要求。
                    let timer = unsafe {
                        NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                            MORPH_INTERVAL.as_secs_f64(),
                            &ticker,
                            sel!(tick:),
                            None,
                            true,
                        )
                    };
                    rt.timer = Some(timer);
                }
                union
            }
        }
    }

    /// 把当前存活的 `NSPanel` 挂给进行中的变形任务，以便结束时按需收边。
    pub fn bind_panel(&self, panel: &NSPanel) {
        let mut rt = self.runtime.borrow_mut();
        if let Some(active) = &mut rt.active {
            active.panel = Some(Weak::from(panel));
        }
    }

    /// 停止变形并清空视觉记忆（窗口收起、换主题或切排布时调）。
    pub fn reset(&mut self) {
        let mut rt = self.runtime.borrow_mut();
        rt.stop_timer();
        rt.active = None;
        rt.current = None;
        rt.last_anchor_x = None;
    }
}

/// 变形定时器的 ObjC 目标：只弱引用 `MorphRuntime`，不碰 `Host` 的 `RefCell`。
struct TickerIvars {
    runtime: RcWeak<RefCell<MorphRuntime>>,
}

define_class!(
    // SAFETY: NSObject 没有子类化要求；没有实现 Drop。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TickerIvars]
    struct MorphTicker;

    impl MorphTicker {
        #[unsafe(method(tick:))]
        fn tick(&self, _timer: Option<&AnyObject>) {
            if let Some(runtime) = self.ivars().runtime.upgrade()
                && let Ok(mut rt) = runtime.try_borrow_mut()
            {
                rt.step(Instant::now());
            }
        }
    }

    unsafe impl NSObjectProtocol for MorphTicker {}
);

impl MorphTicker {
    fn new(mtm: MainThreadMarker, runtime: RcWeak<RefCell<MorphRuntime>>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(TickerIvars { runtime });
        // SAFETY: NSObject 指定初始化方法。
        unsafe { msg_send![super(this), init] }
    }
}

/// 扩宽利落、收缩柔和，匹配液态玻璃的物理质感。
fn morph_duration(from: HorizontalSpan, to: HorizontalSpan) -> Duration {
    if to.width < from.width {
        SHRINK_DURATION
    } else {
        EXPAND_DURATION
    }
}

/// 三次缓出曲线：起步响应迅捷、收尾柔和且无回弹过冲，与液态玻璃高亮胶囊节奏一致。
fn ease_out_cubic(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    1.0 - (1.0 - clamped).powi(3)
}

/// 决定本帧是直接落位、续跑已有变形还是起一段新变形。
fn compute_plan(
    previous: Option<HorizontalSpan>,
    in_flight: Option<(Instant, HorizontalSpan, HorizontalSpan)>,
    last_anchor_x: Option<f64>,
    anchor_x: f64,
    target: HorizontalSpan,
    allow_morph: bool,
    now: Instant,
) -> MorphPlan {
    if !allow_morph {
        return MorphPlan::Immediate;
    }
    if last_anchor_x.is_some_and(|prev| (anchor_x - prev).abs() > MAX_ANCHOR_JUMP) {
        return MorphPlan::Immediate;
    }
    if let Some((started, from, old_to)) = in_flight
        && (old_to.width - target.width).abs() < MIN_DELTA
        && (old_to.content_x - target.content_x).abs() < MIN_DELTA
    {
        return MorphPlan::Continue {
            started,
            from,
            to: target,
        };
    }
    let Some(from) = previous else {
        return MorphPlan::Immediate;
    };
    if (target.width - from.width).abs() < MIN_DELTA {
        return MorphPlan::Immediate;
    }
    MorphPlan::Start {
        started: now,
        from,
        to: target,
    }
}

/// 算出能完整包住起止两帧内容区与阴影留边的水平并集面板矩形，变形期间免去重复改面板尺寸。
fn union_panel_rect(from: HorizontalSpan, to: HorizontalSpan, target_panel: NSRect) -> NSRect {
    let min_x = from.content_x.min(to.content_x) - SHADOW_PAD_X;
    let max_x = from.right().max(to.right()) + SHADOW_PAD_X;
    let left = min_x.min(target_panel.origin.x);
    let right = max_x.max(target_panel.origin.x + target_panel.size.width);
    NSRect::new(
        NSPoint::new(left, target_panel.origin.y),
        NSSize::new(
            (right - left).max(target_panel.size.width),
            target_panel.size.height,
        ),
    )
}

fn rects_close(a: NSRect, b: NSRect) -> bool {
    (a.origin.x - b.origin.x).abs() < 0.5
        && (a.origin.y - b.origin.y).abs() < 0.5
        && (a.size.width - b.size.width).abs() < 0.5
        && (a.size.height - b.size.height).abs() < 0.5
}

/// 系统辅助功能里开了「减少动态效果」。
fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use objc2_foundation::{NSPoint, NSRect, NSSize};

    use super::{
        HorizontalSpan, MAX_ANCHOR_JUMP, MorphPlan, SHADOW_PAD_X, compute_plan, ease_out_cubic,
        union_panel_rect,
    };

    #[test]
    fn ease_out_cubic_is_monotonic_without_overshoot() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        let mid = ease_out_cubic(0.5);
        assert!(mid > 0.8 && mid < 1.0);
        assert!(ease_out_cubic(0.25) < mid);
    }

    #[test]
    fn continues_existing_morph_when_target_width_stays_same() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(40);
        let from = HorizontalSpan {
            content_x: 200.0,
            width: 320.0,
        };
        let to = HorizontalSpan {
            content_x: 200.0,
            width: 384.0,
        };
        let cur = from.lerp(to, 40.0 / 120.0);
        let plan = compute_plan(
            Some(cur),
            Some((t0, from, to)),
            Some(200.0),
            200.0,
            to,
            true,
            t1,
        );
        assert_eq!(
            plan,
            MorphPlan::Continue {
                started: t0,
                from,
                to,
            }
        );
    }

    #[test]
    fn retargets_from_current_visual_width_when_growing_again() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(40);
        let from = HorizontalSpan {
            content_x: 200.0,
            width: 320.0,
        };
        let mid_to = HorizontalSpan {
            content_x: 200.0,
            width: 384.0,
        };
        let wider = HorizontalSpan {
            content_x: 200.0,
            width: 416.0,
        };
        let cur = from.lerp(mid_to, 40.0 / 120.0);
        let plan = compute_plan(
            Some(cur),
            Some((t0, from, mid_to)),
            Some(200.0),
            200.0,
            wider,
            true,
            t1,
        );
        assert_eq!(
            plan,
            MorphPlan::Start {
                started: t1,
                from: cur,
                to: wider,
            }
        );
    }

    #[test]
    fn snaps_immediately_on_large_anchor_jump() {
        let now = Instant::now();
        let prev = HorizontalSpan {
            content_x: 100.0,
            width: 320.0,
        };
        let next = HorizontalSpan {
            content_x: 500.0,
            width: 384.0,
        };
        let plan = compute_plan(
            Some(prev),
            None,
            Some(100.0),
            100.0 + MAX_ANCHOR_JUMP + 10.0,
            next,
            true,
            now,
        );
        assert_eq!(plan, MorphPlan::Immediate);
    }

    #[test]
    fn union_panel_matches_target_for_left_anchored_and_right_clamped_growth() {
        // 常规左对齐扩宽：并集与目标面板完全一致，结束无需二次收边
        let from = HorizontalSpan {
            content_x: 400.0,
            width: 320.0,
        };
        let to = HorizontalSpan {
            content_x: 400.0,
            width: 384.0,
        };
        let target_panel = NSRect::new(
            NSPoint::new(400.0 - SHADOW_PAD_X, 100.0),
            NSSize::new(384.0 + SHADOW_PAD_X * 2.0, 120.0),
        );
        assert_eq!(union_panel_rect(from, to, target_panel), target_panel);

        // 贴屏幕右缘扩宽：右缘钉死，左缘往左滑，并集同样与目标面板一致
        let from_r = HorizontalSpan {
            content_x: 1120.0,
            width: 320.0,
        };
        let to_r = HorizontalSpan {
            content_x: 1056.0,
            width: 384.0,
        };
        let target_r = NSRect::new(
            NSPoint::new(1056.0 - SHADOW_PAD_X, 100.0),
            NSSize::new(384.0 + SHADOW_PAD_X * 2.0, 120.0),
        );
        assert_eq!(union_panel_rect(from_r, to_r, target_r), target_r);
    }
}
