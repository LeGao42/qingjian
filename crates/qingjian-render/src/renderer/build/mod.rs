//! 实例化：主题模板 + 一帧数据 → 场景树。节点按 `when` 取舍、按 `bind` 填数据，`use` 展开组件、`repeat` 按列表展开。
//!
//! 一个模板节点可能产出零个（条件不成立、绑定为空）或多个（`repeat`）场景节点，所以都往 `out` 里推。

mod cell;
mod clip;
mod context;
mod frame;
mod layout_style;
mod leaf;
mod matrix;
mod row;

use bamboo_slip::taffy::NodeId;

use crate::frame::Frame;
use crate::layout::Layout;
use crate::material::{MaterialSurface, MaterialTint};
use crate::renderer::{HitTarget, StatusCell};
use crate::theme::Theme;
use crate::theme::file::node::{BorderSpec, BoxSpec, EffectSpec, FillSpec, NodeKind, NodeSpec};
use crate::theme::file::{ColorSpec, FontRef};
use bamboo_slip::RenderError;
use bamboo_slip::{Effect, Scene, Visual};
use bamboo_slip::{TextPainter, TextStyle};

use context::Context;
pub(super) use frame::resolve_fill;

pub(super) struct Builder<'a> {
    pub(super) scene: &'a mut Scene,

    pub(super) theme: &'a Theme,

    /// 点 → 像素。
    pub(super) scale: f32,

    /// 量光标位置用。
    pub(super) text: &'a mut TextPainter,

    /// 状态条各格的盒子，按格的顺序；条件不成立没画出来的格为 `None`。
    pub(super) cell_nodes: Vec<Option<NodeId>>,

    /// 候选窗口里各候选产出的节点（第几个候选，节点）：点击区域取它们的外接矩形。
    pub(super) candidate_nodes: Vec<(usize, NodeId)>,

    /// 各候选译文里每条译词的片段节点（第几个候选，第几条，节点）。
    pub(super) sense_nodes: Vec<(usize, usize, NodeId)>,

    /// 写了 `action` 的节点（点中的目标，节点）。
    pub(super) action_nodes: Vec<(HitTarget, NodeId)>,

    /// 拼音行的节点与各字之间那道缝离行首的 x（像素），排版后换成 [`super::PreeditHit`]。
    pub(super) preedit_node: Option<(NodeId, Vec<f32>)>,

    /// 壳在窗口底下垫了系统材质：根节点的底色换成这个着色或渐变（`None` 不着色）、不画投影。实例化根节点时取走。
    pub(super) material_root: Option<Option<FillSpec>>,

    /// 垫了材质时根节点改用的圆角（点）：壳的材质圆角由系统定死时给，`None` 照主题。
    pub(super) material_corner: Option<f32>,

    /// 根节点的圆角（像素），壳按它裁材质。
    pub(super) root_radius: f32,

    /// 壳接管系统材质根节点的着色与边框绘制（候选位图只画前景，收缩变形无接缝）。
    pub(super) host_material_surface: bool,

    /// 交给壳在材质层上绘制的底层着色与边框（点）。
    pub(super) material_surface: Option<MaterialSurface>,

    /// 壳给候选窗口根节点的最小宽度（点），与主题自带 `min_width` 取较大值。
    pub(super) width_floor: Option<f32>,

    /// 本次窗口根节点实际生效的最小宽度（点），供渲染器做步进分档。
    pub(super) effective_min_width: f32,
}

impl<'a> Builder<'a> {
    /// 只建普通节点（状态条、面板与键位提示的装饰）用的实例化器：不垫材质，各类登记从空开始。
    pub(super) fn plain(
        scene: &'a mut Scene,
        theme: &'a Theme,
        scale: f32,
        text: &'a mut TextPainter,
    ) -> Self {
        Self {
            scene,
            theme,
            scale,
            text,
            cell_nodes: Vec::new(),
            candidate_nodes: Vec::new(),
            sense_nodes: Vec::new(),
            action_nodes: Vec::new(),
            preedit_node: None,
            material_root: None,
            material_corner: None,
            root_radius: 0.0,
            host_material_surface: false,
            material_surface: None,
            width_floor: None,
            effective_min_width: 0.0,
        }
    }

    /// 装饰节点：没有数据（条件按空帧算），写了 `action` 也不当点击区域。
    pub(super) fn decorations<'s>(
        &mut self,
        specs: impl Iterator<Item = &'s NodeSpec>,
    ) -> Result<Vec<NodeId>, RenderError> {
        let frame = Frame::default();
        let mut out = Vec::new();
        for spec in specs {
            self.instantiate(spec, Context::new(&frame), &BoxSpec::default(), &mut out)?;
        }
        Ok(out)
    }
}

impl Builder<'_> {
    /// 候选窗口的根节点。
    pub(super) fn window(&mut self, frame: &Frame, layout: Layout) -> Result<NodeId, RenderError> {
        let windows = &self.theme.file().windows;
        let spec = match layout {
            Layout::Vertical => &windows.vertical,
            Layout::Horizontal => &windows.horizontal,
            Layout::Strip => &windows.strip,
        };
        let min_width = match (spec.layout.min_width, self.width_floor) {
            (Some(theme_min), Some(floor)) => Some(theme_min.max(floor)),
            (theme_min, floor) => theme_min.or(floor),
        };
        self.effective_min_width = min_width.unwrap_or(0.0);
        let over = BoxSpec {
            min_width,
            ..BoxSpec::default()
        };
        self.root_with_box(spec, Context::new(&clip::shown(frame)), &over)
    }

    /// 状态条的根节点（主题写了 `status.root`）：格子按 `cells` 展开，各格的盒子记在 [`Self::cell_nodes`]。
    pub(super) fn status(
        &mut self,
        spec: &NodeSpec,
        frame: &Frame,
        cells: &[StatusCell],
    ) -> Result<NodeId, RenderError> {
        self.root_with_box(spec, Context::status(frame, cells), &BoxSpec::default())
    }

    /// 实例化根模板；什么都没产出（条件不成立）时给一个空节点。
    fn root_with_box(
        &mut self,
        spec: &NodeSpec,
        ctx: Context,
        over: &BoxSpec,
    ) -> Result<NodeId, RenderError> {
        let mut out = Vec::with_capacity(1);
        self.node(spec, ctx, over, &mut out)?;
        let root = match out.first() {
            Some(&root) => root,
            None => self
                .scene
                .node(bamboo_slip::taffy::Style::default(), Visual::Group, &[])?,
        };
        Ok(root)
    }

    /// 实例化一个模板节点；`over` 是外层 `use` 写的盒子属性，盖过这个节点自己的。写了 `action` 的，产出的节点都登记成点击区域。
    fn node(
        &mut self,
        spec: &NodeSpec,
        ctx: Context,
        over: &BoxSpec,
        out: &mut Vec<NodeId>,
    ) -> Result<(), RenderError> {
        let before = out.len();
        self.instantiate(spec, ctx, over, out)?;
        if let Some(action) = spec.action {
            let target = action.target();
            self.action_nodes
                .extend(out[before..].iter().map(|&node| (target, node)));
        }
        Ok(())
    }

    fn instantiate(
        &mut self,
        spec: &NodeSpec,
        ctx: Context,
        over: &BoxSpec,
        out: &mut Vec<NodeId>,
    ) -> Result<(), RenderError> {
        if spec.when.as_deref().is_some_and(|when| !ctx.holds(when)) {
            return Ok(());
        }
        let layout = spec.layout.overridden_by(over);
        let theme = self.theme;
        match &spec.kind {
            NodeKind::Frame { .. } => {
                self.frame(spec, &layout, ctx, out)?;
                self.mark_transition(spec, out);
                Ok(())
            }
            NodeKind::Use { component } => match theme.file().components.get(component) {
                Some(component) => self.node(component, ctx, &layout, out),
                None => Ok(()),
            },
            NodeKind::Repeat { bind, component } if bind == "cells" => {
                let Some(component) = theme.file().components.get(component) else {
                    return Ok(());
                };
                let cells = ctx.cells;
                for (i, cell) in cells.iter().enumerate() {
                    let before = out.len();
                    self.node(component, ctx.with_cell(cell, i, cells.len()), &layout, out)?;
                    // 每格第一个产出的节点就是这一格的盒子，点击按它的右边界分格
                    self.cell_nodes.push(out.get(before).copied());
                }
                Ok(())
            }
            NodeKind::Repeat { bind, component } => {
                let (Some(rows), Some(component)) =
                    (ctx.list(bind), theme.file().components.get(component))
                else {
                    return Ok(());
                };
                let mut order: Vec<usize> = (0..rows.len()).collect();
                if ctx.frame.reversed {
                    order.reverse();
                }
                for i in order {
                    let row = &rows[i];
                    let row_ctx = ctx.with_row(row, i, rows.len());
                    let before = out.len();
                    self.node(component, row_ctx, &layout, out)?;
                    self.candidate_nodes
                        .extend(out[before..].iter().map(|&node| (i, node)));
                }
                Ok(())
            }
            _ => {
                if let Some(node) = self.leaf(spec, &layout, ctx)? {
                    out.push(node);
                    self.mark_transition(spec, out);
                }
                Ok(())
            }
        }
    }

    /// 节点写了 `id` 与 `transition`：登记到刚产出的场景节点上（`out` 的最后一个）；写了 `animation` 同样登记。
    fn mark_transition(&mut self, spec: &NodeSpec, out: &[NodeId]) {
        if let (Some(animation), Some(&node)) = (&spec.animation, out.last()) {
            self.scene
                .set_animation(node, animation.keyframes(self.scale));
        }
        if let (Some(id), Some(transition), Some(&node)) = (&spec.id, &spec.transition, out.last())
        {
            let duration =
                std::time::Duration::from_secs_f32(transition.duration.max(0.0) / 1000.0);
            self.scene
                .set_transition(node, id.clone(), duration, transition.easing);
            if let Some(enter) = transition.enter {
                self.scene.set_enter(node, enter * self.scale);
            }
        }
    }

    /// 盒子属性里的不透明度（作用于整棵子树）与效果设到节点上；`effects` 为假时不设效果。
    fn apply_layer(&mut self, node: NodeId, layout: &BoxSpec, ctx: Context, effects: bool) {
        if let Some(opacity) = layout.opacity
            && opacity < 1.0
        {
            self.scene.set_opacity(node, opacity);
        }
        if let Some(effects) = layout.effects.as_ref().filter(|_| effects) {
            let effects = effects.iter().map(|spec| self.effect(spec, ctx)).collect();
            self.scene.set_effects(node, effects);
        }
    }

    /// 效果换成像素、颜色按当前数据与外观取值。
    fn effect(&self, spec: &EffectSpec, ctx: Context) -> Effect {
        spec.to_effect(self.scale, self.color(&spec.shadow().color, ctx))
    }

    /// 按排布与主题解析材质层上的底层着色与边框（不建场景树，供壳在背景深浅切换时即时切换光学着色）。
    pub(super) fn resolve_material_surface(
        theme: &Theme,
        layout: Layout,
    ) -> Option<MaterialSurface> {
        let material = theme.file().material.as_ref()?;
        let windows = &theme.file().windows;
        let spec = match layout {
            Layout::Vertical => &windows.vertical,
            Layout::Horizontal => &windows.horizontal,
            Layout::Strip => return None,
        };
        let NodeKind::Frame { border, .. } = &spec.kind else {
            return None;
        };
        let frame = Frame::default();
        let ctx = Context::new(&frame);
        let fill = material.tint.as_ref().and_then(|spec| {
            resolve_fill(theme, 1.0, spec, |color| resolve_color(theme, color, ctx))
        });
        let tint = match fill {
            None => None,
            Some(fill) => extract_material_tint(&fill)?,
        };
        let border = border
            .as_ref()
            .map(|spec| (spec.width, resolve_color(theme, &spec.color, ctx)));
        Some(MaterialSurface { tint, border })
    }

    /// 颜色节点：条件写法按当前数据取分支，再按外观取值。
    fn color(&self, spec: &ColorSpec, ctx: Context) -> bamboo_slip::Color {
        resolve_color(self.theme, spec, ctx)
    }

    /// 命名文字样式按倍数换成像素、配上颜色与当前外观的 gamma。
    /// 文字的描边：宽度换成像素、颜色按当前数据与外观取值。
    fn stroke(
        &self,
        stroke: Option<&BorderSpec>,
        ctx: Context,
    ) -> Option<(f32, bamboo_slip::Color)> {
        stroke.map(|stroke| (stroke.width * self.scale, self.color(&stroke.color, ctx)))
    }

    fn text_style(&self, font: &FontRef, color: bamboo_slip::Color) -> TextStyle {
        let spec = self.theme.font_ref(font);
        TextStyle::new(
            spec.scaled(self.scale),
            spec.size,
            color,
            self.theme.text_gamma(),
        )
    }
}

fn resolve_color(theme: &Theme, spec: &ColorSpec, ctx: Context) -> bamboo_slip::Color {
    let color = match spec {
        ColorSpec::Fixed(color) => color,
        ColorSpec::Switch {
            condition,
            then,
            otherwise,
        } => {
            if ctx.holds(condition) {
                then
            } else {
                otherwise
            }
        }
    };
    theme.color(color)
}

/// 纯色或竖直渐变（0° / 180°）可以由壳在 GPU 材质层上零接缝绘制；其余填充（斜向渐变或图片）留给位图渲染。
pub(super) fn extract_material_tint(fill: &bamboo_slip::Fill) -> Option<Option<MaterialTint>> {
    match fill {
        bamboo_slip::Fill::Solid(color) => Some(Some(MaterialTint::Solid(*color))),
        bamboo_slip::Fill::Linear { angle, stops } => {
            let normalized = angle.rem_euclid(360.0);
            if (normalized - 180.0).abs() < 0.5 {
                Some(Some(MaterialTint::VerticalGradient(stops.clone())))
            } else if normalized < 0.5 || (360.0 - normalized) < 0.5 {
                let mut flipped: Vec<(bamboo_slip::Color, f32)> = stops
                    .iter()
                    .rev()
                    .map(|&(color, pos)| (color, (1.0 - pos).clamp(0.0, 1.0)))
                    .collect();
                flipped.sort_by(|a, b| a.1.total_cmp(&b.1));
                Some(Some(MaterialTint::VerticalGradient(flipped)))
            } else {
                None
            }
        }
        _ => None,
    }
}
