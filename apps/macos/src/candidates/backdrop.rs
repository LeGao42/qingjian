//! 系统材质：主题写了 `material` 时垫在候选位图底下的那层系统视图，大小与圆角跟着内容区走。
//!
//! 面板的内容视图是一个空容器，里面材质视图在下、候选视图在上。阴影直接画在材质视图的图层上
//! （`NSShadow`，面板关掉 `setHasShadow`）：在 macOS 27.2 SDK 下，透明无边框 `NSPanel` 开系统阴影会在
//! `NSGlassEffectView` / `NSVisualEffectView` 外圈叠出一条 1px 死黑描边；使用层阴影并在面板四周留透明边可避免。
//! 玻璃用 macOS 26 的 `NSGlassEffectView`，更早的系统没有这个类，退回毛玻璃 `NSVisualEffectView`。
//! 新玻璃会随背后内容变深变浅，并改它里面内容的外观。主题写了 `appearance: "auto"` 时玻璃里放一个不画东西的探针，
//! 候选视图按探针的深浅取主题，文字跟着反色；没写时要材质跟锁定的外观或系统外观走，可新玻璃不认设给它的外观
//! （macOS 26.6 实测，压在深色背景上照样变深），所以换成毛玻璃再钉外观。

use std::cell::RefCell;

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBezierPath, NSBitmapImageRep, NSBox, NSBoxType, NSCalibratedRGBColorSpace, NSColor,
    NSGlassEffectView, NSGlassEffectViewStyle, NSImage, NSImageResizingMode, NSImageScaling,
    NSImageView, NSShadow, NSTitlePosition, NSView, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
    NSWorkspace,
};
use objc2_foundation::{NSArray, NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use qingjian_render::{Material, MaterialBacking, MaterialSurface, MaterialTint};

use super::bounds::ViewBounds;
use super::view::CandidateView;

/// 系统材质层阴影在面板四周留出的透明边（点），确保深色背景下模糊半径 20、下偏 6 的投影完整衰减不被裁切。
pub(super) const SHADOW_PAD_X: f64 = 36.0;
const SHADOW_PAD_TOP: f64 = 30.0;
const SHADOW_PAD_BOTTOM: f64 = 44.0;

/// 材质布局结果：面板总尺寸与候选视图在面板容器里的左下角偏移（窗口按它抵消，保持内容区紧贴光标）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropLayout {
    pub panel_size: NSSize,
    pub offset: NSPoint,
}

/// 材质层上的浅色 / 深色着色与边框（点）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SurfacePair {
    pub light: Option<MaterialSurface>,

    pub dark: Option<MaterialSurface>,
}

impl SurfacePair {
    fn pick(&self, dark: bool) -> Option<&MaterialSurface> {
        if dark {
            self.dark.as_ref()
        } else {
            self.light.as_ref()
        }
    }
}

pub struct ProbeIvars {
    /// 外观变了叫它重画。
    candidate: RefCell<Weak<CandidateView>>,

    /// 探针所在的玻璃视图：随背后内容翻深浅时同步调整浮层阴影。
    glass: RefCell<Weak<NSGlassEffectView>>,

    /// 盖在玻璃上的着色与描边层：随背后内容翻深浅时即时切浅色 / 深色光学渐变。
    surface: RefCell<Weak<NSImageView>>,

    /// 浅色 / 深色两套着色定义与当前圆角（点）。
    surfaces: RefCell<(SurfacePair, f64)>,
}

define_class!(
    // SAFETY: NSView 允许子类化；没有实现 Drop。
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ProbeIvars]
    struct AppearanceProbe;

    impl AppearanceProbe {
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            // SAFETY: 调父类的同名方法，无参数
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            let dark = is_dark(&self.effectiveAppearance());
            tracing::debug!(dark, "glass backdrop changed appearance");
            if let Some(glass) = self.ivars().glass.borrow().load() {
                glass.setShadow(Some(&material_shadow(dark)));
            }
            if let Some(surface) = self.ivars().surface.borrow().load() {
                let (pair, radius) = &*self.ivars().surfaces.borrow();
                apply_surface(&surface, pair.pick(dark), *radius);
            }
            if let Some(candidate) = self.ivars().candidate.borrow().load() {
                candidate.setNeedsDisplay(true);
            }
        }
    }
);

impl AppearanceProbe {
    fn new(
        mtm: MainThreadMarker,
        candidate: &CandidateView,
        glass: &NSGlassEffectView,
        surface: &NSImageView,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ProbeIvars {
            candidate: RefCell::new(Weak::from(candidate)),
            glass: RefCell::new(Weak::from(glass)),
            surface: RefCell::new(Weak::from(surface)),
            surfaces: RefCell::new((SurfacePair::default(), 0.0)),
        });
        // SAFETY: NSView 的指定初始化方法
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] }
    }
}

pub struct Backdrop {
    /// 面板的内容视图。
    container: Retained<NSView>,

    /// 盖在系统材质层上的 GPU 光学着色与连续圆角细边（宽度扩缩变形时与材质层同步缩放，零接缝）。
    surface: Retained<NSImageView>,

    /// 候选视图的裁剪包装层：常态不裁切，宽度平滑变形期间按材质圆角裁切以实现无拉伸展开。
    content_clip: Retained<NSView>,

    /// 候选视图：装在 `content_clip` 内，材质视图插在 `surface` 下面。
    candidate: Retained<CandidateView>,

    /// 正垫着的材质视图，连同它的种类与圆角（点）。
    installed: Option<Installed>,
}

struct Installed {
    material: Material,

    radius: f64,

    /// 上次应用给材质视图的层阴影是浅色还是深色，避免同外观下重复设置。
    shadow_dark: Option<bool>,

    /// 上次绘制到 `surface` 层的着色、边框与圆角，相同时跳过重建 1×256 渐变贴图。
    applied_surface: Option<(Option<MaterialSurface>, f64)>,

    /// 文字跟着材质反色时玻璃里的探针。
    probe: Option<Retained<AppearanceProbe>>,

    view: MaterialView,
}

enum MaterialView {
    Solid(Retained<NSBox>),

    Glass(Retained<NSGlassEffectView>),

    Blur(Retained<NSVisualEffectView>),
}

impl MaterialView {
    fn as_view(&self) -> &NSView {
        match self {
            Self::Solid(view) => view,
            Self::Glass(view) => view,
            Self::Blur(view) => view,
        }
    }
}

impl Backdrop {
    pub fn new(mtm: MainThreadMarker, candidate: &Retained<CandidateView>) -> Self {
        let frame = candidate.frame();
        let container = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let surface = NSImageView::initWithFrame(NSImageView::alloc(mtm), NSRect::ZERO);
        surface.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        surface.setWantsLayer(true);
        surface.setHidden(true);
        let content_clip = NSView::initWithFrame(NSView::alloc(mtm), frame);
        content_clip.setWantsLayer(true);
        content_clip.addSubview(candidate);
        container.addSubview(&surface);
        container.addSubview(&content_clip);
        Self {
            container,
            surface,
            content_clip,
            candidate: candidate.clone(),
            installed: None,
        }
    }

    /// 装进面板的内容视图。
    pub fn container(&self) -> &NSView {
        &self.container
    }

    /// 盖在系统材质层上的光学着色与细边视图（宽度变形过渡时与材质视图同步缩放）。
    pub(super) fn surface_view(&self) -> &NSView {
        &self.surface
    }

    /// 候选视图外层的裁剪容器（宽度变形过渡时动态调整）。
    pub(super) fn content_clip(&self) -> &NSView {
        &self.content_clip
    }

    /// 候选视图本体。
    pub(super) fn candidate(&self) -> &CandidateView {
        &self.candidate
    }

    /// 当前垫在底下的系统材质视图。
    pub(super) fn material_view(&self) -> Option<&NSView> {
        self.installed
            .as_ref()
            .map(|installed| installed.view.as_view())
    }

    /// 把裁剪容器与候选视图恢复到常态位置（不裁切）。
    pub(super) fn settle_content(&self, offset: NSPoint, bounds: ViewBounds) {
        set_clip_mask(&self.content_clip, false, 0.0);
        self.content_clip.setFrame(NSRect::new(offset, bounds.size));
        self.candidate
            .setFrame(NSRect::new(NSPoint::ZERO, bounds.size));
    }

    /// 按这一帧垫材质并排好材质视图、着色层与候选视图；返回面板应有的尺寸及候选视图偏移（`None` 撤掉材质、无留边）。
    pub fn update(
        &mut self,
        material: Option<MaterialBacking>,
        surfaces: &SurfacePair,
        bounds: ViewBounds,
    ) -> BackdropLayout {
        let layout = backdrop_layout(bounds.size, material.is_some());
        self.settle_content(layout.offset, bounds);
        let Some(mut backing) = material else {
            if let Some(installed) = self.installed.take() {
                installed.view.as_view().removeFromSuperview();
                self.candidate.set_appearance_source(None);
            }
            self.surface.setHidden(true);
            return layout;
        };
        if backing.kind == Material::Glass && !backing.follows_backdrop {
            backing.kind = Material::Blur;
        }
        let (solid, contrast) = display_preferences();
        let reusable = self.installed.as_ref().is_some_and(|installed| {
            installed.material == backing.kind
                && matches!(installed.view, MaterialView::Solid(_)) == solid
        });
        if !reusable {
            if let Some(installed) = self.installed.take() {
                installed.view.as_view().removeFromSuperview();
                self.candidate.set_appearance_source(None);
            }
            let view = build(self.container.mtm(), backing.kind, solid);
            self.container.addSubview_positioned_relativeTo(
                view.as_view(),
                NSWindowOrderingMode::Below,
                Some(&self.surface),
            );
            self.installed = Some(Installed {
                material: backing.kind,
                radius: -1.0,
                shadow_dark: None,
                applied_surface: None,
                probe: None,
                view,
            });
        }
        let Some(installed) = &mut self.installed else {
            return layout;
        };
        let view = installed.view.as_view();
        let material_frame = NSRect::new(
            NSPoint::new(
                layout.offset.x + bounds.content.origin.x,
                layout.offset.y + bounds.content.origin.y,
            ),
            bounds.content.size,
        );
        view.setFrame(material_frame);
        self.surface.setFrame(material_frame);
        let radius = f64::from(backing.radius);
        if installed.radius != radius {
            installed.radius = radius;
            match &installed.view {
                MaterialView::Solid(view) => view.setCornerRadius(radius),
                MaterialView::Glass(view) => view.setCornerRadius(radius),
                MaterialView::Blur(view) => view.setMaskImage(Some(&rounded_mask(radius))),
            }
        }
        let active_dark = match (&installed.view, backing.follows_backdrop) {
            (MaterialView::Glass(glass), true) => {
                if installed.probe.is_none() {
                    let probe = AppearanceProbe::new(
                        self.container.mtm(),
                        &self.candidate,
                        glass,
                        &self.surface,
                    );
                    glass.setContentView(Some(&probe));
                    self.candidate
                        .set_appearance_source(Some(Retained::into_super(probe.clone())));
                    installed.probe = Some(probe);
                }
                if let Some(probe) = &installed.probe {
                    *probe.ivars().surfaces.borrow_mut() = (surfaces.clone(), radius);
                }
                glass.setAppearance(None);
                let dark = installed
                    .probe
                    .as_ref()
                    .is_some_and(|probe| is_dark(&probe.effectiveAppearance()));
                if installed.shadow_dark != Some(dark) {
                    installed.shadow_dark = Some(dark);
                    glass.setShadow(Some(&material_shadow(dark)));
                }
                dark
            }
            _ => {
                if installed.probe.take().is_some() {
                    if let MaterialView::Glass(glass) = &installed.view {
                        glass.setContentView(None);
                    }
                    self.candidate.set_appearance_source(None);
                }
                let dark = backing
                    .locked_dark
                    .unwrap_or_else(|| is_dark(&self.container.effectiveAppearance()));
                view.setAppearance(named(dark).as_deref());
                if installed.shadow_dark != Some(dark) {
                    installed.shadow_dark = Some(dark);
                    view.setShadow(Some(&material_shadow(dark)));
                }
                if let MaterialView::Solid(solid) = &installed.view {
                    view.effectiveAppearance()
                        .performAsCurrentDrawingAppearance(&block2::StackBlock::new(|| {
                            let space = objc2_app_kit::NSColorSpace::sRGBColorSpace();
                            let background = NSColor::windowBackgroundColor();
                            let background = background
                                .colorUsingColorSpace(&space)
                                .unwrap_or(background);
                            solid.setFillColor(&background.colorWithAlphaComponent(1.0));
                            let label = NSColor::labelColor();
                            solid.setBorderColor(
                                &label.colorUsingColorSpace(&space).unwrap_or(label),
                            );
                            solid.setBorderWidth(if contrast { 1.0 } else { 0.0 });
                        }));
                }
                dark
            }
        };
        let active_surface = if solid {
            None
        } else {
            surfaces.pick(active_dark).cloned()
        };
        let cache_key = (active_surface.clone(), radius);
        if installed.applied_surface.as_ref() != Some(&cache_key) {
            apply_surface(&self.surface, active_surface.as_ref(), radius);
            installed.applied_surface = Some(cache_key);
        }
        layout
    }
}

/// 按是否垫了系统材质算面板总尺寸与候选视图偏移：垫材质时四周留出层阴影空间，不垫时原样铺满。
fn backdrop_layout(view_size: NSSize, has_material: bool) -> BackdropLayout {
    if !has_material {
        return BackdropLayout {
            panel_size: view_size,
            offset: NSPoint::ZERO,
        };
    }
    BackdropLayout {
        panel_size: NSSize::new(
            view_size.width + SHADOW_PAD_X * 2.0,
            view_size.height + SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM,
        ),
        offset: NSPoint::new(SHADOW_PAD_X, SHADOW_PAD_BOTTOM),
    }
}

/// 在关闭 Core Animation 隐式动画的事务里开关裁剪层的连续圆角遮罩，避免 `cornerRadius` 附带 250 ms 默认补间。
pub(super) fn set_clip_mask(view: &NSView, masked: bool, corner_radius: f64) {
    // SAFETY: `NSView::layer` 与 `CALayer` 的 `masksToBounds`/`cornerRadius`/`cornerCurve` 及 `CATransaction` 均为系统公开 API。
    unsafe {
        let layer: Option<Retained<AnyObject>> = msg_send![view, layer];
        let Some(layer) = layer else {
            return;
        };
        let tx = AnyClass::get(c"CATransaction");
        if let Some(tx) = tx {
            let _: () = msg_send![tx, begin];
            let _: () = msg_send![tx, setDisableActions: Bool::YES];
        }
        let _: () = msg_send![&*layer, setMasksToBounds: Bool::new(masked)];
        if masked {
            let _: () = msg_send![&*layer, setCornerRadius: corner_radius];
            let curve = NSString::from_str("continuous");
            let _: () = msg_send![&*layer, setCornerCurve: &*curve];
        } else {
            let _: () = msg_send![&*layer, setCornerRadius: 0.0_f64];
        }
        if let Some(tx) = tx {
            let _: () = msg_send![tx, commit];
        }
    }
}

/// 把材质层的光学渐变贴图与连续圆角描边应用到 GPU 覆盖层（空时隐藏）。
fn apply_surface(view: &NSImageView, surface: Option<&MaterialSurface>, radius: f64) {
    let Some(surface) = surface.filter(|s| !s.is_empty()) else {
        view.setImage(None);
        view.setHidden(true);
        return;
    };
    view.setHidden(false);
    let image = surface.tint.as_ref().and_then(tint_strip_image);
    view.setImage(image.as_deref());
    // SAFETY: `NSView::layer`、`CALayer` 圆角/边框与 `CATransaction` 均为系统公开 API。
    unsafe {
        let layer: Option<Retained<AnyObject>> = msg_send![view, layer];
        let Some(layer) = layer else {
            return;
        };
        let tx = AnyClass::get(c"CATransaction");
        if let Some(tx) = tx {
            let _: () = msg_send![tx, begin];
            let _: () = msg_send![tx, setDisableActions: Bool::YES];
        }
        let _: () = msg_send![&*layer, setMasksToBounds: Bool::YES];
        let _: () = msg_send![&*layer, setCornerRadius: radius];
        let curve = NSString::from_str("continuous");
        let _: () = msg_send![&*layer, setCornerCurve: &*curve];
        if let Some((width, color)) = surface.border {
            let ns_color = NSColor::colorWithSRGBRed_green_blue_alpha(
                f64::from(color.r) / 255.0,
                f64::from(color.g) / 255.0,
                f64::from(color.b) / 255.0,
                f64::from(color.a) / 255.0,
            );
            let cg_color: *const AnyObject = msg_send![&*ns_color, CGColor];
            let _: () = msg_send![&*layer, setBorderWidth: f64::from(width)];
            let _: () = msg_send![&*layer, setBorderColor: cg_color];
        } else {
            let _: () = msg_send![&*layer, setBorderWidth: 0.0_f64];
            let null_color: *const AnyObject = std::ptr::null();
            let _: () = msg_send![&*layer, setBorderColor: null_color];
        }
        if let Some(tx) = tx {
            let _: () = msg_send![tx, commit];
        }
    }
}

/// 把纯色或竖直渐变烤成 `1 × 256` 预乘 RGBA 贴图，供 `NSImageView` 在 GPU 上横向无损拉伸。
fn tint_strip_image(tint: &MaterialTint) -> Option<Retained<NSImage>> {
    const HEIGHT: usize = 256;
    let pixels = sample_tint_strip(tint, HEIGHT);
    // SAFETY: `NSBitmapImageRep` 分配 1×256 的预乘 RGBA 缓冲，随后把等长像素按行拷进去。
    unsafe {
        let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            1,
            HEIGHT as isize,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            4,
            32,
        )?;
        let stride = rep.bytesPerRow() as usize;
        let data = rep.bitmapData();
        for (row, rgba) in pixels.as_chunks::<4>().0.iter().enumerate() {
            std::ptr::copy_nonoverlapping(rgba.as_ptr(), data.add(row * stride), 4);
        }
        let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(1.0, HEIGHT as f64));
        image.addRepresentation(&rep);
        Some(image)
    }
}

/// 沿自上而下 `0..height` 采样预乘 RGBA 像素条。
fn sample_tint_strip(tint: &MaterialTint, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; height * 4];
    for row in 0..height {
        let t = if height <= 1 {
            0.0
        } else {
            row as f32 / (height - 1) as f32
        };
        let color = match tint {
            MaterialTint::Solid(color) => *color,
            MaterialTint::VerticalGradient(stops) => sample_gradient(stops, t),
        };
        let a = f32::from(color.a) / 255.0;
        let base = row * 4;
        out[base] = (f32::from(color.r) * a).round() as u8;
        out[base + 1] = (f32::from(color.g) * a).round() as u8;
        out[base + 2] = (f32::from(color.b) * a).round() as u8;
        out[base + 3] = color.a;
    }
    out
}

fn sample_gradient(stops: &[(qingjian_render::Color, f32)], t: f32) -> qingjian_render::Color {
    let Some(&(first_color, first_pos)) = stops.first() else {
        return qingjian_render::Color::rgba(0, 0, 0, 0);
    };
    if stops.len() == 1 || t <= first_pos {
        return first_color;
    }
    for pair in stops.windows(2) {
        let (c0, p0) = pair[0];
        let (c1, p1) = pair[1];
        if t <= p1 {
            let span = (p1 - p0).max(f32::EPSILON);
            let k = ((t - p0) / span).clamp(0.0, 1.0);
            let lerp =
                |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * k).round() as u8;
            return qingjian_render::Color::rgba(
                lerp(c0.r, c1.r),
                lerp(c0.g, c1.g),
                lerp(c0.b, c1.b),
                lerp(c0.a, c1.a),
            );
        }
    }
    stops.last().map_or(first_color, |&(color, _)| color)
}

/// 材质视图自带的柔和层阴影，替代 `NSPanel::setHasShadow(true)` 以避免 macOS 27 外圈 1px 黑边。
/// 深色背景下提高阴影不透明度与扩散半径，避免玻璃浮层与暗色窗口贴在一起失去层次。
fn material_shadow(dark: bool) -> Retained<NSShadow> {
    let shadow = NSShadow::new();
    let (offset_y, blur, alpha) = if dark {
        (-6.0, 20.0, 0.52)
    } else {
        (-4.0, 14.0, 0.20)
    };
    shadow.setShadowOffset(NSSize::new(0.0, offset_y));
    shadow.setShadowBlurRadius(blur);
    let color = NSColor::colorWithCalibratedWhite_alpha(0.0, alpha);
    shadow.setShadowColor(Some(&color));
    shadow
}

/// 外观是不是深色。
fn is_dark(appearance: &NSAppearance) -> bool {
    // SAFETY: 只读 AppKit 导出的常量名
    let names = unsafe { NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]) };
    let matched = appearance.bestMatchFromAppearancesWithNames(&names);
    // SAFETY: 同上
    matched.is_some_and(|name| unsafe { name.isEqualToString(NSAppearanceNameDarkAqua) })
}

/// 浅色 / 深色的系统外观。
fn named(dark: bool) -> Option<Retained<NSAppearance>> {
    // SAFETY: 只读 AppKit 导出的常量名
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    NSAppearance::appearanceNamed(name)
}

/// 系统显示偏好：`(不透明底, 增强对比度)`。「增强对比度」也要不透明底，轮廓画在底色上才清楚。
fn display_preferences() -> (bool, bool) {
    let workspace = NSWorkspace::sharedWorkspace();
    let contrast = workspace.accessibilityDisplayShouldIncreaseContrast();
    (
        contrast || workspace.accessibilityDisplayShouldReduceTransparency(),
        contrast,
    )
}

/// 建材质视图：`solid` 时用不透明的 `NSBox`；玻璃要系统有 `NSGlassEffectView`（macOS 26 起），没有就退回毛玻璃；阴影画在材质视图图层上。
fn build(mtm: MainThreadMarker, material: Material, solid: bool) -> MaterialView {
    let frame = NSRect::ZERO;
    if solid {
        let view = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
        view.setBoxType(NSBoxType::Custom);
        view.setTitlePosition(NSTitlePosition::NoTitle);
        view.setContentViewMargins(NSSize::ZERO);
        view.setTransparent(false);
        view.setWantsLayer(true);
        view.setShadow(Some(&material_shadow(false)));
        return MaterialView::Solid(view);
    }
    if material == Material::Glass && AnyClass::get(c"NSGlassEffectView").is_some() {
        let view = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
        view.setStyle(NSGlassEffectViewStyle::Regular);
        view.setWantsLayer(true);
        view.setShadow(Some(&material_shadow(false)));
        return MaterialView::Glass(view);
    }
    let view = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
    view.setMaterial(NSVisualEffectMaterial::Popover);
    view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    // 输入法进程从不在前台，跟随窗口激活状态的话材质会一直是失活的灰
    view.setState(NSVisualEffectState::Active);
    view.setWantsLayer(true);
    view.setShadow(Some(&material_shadow(false)));
    MaterialView::Blur(view)
}

/// 毛玻璃的圆角遮罩：一个 `2r + 1` 见方的圆角块，四角按 `r` 切成九宫格拉伸到视图大小。
fn rounded_mask(radius: f64) -> Retained<NSImage> {
    let side = radius * 2.0 + 1.0;
    let draw = RcBlock::new(move |rect: NSRect| -> Bool {
        NSColor::blackColor().set();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius).fill();
        Bool::YES
    });
    let image =
        NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(side, side), false, &draw);
    image.setCapInsets(NSEdgeInsets {
        top: radius,
        left: radius,
        bottom: radius,
        right: radius,
    });
    image.setResizingMode(NSImageResizingMode::Stretch);
    image
}

#[cfg(test)]
mod tests {
    use objc2_foundation::{NSPoint, NSSize};

    use super::{
        BackdropLayout, SHADOW_PAD_BOTTOM, SHADOW_PAD_TOP, SHADOW_PAD_X, backdrop_layout,
        material_shadow,
    };

    #[test]
    fn pads_panel_only_when_material_is_active() {
        let size = NSSize::new(240.0, 64.0);
        assert_eq!(
            backdrop_layout(size, false),
            BackdropLayout {
                panel_size: size,
                offset: NSPoint::ZERO,
            }
        );
        assert_eq!(
            backdrop_layout(size, true),
            BackdropLayout {
                panel_size: NSSize::new(
                    240.0 + SHADOW_PAD_X * 2.0,
                    64.0 + SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM,
                ),
                offset: NSPoint::new(SHADOW_PAD_X, SHADOW_PAD_BOTTOM),
            }
        );
    }

    #[test]
    fn dark_material_shadow_is_deeper_than_light() {
        let light = material_shadow(false);
        let dark = material_shadow(true);
        assert!(dark.shadowBlurRadius() > light.shadowBlurRadius());
        assert!(
            dark.shadowColor().unwrap().alphaComponent()
                > light.shadowColor().unwrap().alphaComponent()
        );
    }
}
