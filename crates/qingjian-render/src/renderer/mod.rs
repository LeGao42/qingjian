//! 渲染器：一帧 + 排布 + 主题 → 位图。排版与 macOS 壳的 `CandidateView` 一致：顶部拼音行，竖排一行一个候选、横排排成一行。
//!
//! 先按帧和主题模板建一棵场景树（[`Scene`]），布局后算出点击区域，再交给引擎的 [`Stage`] 画、做过渡与动画。
//! 内部全用像素：主题里的点数进来先乘缩放倍数。

mod build;
mod decorations;
mod hit;
mod keyboard;
mod menu;
mod overhang;
mod panel;
mod rendered;
mod status;

use std::path::PathBuf;
use std::time::Instant;

use bamboo_slip::taffy::{LengthPercentageAuto, NodeId};
use bamboo_slip::{
    Color, FontLibrary, FontSpec, RenderError, Scene, Stage, TextPainter, TextStyle,
};

use crate::frame::Frame;
use crate::layout::Layout;
use crate::theme::Theme;
use crate::theme::file::MaterialAppearance;
use crate::{MaterialBacking, MaterialSurface};

use build::Builder;

pub use hit::{HitRegion, HitTarget, PanelHit, PreeditHit};
pub use menu::MenuStyle;
pub use overhang::VisibleOverhang;
pub use rendered::Rendered;
pub use status::{RenderedStatus, StatusCell};

/// 光学字号（点）：20 pt 以下 CoreText 给系统字体用的就是这一档。
const OPTICAL_SIZE: f32 = 17.0;

/// 候选词的文字样式名：状态条之外只有核对字体回退时直接用到。
const CANDIDATE_FONT: &str = "candidate";

pub struct Renderer {
    /// 引擎：画位图、留上一帧做过渡与动画。
    stage: Stage,

    /// 上一帧候选窗的点击区域，动画帧照抄（布局不变）。
    hits: Vec<HitRegion>,

    /// 上一帧拼音行各字之间的位置，动画帧照抄。
    preedit: Option<PreeditHit>,

    /// 壳能在窗口底下垫系统材质（见 [`Self::set_material_support`]）。
    material_support: bool,

    /// 壳的材质圆角是系统定死的（像 Windows 11 的窗口圆角）：点，见 [`Self::set_material_corner_radius`]。
    material_corner: Option<f32>,

    /// 上一帧要垫的材质，动画帧照抄。
    material: Option<MaterialBacking>,

    /// 壳接管系统材质层上的底层着色与边框绘制（候选位图只留透明前景，宽度平滑收缩时无接缝）。
    host_material_surface: bool,

    /// 上一帧交给壳的材质层着色与边框，动画帧照抄。
    material_surface: Option<MaterialSurface>,

    /// 候选窗口的最小内容宽度（点）：与主题自带 `min_width` 取较大值；`None` 照主题。
    width_floor: Option<f32>,

    /// 候选窗口宽度超出下限时的向上步进分档（点）：减少微幅抖动；`None` 不分档。
    width_step: Option<f32>,

    /// 上一帧保持的宽度（点）：自然宽度比它小且差值在 `width_shrink_slack` 内时维持不变，超出则回缩。
    width_hold: Option<f32>,

    /// 触发回缩前的滞回宽容度（点）。
    width_shrink_slack: f32,
}

impl Renderer {
    pub fn new(library: FontLibrary) -> Self {
        let mut stage = Stage::new(library);
        stage.text().set_optical_size(Some(OPTICAL_SIZE));
        Self {
            stage,
            hits: Vec::new(),
            preedit: None,
            material_support: false,
            material_corner: None,
            material: None,
            host_material_surface: false,
            material_surface: None,
            width_floor: None,
            width_step: None,
            width_hold: None,
            width_shrink_slack: 0.0,
        }
    }

    /// 设候选窗口的内容最小宽度与向上步进分档（均以点为单位），供壳在单次组句会话内稳住窗口宽度。
    /// `min_width` 与主题自带的 `min_width` 取较大值；自然宽度超出下限时按 `step` 向上取整再排版。
    /// 传 `(None, None)` 恢复按内容贴合。只作用于竖排与横排候选窗，不影响移动端候选条。
    pub fn set_width_constraint(&mut self, min_width: Option<f32>, step: Option<f32>) {
        self.width_floor = min_width.filter(|w| w.is_finite() && *w > 0.0);
        self.width_step = step.filter(|s| s.is_finite() && *s > 0.0);
    }

    /// 设弹性滞回锁宽：`hold` 是当前保持的宽度（点），自然分档宽度比它小且差值不超过 `shrink_slack` 时维持 `hold`
    /// 吸收微幅抖动，超出 `shrink_slack`（如删除长句）时立刻回缩到自然分档宽度，避免右侧留下大段空白。
    pub fn set_width_hysteresis(&mut self, hold: Option<f32>, shrink_slack: f32) {
        self.width_hold = hold.filter(|w| w.is_finite() && *w > 0.0);
        self.width_shrink_slack = if shrink_slack.is_finite() && shrink_slack > 0.0 {
            shrink_slack
        } else {
            0.0
        };
    }

    /// 壳能不能自己在系统材质层上画底层着色与边框（如 macOS 液态玻璃宽度流畅收缩变形时避免位图与玻璃接缝）。
    pub fn set_host_material_surface(&mut self, supported: bool) {
        self.host_material_surface = supported;
    }

    /// 按排布与主题解析材质层上的着色与边框（不建场景树），供壳在浅深外观切换时即时同步材质层。
    pub fn resolve_material_surface(layout: Layout, theme: &Theme) -> Option<MaterialSurface> {
        Builder::resolve_material_surface(theme, layout)
    }

    /// 壳能不能在窗口底下垫系统材质。能的话，写了 `material` 的主题不画窗口底色与投影，
    /// 由 [`Rendered::material`] 告诉壳垫哪种、圆角多大、文字深浅跟谁；不能的话照旧画主题的 `fill`。
    pub fn set_material_support(&mut self, supported: bool) {
        self.material_support = supported;
    }

    /// 壳垫的材质圆角由系统定死、不能按主题裁时（Windows 11 的 DWM 窗口圆角），告诉渲染器这个圆角（点）：
    /// 垫了材质时根节点的圆角换成它，描边与系统裁出的形状对齐。`None`（缺省）照主题写的圆角。
    pub fn set_material_corner_radius(&mut self, radius: Option<f32>) {
        self.material_corner = radius;
    }

    fn text(&mut self) -> &mut TextPainter {
        self.stage.text()
    }

    /// 汉字用哪个地区的字形：`zh-CN`、`zh-TW`、`zh-HK`、`ja`、`ko`…，跟着用户正在打的文字走，不跟界面语言。
    /// 各个 `render_*` 按帧数据里的 `locale`（[`crate::Mode::locale`]、[`crate::PanelFrame::locale`]、[`crate::Keyboard::locale`]）自动设；换了才重建字体系统。
    pub fn set_locale(&mut self, locale: &str) {
        self.text().set_locale(locale);
    }

    /// 帧里写了 locale 才换；空的保持现状。
    fn follow_locale(&mut self, locale: &str) {
        if !locale.is_empty() {
            self.set_locale(locale);
        }
    }

    /// 加载主题要的字体：随主题带的文件，加上样式里写到、字体库里还没有的系统字族（`family_files` 由壳按平台的字体登记查文件）。
    /// 换主题时调；同一个文件只加载一次。字体没装的样式按回退链往后找，最后用界面字体。
    pub fn load_theme_fonts(
        &mut self,
        theme: &Theme,
        mut family_files: impl FnMut(&str) -> Vec<PathBuf>,
    ) {
        self.text().load_fonts(theme.font_files());
        for family in theme.font_families() {
            if !self.text().has_family(&family) {
                self.text().load_fonts(&family_files(&family));
            }
        }
    }

    /// 画一帧。`scale` 是点 → 像素的倍数（Retina 为 2）；位图按画出范围开（投影、伸出的装饰），根节点的盒子是内容区。
    /// 主题里带过渡的节点与上一帧配对，位置变了就从旧位置出发，[`Rendered::next_frame`] 告诉壳多久后要下一帧。
    pub fn render(
        &mut self,
        frame: &Frame,
        layout: Layout,
        theme: &Theme,
        scale: f32,
    ) -> Result<Rendered, RenderError> {
        self.render_at(frame, layout, theme, scale, Instant::now())
    }

    /// 同 [`Self::render`]，时间由调用方给（测试用固定时刻）。
    pub fn render_at(
        &mut self,
        frame: &Frame,
        layout: Layout,
        theme: &Theme,
        scale: f32,
        now: Instant,
    ) -> Result<Rendered, RenderError> {
        self.follow_locale(&frame.mode.locale);
        self.text().use_families(theme.families());
        self.stage.set_animations(theme.animations());
        let material = theme
            .file()
            .material
            .as_ref()
            .filter(|_| self.material_support);
        let width_floor = (layout != Layout::Strip)
            .then_some(self.width_floor)
            .flatten();
        let mut scene = Scene::new();
        let mut builder = Builder {
            scene: &mut scene,
            theme,
            scale,
            text: self.stage.text(),
            cell_nodes: Vec::new(),
            candidate_nodes: Vec::new(),
            sense_nodes: Vec::new(),
            action_nodes: Vec::new(),
            preedit_node: None,
            material_root: material.map(|spec| spec.tint.clone()),
            material_corner: self.material_corner,
            root_radius: 0.0,
            host_material_surface: self.host_material_surface,
            material_surface: None,
            width_floor,
            effective_min_width: 0.0,
        };
        let root = builder.window(frame, layout)?;
        let effective_min_width = builder.effective_min_width;
        self.material_surface = builder.material_surface;
        let locked_dark = theme.locked_dark();
        self.material = material.map(|spec| MaterialBacking {
            kind: spec.kind,
            radius: builder.root_radius,
            // 锁定了外观的主题只有一套颜色，跟不了
            follows_backdrop: spec.appearance() == MaterialAppearance::Auto
                && locked_dark.is_none(),
            locked_dark,
        });
        let nodes = HitNodes {
            candidates: builder.candidate_nodes,
            senses: builder.sense_nodes,
            actions: builder.action_nodes,
        };
        let preedit_node = builder.preedit_node;
        let mut content = scene.layout(root, self.stage.text())?;
        if layout != Layout::Strip
            && let Some(desired) = target_width(
                content.0 / scale,
                effective_min_width,
                self.width_step,
                self.width_hold,
                self.width_shrink_slack,
            )
        {
            scene.restyle(root, |style| {
                style.min_size.width = LengthPercentageAuto::length(desired * scale);
            })?;
            content = scene.layout(root, self.stage.text())?;
        }
        self.hits = hit_regions(&scene, root, &nodes, scale)?;
        self.preedit = match preedit_node {
            Some((node, edges)) => {
                let (x, y, _, height) = scene.rect_in(node, root)?;
                Some(PreeditHit {
                    y,
                    height,
                    edges: edges.into_iter().map(|edge| x + edge).collect(),
                })
            }
            None => None,
        };
        // 排布变了位置不可比，不与上一帧配对过渡
        let painted = self
            .stage
            .present(scene, root, content, layout as u64, scale, now)?;
        Ok(Rendered::new(painted, self.hits.clone())
            .with_material(self.material)
            .with_material_surface(self.material_surface.clone())
            .with_preedit(self.preedit.clone()))
    }

    /// 跟随系统的「减少动态效果」：开着时过渡直接跳到终点。
    pub fn set_reduce_motion(&mut self, reduce: bool) {
        self.stage.set_reduce_motion(reduce);
    }

    /// 主题里拉伸的 SVG 换了尺寸时先顶着、准确的后台画（缺省开）；逐像素比对的测试关掉。
    pub fn set_background_raster(&mut self, on: bool) {
        self.stage.set_background_raster(on);
    }

    /// 忘掉上一帧（窗口隐藏时调）：下次显示不从旧位置过渡，循环动画从头播。
    pub fn forget(&mut self) {
        self.stage.forget();
    }

    /// 有过渡或循环动画在播时，按 `now` 重画一帧（不重建树、不排版）；没有在播的返回 `None`。
    pub fn tick_at(&mut self, now: Instant) -> Result<Option<Rendered>, RenderError> {
        let painted = self.stage.tick_at(now)?;
        Ok(painted.map(|painted| {
            Rendered::new(painted, self.hits.clone())
                .with_material(self.material)
                .with_material_surface(self.material_surface.clone())
                .with_preedit(self.preedit.clone())
        }))
    }

    /// 同 [`Self::tick_at`]，用当前时间。
    pub fn tick(&mut self) -> Result<Option<Rendered>, RenderError> {
        self.tick_at(Instant::now())
    }

    /// 量一段文字在 `size` 点字号下的宽度（点），与原生排版的数值对照用。
    pub fn measure_points(&mut self, text: &str, size: f32) -> f32 {
        let style = TextStyle::new(FontSpec::new(size, size), size, Color::rgb(0, 0, 0), 1.0);
        self.text().measure(text, &style).width
    }

    /// 每个字形用到的字族名（按候选词的字号），验证回退链用。
    pub fn trace_families(&mut self, text: &str, theme: &Theme) -> Vec<String> {
        self.text().use_families(theme.families());
        let font = theme.font(CANDIDATE_FONT);
        let style = TextStyle::new(font, font.size, Color::rgb(0, 0, 0), theme.text_gamma());
        self.text().trace_families(text, &style)
    }
}

/// 点击区域对应的场景节点，实例化时收集。
struct HitNodes {
    candidates: Vec<(usize, NodeId)>,

    senses: Vec<(usize, usize, NodeId)>,

    actions: Vec<(HitTarget, NodeId)>,
}

/// 翻页箭头这类小图标的点击区域往外放几点，免得难点中；和候选重叠的地方候选先命中。
const ACTION_SLOP: f32 = 4.0;

/// 各候选、各条译词与写了 `action` 的节点的点击区域（内容区像素）：同一个目标的节点取外接矩形，
/// 译词排在前面先命中，`action` 排在最后。
fn hit_regions(
    scene: &Scene,
    root: NodeId,
    nodes: &HitNodes,
    scale: f32,
) -> Result<Vec<HitRegion>, RenderError> {
    let mut regions: Vec<HitRegion> = Vec::new();
    let mut add = |target: HitTarget, node: NodeId| -> Result<(), RenderError> {
        let rect = scene.rect_in(node, root)?;
        match regions.iter_mut().find(|region| region.target == target) {
            Some(region) => *region = region.union(rect),
            None => regions.push(HitRegion {
                x: rect.0,
                y: rect.1,
                width: rect.2,
                height: rect.3,
                target,
            }),
        }
        Ok(())
    };
    for &(candidate, sense, node) in &nodes.senses {
        add(HitTarget::Translation { candidate, sense }, node)?;
    }
    for &(candidate, node) in &nodes.candidates {
        add(HitTarget::Candidate(candidate), node)?;
    }
    for &(target, node) in &nodes.actions {
        add(target, node)?;
    }
    let slop = ACTION_SLOP * scale;
    let actions = regions.iter_mut().filter(|region| {
        nodes
            .actions
            .iter()
            .any(|(target, _)| *target == region.target)
    });
    for region in actions {
        region.x -= slop;
        region.y -= slop;
        region.width += 2.0 * slop;
        region.height += 2.0 * slop;
    }
    Ok(regions)
}

/// 当排版后的自然宽度超出下限时，按 `step` 向上取整到分档边界（点）；无需调整返回 `None`。
fn snapped_width(width: f32, base: f32, step: f32) -> Option<f32> {
    if width <= base + 0.5 || step <= 0.0 {
        return None;
    }
    let snapped = base + ((width - base) / step).ceil() * step;
    (snapped > width + 0.5).then_some(snapped)
}

/// 综合下限、步进分档与弹性滞回算出本帧目标宽度（点）：
/// - 先把自然宽度按 `step` 向上取整到分档；
/// - 若上次锁定的宽度 `hold` 只比当前分档宽出不超过 `shrink_slack`，维持 `hold` 吸收微幅波动；
/// - 差值超过 `shrink_slack`（删除长句、部分选词后变短）则立刻回缩到当前分档，避免右侧大段空白。
fn target_width(
    natural: f32,
    base: f32,
    step: Option<f32>,
    hold: Option<f32>,
    shrink_slack: f32,
) -> Option<f32> {
    let quantized = match step {
        Some(step) if step > 0.0 => snapped_width(natural, base, step).unwrap_or(natural.max(base)),
        _ => natural.max(base),
    };
    let desired = match hold {
        Some(held) if held > quantized + 0.5 && held - quantized <= shrink_slack + 0.5 => held,
        _ => quantized,
    };
    (desired > natural + 0.5).then_some(desired)
}

#[cfg(test)]
mod tests {
    use super::{snapped_width, target_width};

    #[test]
    fn snaps_only_above_base_to_next_step() {
        assert_eq!(snapped_width(300.0, 320.0, 32.0), None);
        assert_eq!(snapped_width(320.4, 320.0, 32.0), None);
        assert_eq!(snapped_width(322.0, 320.0, 32.0), Some(352.0));
        assert_eq!(snapped_width(351.8, 320.0, 32.0), None);
        assert_eq!(snapped_width(353.0, 320.0, 32.0), Some(384.0));
    }

    #[test]
    fn hysteresis_holds_small_dips_and_shrinks_after_large_deletions() {
        // 小幅变短（616 -> 592，差 24 <= 36）：维持 616 防止抖动
        assert_eq!(
            target_width(588.0, 280.0, Some(24.0), Some(616.0), 36.0),
            Some(616.0)
        );
        // 大幅变短（616 -> 568，差 48 > 36）：回缩到 568
        assert_eq!(
            target_width(560.0, 280.0, Some(24.0), Some(616.0), 36.0),
            Some(568.0)
        );
        // 删回短词（616 -> 280）：直接回缩到保底 280（自然宽已到 280 时返回 None 或 280）
        assert_eq!(
            target_width(250.0, 280.0, Some(24.0), Some(616.0), 36.0),
            Some(280.0)
        );
        assert_eq!(
            target_width(280.0, 280.0, Some(24.0), Some(616.0), 36.0),
            None
        );
    }
}
