//! 候选窗口：非激活的浮动 NSPanel，跟随光标，内容由 [`CandidateView`] 绘制。

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBackingStoreType, NSColor, NSEvent, NSPanel, NSScreen, NSView, NSWindowCollectionBehavior,
    NSWindowLevel, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use qingjian_platform::placement::{
    Overhang, Placed, Rect, VERTICAL_JUMP_RESET, VerticalLock, VerticalSide, WidthConstraint,
    WidthLock, place as place_rect,
};
use qingjian_platform::{Appearance, CandidateRenderer, LayoutMode};

use super::backdrop::Backdrop;
use super::frame::Frame;
use super::key_hint::KeyHintPanel;
use super::theme::Theme;
use super::view::{CandidateView, ClickHandler, PanelMouseHandler};
use super::width_morph::{MorphTarget, WidthMorph};

/// `kCGPopUpMenuWindowLevel`：浮在普通窗口和浮动面板之上，与系统输入法候选框同级。
pub(crate) const POPUP_MENU_LEVEL: NSWindowLevel = 101;

/// 候选窗高于高层级客户端窗口时的抬升余量：覆盖浮窗本体及同应用附带工具栏
/// （如 Snipaste 102/103、Snow Shot 1000/1002）。
const CLIENT_LEVEL_OFFSET: NSWindowLevel = 10;

/// 上限比 `kCGMaximumWindowLevel`（`i32::MAX - 16`）低 1 层，留给候选右键菜单（`level + 1`）。
const MAX_CANDIDATE_LEVEL: NSWindowLevel = (i32::MAX - 16 - 1) as NSWindowLevel;

/// 根据当前输入客户端的窗口层级计算候选窗目标层级：
/// 普通应用保持 `POPUP_MENU_LEVEL`（101），高层级浮窗（截图工具、悬浮词典等）动态抬升至其上方，
/// 离开高层级浮窗后自然回落到 101。
pub(crate) fn level_for_client(client_level: Option<NSWindowLevel>) -> NSWindowLevel {
    match client_level {
        Some(level) => level
            .saturating_add(CLIENT_LEVEL_OFFSET)
            .clamp(POPUP_MENU_LEVEL, MAX_CANDIDATE_LEVEL),
        None => POPUP_MENU_LEVEL,
    }
}

/// 候选窗口与光标行之间的间隙（点）。
const CARET_GAP: f64 = 4.0;

/// 应用给不出光标位置或行高退化为 0 时，按这个高度算一行（点）。
const FALLBACK_LINE_HEIGHT: f64 = 16.0;

/// 正常光标行高的可信范围（点）：低于下限视为残片，高于上限的多半是整块编辑区，不记作行高。
const MIN_LINE_HEIGHT: f64 = 6.0;
const MAX_LINE_HEIGHT: f64 = 200.0;

/// 光标贴在屏幕外缘或轻微越界时仍归属最近屏幕的容差（点），避免贴右缘/顶缘被误判为离屏。
const SCREEN_EDGE_TOLERANCE: f64 = 8.0;

pub struct CandidateWindow {
    /// 面板本体。不在当前 Space 时会整个换新（见 [`Self::order_front_on_active_space`]）。
    panel: Retained<NSPanel>,

    /// 候选视图。
    view: Retained<CandidateView>,

    /// 面板的内容视图：候选视图装在里面，主题要系统材质时垫在它底下；换面板时整个搬过去。
    backdrop: Backdrop,

    /// 当前外观（跟随系统时为 `None`）；换面板时要重设。
    appearance: Option<Retained<NSAppearance>>,

    /// 当前面板层级（默认 `POPUP_MENU_LEVEL`）；换面板时要沿用。
    level: NSWindowLevel,

    /// 双拼键位提示，跟着候选窗显示与收起。
    key_hint: KeyHintPanel,

    /// 这一段（候选窗从显示到收起）用过的光标行：应用中途给不出光标时沿用它，不追着鼠标走（#167）。
    last_anchor: Option<NSRect>,

    /// 上一次量到的正常行高（点），用于修补某些应用返回的 0 高度或残片光标矩形。
    last_line_height: Option<f64>,

    /// 竖排窗口在光标上方时倒着排（配置 `[general] vertical_reverse_above`）。
    reverse_above: bool,

    /// 当前这一帧是否正按倒排显示在光标上方，供方向键翻转与下一帧复用。
    reversed: bool,

    /// 上一帧是不是符号面板，用于切进/切出面板时重置上下边锁定。
    showing_panel: bool,

    /// 单次组句会话内的上下边锁定，避免靠近屏底打字或云联想补词时上下翻跳。
    vertical_lock: VerticalLock,

    /// 单次组句会话内的宽度高水位锁，避免打字和翻页时候选窗忽长忽短。
    width_lock: WidthLock,

    /// 宽度变化时的液态平滑变形控制器。
    width_morph: WidthMorph,

    /// 用来取屏幕尺寸。
    mtm: MainThreadMarker,
}

impl CandidateWindow {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let view = CandidateView::new(mtm, Theme::system_default());
        let backdrop = Backdrop::new(mtm, &view);
        let panel = build_panel(mtm, backdrop.container(), POPUP_MENU_LEVEL);
        Self {
            panel,
            view,
            backdrop,
            appearance: None,
            level: POPUP_MENU_LEVEL,
            key_hint: KeyHintPanel::new(mtm),
            last_anchor: None,
            last_line_height: None,
            reverse_above: false,
            reversed: false,
            showing_panel: false,
            vertical_lock: VerticalLock::default(),
            width_lock: WidthLock::default(),
            width_morph: WidthMorph::default(),
            mtm,
        }
    }

    /// 显示一帧。`anchor` 是光标行的屏幕矩形，窗口贴在它下方，放不下就放上方。
    pub fn show(&mut self, mut frame: Frame, anchor: NSRect) {
        self.view.close_menu();
        if frame.is_empty() {
            self.hide();
            return;
        }
        let (anchor, screen) = self.steady_anchor_and_screen(anchor);
        let first_show = !self.panel.isVisible();
        let is_matrix = frame.columns > 0;
        let is_panel = frame.is_panel();
        if self.showing_panel != is_panel {
            self.showing_panel = is_panel;
            self.vertical_lock.reset();
        }
        let constraint = self
            .width_lock
            .constraint(self.view.layout(), is_matrix, is_panel);
        self.view.set_width_constraint(constraint);
        let anchor_top = appkit_to_top_down(anchor).top;
        let preferred = self
            .vertical_lock
            .preferred(anchor_top, VERTICAL_JUMP_RESET);
        // 倒着排不改窗口大小，按画出来的尺寸定位就知道该不该倒；只有换了边才重画
        let guess = should_reverse_above(
            self.reverse_above,
            self.view.layout(),
            is_panel,
            self.reversed,
        );
        frame.reversed = guess;
        let mut bounds = self.view.set_frame(&frame);
        let (mut content, mut placed) = place_in_screen(
            bounds.content.size,
            bounds.overhang,
            anchor,
            screen,
            preferred,
        );
        let reversed = should_reverse_above(
            self.reverse_above,
            self.view.layout(),
            is_panel,
            placed.above,
        );
        self.reversed = reversed;
        if reversed != guess {
            if first_show {
                // 首次弹出若猜错了上下边，先清掉渲染器记住的猜测帧，避免高亮从顶滑到底
                self.view.stop_animation();
            }
            frame.reversed = reversed;
            bounds = self.view.set_frame(&frame);
            (content, placed) = place_in_screen(
                bounds.content.size,
                bounds.overhang,
                anchor,
                screen,
                preferred,
            );
        }
        self.vertical_lock.observe(anchor_top, placed);
        self.width_lock.observe(bounds.content.size.width);
        let keyboard = frame.keyboard;
        let material = self.view.material();
        let surfaces = self.view.material_surfaces();
        let backdrop = self.backdrop.update(material, &surfaces, bounds);
        let origin = NSPoint::new(
            content.x - bounds.content.origin.x - backdrop.offset.x,
            content.y - bounds.content.origin.y - backdrop.offset.y,
        );
        let target_panel_frame = NSRect::new(origin, backdrop.panel_size);
        let panel_frame = self.width_morph.prepare(
            self.mtm,
            &self.backdrop,
            MorphTarget {
                bounds,
                backdrop,
                content_origin: content,
                panel_frame: target_panel_frame,
                anchor_x: anchor.origin.x,
                material_radius: material.map(|backing| f64::from(backing.radius)),
                allow_morph: !first_show && !is_panel && !is_matrix,
            },
        );
        self.panel.setFrame_display(panel_frame, true);
        self.order_front_on_active_space();
        self.width_morph.bind_panel(&self.panel);
        self.apply_chrome();
        match keyboard {
            Some(keyboard) => {
                let candidate = NSRect::new(content, bounds.content.size);
                self.key_hint.show(&keyboard, candidate, anchor, screen);
            }
            None => self.key_hint.hide(),
        }
        if !self.panel.isVisible() {
            tracing::warn!(
                ?anchor,
                ?origin,
                "candidate window still hidden after orderFront"
            );
        } else {
            tracing::debug!(
                ?anchor,
                ?origin,
                on_active_space = self.panel.isOnActiveSpace(),
                "candidate window shown"
            );
        }
    }

    /// 阴影与鼠标：系统绘制用系统阴影，青简渲染器的不透明主题把阴影画在位图里、系统材质主题由材质视图自带层阴影
    /// （关掉 `NSPanel` 系统阴影，避免 macOS 27 在 `NSGlassEffectView` 外圈叠出 1px 黑边）；
    /// 两种候选画法与符号面板都收鼠标，面板本身仍是 `NonactivatingPanel`，不会抢走应用的键盘焦点。
    fn apply_chrome(&self) {
        self.panel.setHasShadow(!self.view.uses_bitmap());
        self.panel.setIgnoresMouseEvents(false);
    }

    pub fn hide(&mut self) {
        self.last_anchor = None;
        self.reversed = false;
        self.showing_panel = false;
        self.vertical_lock.reset();
        self.width_lock.reset();
        self.width_morph.reset();
        self.view.close_menu();
        self.panel.orderOut(None);
        self.key_hint.hide();
        self.view.stop_animation();
    }

    /// 排到最前，并确认真在当前 Space 上；不在就换一块新面板。
    ///
    /// collection behavior 是「所有 Space + 全屏辅助」，可 macOS 26 上 WindowServer 只把面板绑到它创建时已有的 Space：
    /// 之后新开的全屏 Space（Zed 全屏就是一个）里没有它，候选框留在桌面那个 Space。用 CGS 查过，面板的 Space 列表只有桌面，
    /// 而同样设置新建的面板会绑到全部 Space；重设 collection behavior、收起再排前都不会让它重算，只有新建有用。
    /// `isOnActiveSpace` 能反映这个状态，所以每次显示后查一下，不在就把内容视图搬到新面板上。
    fn order_front_on_active_space(&mut self) {
        self.panel.orderFrontRegardless();
        if self.panel.isOnActiveSpace() {
            return;
        }
        let frame = self.panel.frame();
        self.panel.orderOut(None);
        let panel = build_panel(self.mtm, self.backdrop.container(), self.level);
        panel.setAppearance(self.appearance.as_deref());
        panel.setHasShadow(!self.view.uses_bitmap());
        panel.setIgnoresMouseEvents(false);
        panel.setFrame_display(frame, true);
        panel.orderFrontRegardless();
        self.panel = panel;
        tracing::warn!(
            recovered = self.panel.isOnActiveSpace(),
            "候选窗口不在当前 Space，已换新面板"
        );
    }

    /// 外观：跟随系统时不指定，否则强制浅色 / 深色。
    pub fn set_appearance(&mut self, mode: Appearance) {
        // SAFETY: 只读 AppKit 导出的常量名
        let name = unsafe {
            match mode {
                Appearance::System => None,
                Appearance::Light => Some(NSAppearanceNameAqua),
                Appearance::Dark => Some(NSAppearanceNameDarkAqua),
            }
        };
        let appearance = name.and_then(NSAppearance::appearanceNamed);
        self.panel.setAppearance(appearance.as_deref());
        self.key_hint.set_appearance(appearance.clone());
        self.appearance = appearance;
    }

    pub fn is_visible(&self) -> bool {
        self.panel.isVisible()
    }

    /// 更新候选窗及双拼键位提示窗的层级。
    pub fn set_level(&mut self, level: NSWindowLevel) {
        if self.level == level {
            return;
        }
        tracing::debug!(
            from = self.level,
            to = level,
            "candidate window level changed"
        );
        self.level = level;
        self.panel.setLevel(level);
        self.key_hint.set_level(level);
    }

    /// 键位提示窗口的不透明度（0–1）。
    pub fn set_key_hint_opacity(&mut self, opacity: f32) {
        self.key_hint.set_opacity(opacity);
    }

    /// 键位提示键盘的大小（1 为原大）。
    pub fn set_key_hint_size(&mut self, zoom: f32) {
        self.key_hint.set_zoom(zoom);
    }

    /// 竖排 / 横排。下一帧生效。
    pub fn set_layout(&mut self, layout: LayoutMode) {
        if self.view.layout() != layout {
            self.vertical_lock.reset();
            self.width_lock.reset();
            self.width_morph.reset();
        }
        self.view.set_layout(layout);
    }

    /// 竖排窗口在光标上方时是否倒着排（配置 `[general] vertical_reverse_above`）。下一帧生效。
    pub fn set_reverse_above(&mut self, reverse: bool) {
        self.reverse_above = reverse;
        if !reverse {
            self.reversed = false;
        }
    }

    /// 候选窗口当前是否倒着排在光标上方（1 在最底）。
    pub fn reversed(&self) -> bool {
        self.reversed
    }

    /// 青简渲染器 / 系统绘制。下一帧生效。青简渲染器的阴影由主题画进位图，系统绘制用系统阴影；
    /// 两种画法都有点击区域并接收鼠标。
    pub fn set_renderer(&mut self, renderer: CandidateRenderer) {
        self.vertical_lock.reset();
        self.width_lock.reset();
        self.width_morph.reset();
        self.view.set_renderer(renderer);
        self.panel.setHasShadow(!self.view.uses_bitmap());
        self.panel.setIgnoresMouseEvents(false);
    }

    /// 点中候选或译词时调谁。
    pub fn set_click_handler(&self, handler: ClickHandler) {
        self.view.set_click_handler(handler);
    }

    /// 右键菜单开着（敲 Esc 先关它，不清输入）。
    pub fn menu_open(&self) -> bool {
        self.view.menu_open()
    }

    pub fn close_menu(&self) {
        self.view.close_menu();
    }

    /// 右键候选时问谁给菜单项、点中的项交给谁。
    pub fn set_menu_handlers(&self, handlers: super::view::MenuHandlers) {
        self.view.set_menu_handlers(handlers);
    }

    /// 符号面板里点中格子或标签时调谁。
    pub fn set_panel_mouse_handler(&self, handler: PanelMouseHandler) {
        self.view.set_panel_mouse_handler(handler);
    }

    /// 渲染器主题（按 `[general] theme` 从主题库取出的），只对青简渲染器生效。
    pub fn set_render_theme(&mut self, theme: qingjian_render::Theme) {
        self.vertical_lock.reset();
        self.width_lock.reset();
        self.width_morph.reset();
        self.view.set_width_constraint(WidthConstraint::default());
        self.key_hint.set_theme(theme.clone());
        self.view.set_render_theme(theme);
    }

    /// 候选窗字体（字族名，空为系统字体），只对青简渲染器生效。
    pub fn set_font(&mut self, font: &str) {
        self.vertical_lock.reset();
        self.width_lock.reset();
        self.width_morph.reset();
        self.view.set_font(font);
    }

    pub fn max_rows(&self) -> usize {
        self.view.theme().max_rows
    }

    /// 规范化光标行并定位所在屏幕可见区域：
    /// 应用给得出可信光标就修补异常行高并记下；中途给不出沿用本段记下的；首帧就给不出退回鼠标位置。
    fn steady_anchor_and_screen(&mut self, anchor: NSRect) -> (NSRect, NSRect) {
        if let Some(normalized) = normalize_anchor(anchor, &mut self.last_line_height) {
            let probe = NSPoint::new(
                normalized.origin.x,
                normalized.origin.y + normalized.size.height * 0.5,
            );
            if let Some(screen) = screen_containing(self.mtm, probe) {
                self.last_anchor = Some(normalized);
                return (normalized, screen);
            }
        }
        if let Some(last) = self.last_anchor {
            let probe = NSPoint::new(last.origin.x, last.origin.y + last.size.height * 0.5);
            let screen = screen_containing(self.mtm, probe)
                .unwrap_or_else(|| main_screen_or_anywhere(self.mtm));
            return (last, screen);
        }
        let mouse = NSEvent::mouseLocation();
        let fallback = NSRect::new(
            mouse,
            NSSize::new(0.0, self.last_line_height.unwrap_or(FALLBACK_LINE_HEIGHT)),
        );
        self.last_anchor = Some(fallback);
        let screen =
            screen_containing(self.mtm, mouse).unwrap_or_else(|| main_screen_or_anywhere(self.mtm));
        (fallback, screen)
    }
}

/// 建一块面板并把内容视图装进去：无边框、不抢焦点、透明背景带系统阴影（用青简渲染器时再关）、
/// 接收鼠标但不激活应用，候选的两种绘制路径都支持点击与右键菜单。
fn build_panel(mtm: MainThreadMarker, view: &NSView, level: NSWindowLevel) -> Retained<NSPanel> {
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        mtm.alloc::<NSPanel>(),
        NSRect::new(NSPoint::ZERO, NSSize::new(200.0, 100.0)),
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setIgnoresMouseEvents(false);
    // NSPanel 缺省在应用失活时自动隐藏；输入法进程从来不是前台应用，不能靠这个
    panel.setHidesOnDeactivate(false);
    panel.setCollectionBehavior(collection_behavior());
    // 不要 setFloatingPanel(true)：它会把层级改回 NSFloatingWindowLevel（3），全屏应用的 Space 里就看不见了；
    // 层级最后设，别被前面任何一项覆盖
    panel.setLevel(level);
    panel.setContentView(Some(view));
    panel
}

/// 面板的 Space 归属：出现在所有 Space 上、能与全屏应用同处一个 Space、Mission Control 里不动。
pub(super) fn collection_behavior() -> NSWindowCollectionBehavior {
    NSWindowCollectionBehavior::CanJoinAllSpaces
        | NSWindowCollectionBehavior::FullScreenAuxiliary
        | NSWindowCollectionBehavior::Stationary
}

/// 包含 `point`（或距其不超过 [`SCREEN_EDGE_TOLERANCE`]）的那块屏幕的可见区域；远在所有屏幕之外返回 `None`。
fn screen_containing(mtm: MainThreadMarker, point: NSPoint) -> Option<NSRect> {
    let screens: Vec<(NSRect, NSRect)> = NSScreen::screens(mtm)
        .iter()
        .map(|screen| (screen.frame(), screen.visibleFrame()))
        .collect();
    pick_screen_for_point(point, &screens)
}

/// 先按半开区间精确命中（保证多屏接缝处归属唯一），未命中时在 [`SCREEN_EDGE_TOLERANCE`] 内选最近屏
/// （容忍贴在最右缘/顶缘或越界 1–8 pt 的光标），远超屏幕范围的假坐标仍返回 `None`。
fn pick_screen_for_point(point: NSPoint, screens: &[(NSRect, NSRect)]) -> Option<NSRect> {
    if !point.x.is_finite() || !point.y.is_finite() {
        return None;
    }
    if let Some((_, visible)) = screens.iter().find(|(frame, _)| {
        point.x >= frame.origin.x
            && point.x < frame.origin.x + frame.size.width
            && point.y >= frame.origin.y
            && point.y < frame.origin.y + frame.size.height
    }) {
        return Some(*visible);
    }
    let max_dist_sq = SCREEN_EDGE_TOLERANCE * SCREEN_EDGE_TOLERANCE;
    screens
        .iter()
        .filter_map(|(frame, visible)| {
            let cx = point
                .x
                .clamp(frame.origin.x, frame.origin.x + frame.size.width);
            let cy = point
                .y
                .clamp(frame.origin.y, frame.origin.y + frame.size.height);
            let dx = point.x - cx;
            let dy = point.y - cy;
            let dist_sq = dx * dx + dy * dy;
            (dist_sq <= max_dist_sq).then_some((dist_sq, *visible))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, visible)| visible)
}

/// 校验并修补应用报来的光标矩形：拒绝非有限值、负高度以及 `(0, 0)` 处的零高假矩形；
/// 非零位置但高度不足 [`MIN_LINE_HEIGHT`] 的残片用上次正常行高（或默认行高）补回整行，避免翻到上方时压住输入行。
fn normalize_anchor(mut anchor: NSRect, last_line_height: &mut Option<f64>) -> Option<NSRect> {
    if !anchor.origin.x.is_finite()
        || !anchor.origin.y.is_finite()
        || !anchor.size.width.is_finite()
        || !anchor.size.height.is_finite()
        || anchor.size.height < 0.0
    {
        return None;
    }
    if anchor.origin == NSPoint::ZERO && anchor.size.height < MIN_LINE_HEIGHT {
        return None;
    }
    if (MIN_LINE_HEIGHT..=MAX_LINE_HEIGHT).contains(&anchor.size.height) {
        *last_line_height = Some(anchor.size.height);
    } else if anchor.size.height < MIN_LINE_HEIGHT {
        anchor.size.height = last_line_height.unwrap_or(FALLBACK_LINE_HEIGHT);
    }
    Some(anchor)
}

/// AppKit 屏幕坐标（向上为正）转为共用摆位算法的向下为正坐标（对 Y 取反，跨多屏同样成立）。
fn appkit_to_top_down(rect: NSRect) -> Rect {
    Rect::new(
        rect.origin.x,
        -(rect.origin.y + rect.size.height),
        rect.origin.x + rect.size.width,
        -rect.origin.y,
    )
}

/// 主屏的可见区域；连主屏都没有时不限制。
fn main_screen_or_anywhere(mtm: MainThreadMarker) -> NSRect {
    NSScreen::mainScreen(mtm)
        .map(|s| s.visibleFrame())
        .unwrap_or_else(|| {
            NSRect::new(
                NSPoint::new(f64::MIN / 2.0, f64::MIN / 2.0),
                NSSize::new(f64::MAX, f64::MAX),
            )
        })
}

/// 在给定屏幕可见区域内放置内容区，返回 AppKit 左下角坐标及共用摆位结果。
fn place_in_screen(
    size: NSSize,
    overhang: Overhang,
    anchor: NSRect,
    screen: NSRect,
    preferred: Option<VerticalSide>,
) -> (NSPoint, Placed) {
    let placed = place_rect(
        (size.width, size.height),
        appkit_to_top_down(anchor),
        appkit_to_top_down(screen),
        CARET_GAP,
        overhang,
        preferred,
    );
    let origin = NSPoint::new(placed.x, -(placed.y + size.height));
    (origin, placed)
}

/// 只有在开关启用、竖排、不是符号面板、且窗口放到了光标上方时，候选才倒着排（#293）。
fn should_reverse_above(
    enabled: bool,
    layout: LayoutMode,
    is_panel: bool,
    placed_above: bool,
) -> bool {
    enabled && layout == LayoutMode::Vertical && !is_panel && placed_above
}

#[cfg(test)]
mod tests {
    use objc2_app_kit::NSWindowLevel;
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use qingjian_platform::LayoutMode;
    use qingjian_platform::placement::{Overhang, VerticalSide};

    use super::{
        CARET_GAP, FALLBACK_LINE_HEIGHT, MAX_CANDIDATE_LEVEL, POPUP_MENU_LEVEL, level_for_client,
        normalize_anchor, pick_screen_for_point, place_in_screen, should_reverse_above,
    };

    #[test]
    fn level_for_client_keeps_default_for_normal_and_missing_clients() {
        assert_eq!(level_for_client(None), POPUP_MENU_LEVEL);
        assert_eq!(level_for_client(Some(0)), POPUP_MENU_LEVEL);
        assert_eq!(level_for_client(Some(3)), POPUP_MENU_LEVEL);
        assert_eq!(level_for_client(Some(25)), POPUP_MENU_LEVEL);
        assert_eq!(level_for_client(Some(91)), POPUP_MENU_LEVEL);
        assert_eq!(level_for_client(Some(-1000)), POPUP_MENU_LEVEL);
    }

    #[test]
    fn level_for_client_elevates_above_screenshot_and_palette_overlays() {
        // 悬浮面板与截图工具（Snipaste 102/103、Snow Shot 1000/1002）
        assert_eq!(level_for_client(Some(101)), 111);
        assert!(level_for_client(Some(102)) > 103);
        assert!(level_for_client(Some(1000)) > 1002);
    }

    #[test]
    fn level_for_client_clamps_extreme_values_without_overflow() {
        assert_eq!(level_for_client(Some(NSWindowLevel::MIN)), POPUP_MENU_LEVEL);
        assert_eq!(
            level_for_client(Some(i32::MAX as NSWindowLevel)),
            MAX_CANDIDATE_LEVEL
        );
        assert_eq!(
            level_for_client(Some(NSWindowLevel::MAX)),
            MAX_CANDIDATE_LEVEL
        );
    }

    #[test]
    fn places_below_when_space_allows_and_above_near_bottom() {
        let screen = NSRect::new(NSPoint::new(0.0, 40.0), NSSize::new(1440.0, 860.0));
        let size = NSSize::new(220.0, 200.0);

        let high_anchor = NSRect::new(NSPoint::new(300.0, 500.0), NSSize::new(2.0, 20.0));
        let (below_pos, below_placed) =
            place_in_screen(size, Overhang::ZERO, high_anchor, screen, None);
        assert!(!below_placed.above);
        assert_eq!(below_pos.y, 500.0 - CARET_GAP - 200.0);

        let low_anchor = NSRect::new(NSPoint::new(300.0, 100.0), NSSize::new(2.0, 20.0));
        let (above_pos, above_placed) =
            place_in_screen(size, Overhang::ZERO, low_anchor, screen, None);
        assert!(above_placed.above);
        assert_eq!(above_pos.y, 100.0 + 20.0 + CARET_GAP);
    }

    #[test]
    fn respects_overhang_in_appkit_coordinates() {
        let screen = NSRect::new(NSPoint::new(0.0, 40.0), NSSize::new(1440.0, 860.0));
        let size = NSSize::new(220.0, 100.0);
        let mascot = Overhang::new(95.0, 115.0, 20.0, 12.0);

        // 贴光标下方时让开 115 pt 顶部立绘，贴屏左缘时让开 95 pt 左侧立绘
        let anchor = NSRect::new(NSPoint::new(20.0, 600.0), NSSize::new(2.0, 20.0));
        let (pos, placed) = place_in_screen(size, mascot, anchor, screen, None);
        assert!(!placed.above);
        assert_eq!(pos.x, 95.0);
        assert_eq!(pos.y, 600.0 - CARET_GAP - 115.0 - 100.0);

        // 翻到光标上方时让开下沿 12 pt 投影
        let low = NSRect::new(NSPoint::new(300.0, 120.0), NSSize::new(2.0, 20.0));
        let (above_pos, above_placed) = place_in_screen(size, mascot, low, screen, None);
        assert!(above_placed.above);
        assert_eq!(above_pos.y, 120.0 + 20.0 + CARET_GAP + 12.0);
    }

    #[test]
    fn honors_sticky_above_side_when_shorter_candidates_arrive() {
        let screen = NSRect::new(NSPoint::new(0.0, 40.0), NSSize::new(1440.0, 860.0));
        let low = NSRect::new(NSPoint::new(300.0, 200.0), NSSize::new(2.0, 20.0));
        let short = NSSize::new(220.0, 100.0);

        let (_, default_placed) = place_in_screen(short, Overhang::ZERO, low, screen, None);
        assert!(!default_placed.above);

        let (_, locked_placed) = place_in_screen(
            short,
            Overhang::ZERO,
            low,
            screen,
            Some(VerticalSide::Above),
        );
        assert!(locked_placed.above);
    }

    #[test]
    fn tight_screen_fallback_is_not_treated_as_above_cursor() {
        let screen = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 260.0));
        let size = NSSize::new(220.0, 200.0);
        let anchor = NSRect::new(NSPoint::new(100.0, 120.0), NSSize::new(2.0, 20.0));
        let (pos, placed) = place_in_screen(size, Overhang::ZERO, anchor, screen, None);
        assert_eq!(pos.y, 0.0);
        assert!(!placed.above);
    }

    #[test]
    fn normalizes_degenerate_carets_and_remembers_line_height() {
        let mut remembered = None;
        assert_eq!(
            normalize_anchor(NSRect::ZERO, &mut remembered),
            None,
            "零矩形应拒绝"
        );
        assert_eq!(
            normalize_anchor(
                NSRect::new(NSPoint::ZERO, NSSize::new(1.0, 0.0)),
                &mut remembered
            ),
            None,
            "原点零高矩形应拒绝"
        );

        let zero_height = NSRect::new(NSPoint::new(400.0, 300.0), NSSize::new(0.0, 0.0));
        let repaired = normalize_anchor(zero_height, &mut remembered).unwrap();
        assert_eq!(repaired.size.height, FALLBACK_LINE_HEIGHT);

        let normal = NSRect::new(NSPoint::new(400.0, 300.0), NSSize::new(2.0, 22.0));
        assert_eq!(normalize_anchor(normal, &mut remembered), Some(normal));
        assert_eq!(remembered, Some(22.0));

        let fragment = NSRect::new(NSPoint::new(400.0, 300.0), NSSize::new(2.0, 1.0));
        let repaired_with_memory = normalize_anchor(fragment, &mut remembered).unwrap();
        assert_eq!(repaired_with_memory.size.height, 22.0);
    }

    #[test]
    fn picks_screen_on_outer_edge_and_rejects_far_offscreen() {
        let primary = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0));
        let primary_visible = NSRect::new(NSPoint::new(0.0, 40.0), NSSize::new(1440.0, 835.0));
        let screens = [(primary, primary_visible)];

        // 贴在最右缘 x == 1440 或轻微越界 2 pt 仍命中该屏
        assert_eq!(
            pick_screen_for_point(NSPoint::new(1440.0, 500.0), &screens),
            Some(primary_visible)
        );
        assert_eq!(
            pick_screen_for_point(NSPoint::new(1442.0, 500.0), &screens),
            Some(primary_visible)
        );
        // 明显离屏的假坐标仍应拒绝
        assert_eq!(
            pick_screen_for_point(NSPoint::new(-1000.0, -1000.0), &screens),
            None
        );
    }

    #[test]
    fn reverse_above_requires_enabled_vertical_candidate_list_above_cursor() {
        assert!(should_reverse_above(
            true,
            LayoutMode::Vertical,
            false,
            true
        ));
        assert!(!should_reverse_above(
            false,
            LayoutMode::Vertical,
            false,
            true
        ));
        assert!(!should_reverse_above(
            true,
            LayoutMode::Horizontal,
            false,
            true
        ));
        assert!(!should_reverse_above(
            true,
            LayoutMode::Vertical,
            true,
            true
        ));
        assert!(!should_reverse_above(
            true,
            LayoutMode::Vertical,
            false,
            false
        ));
    }
}
