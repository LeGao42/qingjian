//! 分段画：动画节点把树序切成几段，每段不动的内容各画进一张图层缓存起来；循环动画的每一帧只在变了的那块区域里
//! 按树序把「段 0、动画节点 1、段 1、……」叠一遍，只重画这一块。
//!
//! 节点按画的先后编号（进 `paint_subtree` 时取号），分段模式下只画号在范围里的节点；动画节点与过渡中的节点只占一个号、
//! 整棵子树跳过，另记下它的号与父节点左上角。容器拿子节点当阴影形状时临时退出分段模式，免得打乱编号。

use std::ops::Range;

use taffy::{NodeId, TraversePartialTree};

use super::{Scene, ShadowCache};
use crate::canvas::Canvas;
use crate::error::RenderError;
use crate::text::TextPainter;

/// 整像素包围盒 `(left, top, right, bottom)`。
pub(crate) type PixelBounds = (i32, i32, i32, i32);

/// 分段里跳过的一个动画节点：画的先后编号、父节点左上角（画布像素）。
#[derive(Debug, Clone, Copy)]
pub struct SplitMark {
    pub node: NodeId,

    pub order: usize,

    pub parent: (f32, f32),
}

impl Scene {
    /// 按分段模式画一遍 `root`：只画编号落在 `range` 里的节点，返回途中跳过的动画节点与过渡中的节点。
    pub(crate) fn paint_range(
        &self,
        root: NodeId,
        canvas: &mut Canvas,
        text: &mut TextPainter,
        shadows: Option<&mut ShadowCache>,
        origin: (f32, f32),
        range: Range<usize>,
    ) -> Result<Vec<SplitMark>, RenderError> {
        self.split.replace(Some(range));
        self.order.set(0);
        self.marks.borrow_mut().clear();
        let painted = self.paint_with(root, canvas, text, shadows, origin.0, origin.1);
        self.split.replace(None);
        painted?;
        Ok(self.marks.borrow_mut().drain(..).collect())
    }

    /// 同 [`Self::paint_range`]，但画到偏移在整张画布 `offset` 处的紧凑小画布上，避免空旷分段分配整窗画布。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_range_region(
        &self,
        root: NodeId,
        canvas: &mut Canvas,
        text: &mut TextPainter,
        shadows: Option<&mut ShadowCache>,
        origin: (f32, f32),
        offset: (i32, i32),
        full_size: (u32, u32),
        range: Range<usize>,
    ) -> Result<Vec<SplitMark>, RenderError> {
        self.split.replace(Some(range));
        self.order.set(0);
        self.marks.borrow_mut().clear();
        let painted = self.paint_region(root, canvas, text, shadows, origin, offset, full_size);
        self.split.replace(None);
        painted?;
        Ok(self.marks.borrow_mut().drain(..).collect())
    }

    /// 按分段画序预先统计每段（`0..=marks.len()`）实际会画到的整像素外接矩形（夹在 `full_size` 内）：
    /// 让局部重画直接按紧致包围盒开画布，免掉整窗零填充与整图 `crop` 像素扫描。
    pub(crate) fn segment_bounds(
        &self,
        root: NodeId,
        origin: (f32, f32),
        full_size: (u32, u32),
        marks: &[SplitMark],
    ) -> Result<Vec<Option<PixelBounds>>, RenderError> {
        let mut bounds = vec![None; marks.len() + 1];
        let mut order = 0usize;
        self.collect_segment_bounds(
            root,
            origin.0,
            origin.1,
            full_size,
            marks,
            &mut order,
            &mut bounds,
        )?;
        Ok(bounds)
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_segment_bounds(
        &self,
        node: NodeId,
        parent_x: f32,
        parent_y: f32,
        full_size: (u32, u32),
        marks: &[SplitMark],
        order: &mut usize,
        bounds: &mut [Option<PixelBounds>],
    ) -> Result<(), RenderError> {
        let animated = self.tree.get_node_context(node).is_some_and(|context| {
            context.animation.is_some()
                || context.placed.is_some()
                || matches!(&context.visual, super::Visual::Icon { icon, .. } if icon.is_dynamic())
        });
        if animated {
            *order += 1;
            return Ok(());
        }
        let opacity = self.tree.get_node_context(node).map_or(1.0, |context| {
            context
                .placed
                .map_or(context.opacity, |placed| placed.opacity)
        });
        if opacity <= 0.0 {
            return Ok(());
        }
        let current = *order;
        *order += 1;
        let layout = self.tree.layout(node)?;
        let x = parent_x + layout.location.x;
        let y = parent_y + layout.location.y;
        let w = layout.size.width;
        let h = layout.size.height;
        if let Some(reach) = self.reach(node) {
            let seg = marks.partition_point(|mark| mark.order < current);
            let is_group = self
                .tree
                .get_node_context(node)
                .is_some_and(|c| matches!(c.visual, super::Visual::Group));
            let (l, t, r, b) = if is_group {
                let ext = self.subtree_extent(node, parent_x, parent_y)?;
                (
                    (ext.left - reach).floor() as i32 - 2,
                    (ext.top - reach).floor() as i32 - 2,
                    (ext.right + reach).ceil() as i32 + 2,
                    (ext.bottom + reach).ceil() as i32 + 2,
                )
            } else {
                (
                    (x - reach).floor() as i32 - 2,
                    (y - reach).floor() as i32 - 2,
                    (x + w + reach).ceil() as i32 + 2,
                    (y + h + reach).ceil() as i32 + 2,
                )
            };
            let l = l.max(0);
            let t = t.max(0);
            let r = r.min(full_size.0 as i32);
            let b = b.min(full_size.1 as i32);
            if r > l && b > t {
                bounds[seg] = Some(match bounds[seg] {
                    Some((ol, ot, or, ob)) => (ol.min(l), ot.min(t), or.max(r), ob.max(b)),
                    None => (l, t, r, b),
                });
            }
        }
        for child in self.tree.children(node)? {
            self.collect_segment_bounds(child, x, y, full_size, marks, order, bounds)?;
        }
        Ok(())
    }

    /// 分段模式下进一个节点：取号，返回这个节点自己要不要画。不在分段模式时总是画。
    pub(super) fn take_order(&self) -> bool {
        let range = self.split.borrow().clone();
        match range {
            Some(range) => {
                let order = self.order.get();
                self.order.set(order + 1);
                range.contains(&order)
            }
            None => true,
        }
    }

    /// 分段模式下遇到动画节点或过渡中的节点：占一个号、记下来，整棵子树跳过。返回是否跳过了。
    pub(super) fn skip_animated(&self, node: NodeId, parent: (f32, f32)) -> bool {
        if self.split.borrow().is_none() {
            return false;
        }
        let animated = self.tree.get_node_context(node).is_some_and(|context| {
            context.animation.is_some()
                || context.placed.is_some()
                || matches!(&context.visual, super::Visual::Icon { icon, .. } if icon.is_dynamic())
        });
        if animated {
            let order = self.order.get();
            self.order.set(order + 1);
            self.marks.borrow_mut().push(SplitMark {
                node,
                order,
                parent,
            });
        }
        animated
    }

    /// 暂时退出分段模式跑 `f`（拿子节点当阴影形状时用），跑完恢复。
    pub(super) fn unsplit<T>(&self, f: impl FnOnce() -> T) -> T {
        let saved = self.split.replace(None);
        let order = self.order.get();
        let result = f();
        self.split.replace(saved);
        self.order.set(order);
        result
    }

    /// 动画节点能不能走局部重画：它的上级里没有动画节点、半透明容器、拿子节点当阴影形状的容器
    /// （这些上级的画面随它变），自己也不在过渡中。
    pub fn isolated(&self, node: NodeId) -> bool {
        self.isolated_ancestors(node)
            && self
                .tree
                .get_node_context(node)
                .is_some_and(|context| context.transition.is_none())
    }

    /// 上级里没有动画节点、半透明容器、拿子节点当阴影形状的容器：节点自己怎么动都不改变上级的画面。
    pub(crate) fn isolated_ancestors(&self, node: NodeId) -> bool {
        let mut current = self.tree.parent(node);
        while let Some(parent) = current {
            let Some(context) = self.tree.get_node_context(parent) else {
                return false;
            };
            let group_with_effects =
                matches!(context.visual, super::Visual::Group) && !context.effects.is_empty();
            if context.animation.is_some() || context.opacity < 1.0 || group_with_effects {
                return false;
            }
            current = self.tree.parent(parent);
        }
        true
    }

    /// `ancestor` 是不是 `node` 的上级（不含自己）。
    pub(crate) fn has_ancestor(&self, node: NodeId, ancestor: NodeId) -> bool {
        let mut current = self.tree.parent(node);
        while let Some(parent) = current {
            if parent == ancestor {
                return true;
            }
            current = self.tree.parent(parent);
        }
        false
    }

    /// 过渡节点能不能走脏矩形局部重画：本身是叶子节点（没有子节点会伸出盒子），
    /// 且所有上级里没有动画节点、半透明容器或拿子节点当阴影形状的容器。
    pub(crate) fn isolated_transition(&self, node: NodeId) -> bool {
        self.tree.child_count(node) == 0 && self.isolated_ancestors(node)
    }
}
