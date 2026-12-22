//! 渲染结果：位图加内容区（阴影边之外的那块）的位置。

use bamboo_slip::{Painted, Pixmap};

use super::{HitRegion, HitTarget, PreeditHit, VisibleOverhang};
use crate::{MaterialBacking, MaterialSurface};

/// 不透明度低于它（约 5%）的投影外圈在浅色底上也几乎看不出，避让时不算。
const VISIBLE_ALPHA: u8 = 12;

pub struct Rendered {
    /// 预乘 RGBA 位图，含阴影边。
    pub pixmap: Pixmap,

    /// 内容区左上角在位图里的像素坐标。
    pub content_x: u32,

    pub content_y: u32,

    /// 内容区像素宽高（窗口该有的大小）。
    pub content_width: u32,

    pub content_height: u32,

    /// 渲染用的倍数，壳把像素换回点用。
    pub scale: f32,

    /// 还有动画在播：隔这么久调 [`crate::Renderer::tick`] 要下一帧；`None` 表示画完了，不用再要。
    pub next_frame: Option<std::time::Duration>,

    /// 候选窗口里可点的区域，译词在前（先命中）；状态条为空，它按 [`crate::RenderedStatus::cell_edges`] 分格。
    pub hits: Vec<HitRegion>,

    /// 壳要在内容区底下垫的系统材质；`None` 是不透明窗口，阴影也在位图里。
    pub material: Option<MaterialBacking>,

    /// 壳在系统材质层上代画的底层着色与边框（启用 [`super::Renderer::set_host_material_surface`] 时有值）。
    pub material_surface: Option<MaterialSurface>,

    /// 拼音行上各字之间的位置，点拼音行挪光标用；这一帧没画拼音行时为 `None`。
    pub preedit: Option<PreeditHit>,
}

impl Rendered {
    pub(crate) fn new(painted: Painted, hits: Vec<HitRegion>) -> Self {
        Self {
            pixmap: painted.pixmap,
            content_x: painted.content_x,
            content_y: painted.content_y,
            content_width: painted.content_width,
            content_height: painted.content_height,
            scale: painted.scale,
            next_frame: painted.next_frame,
            hits,
            material: None,
            material_surface: None,
            preedit: None,
        }
    }

    pub(crate) fn with_preedit(self, preedit: Option<PreeditHit>) -> Self {
        Self { preedit, ..self }
    }

    pub(crate) fn with_material(self, material: Option<MaterialBacking>) -> Self {
        Self { material, ..self }
    }

    pub(crate) fn with_material_surface(self, material_surface: Option<MaterialSurface>) -> Self {
        Self {
            material_surface,
            ..self
        }
    }

    /// 内容区里一点（点，左上为原点）点中了什么。
    pub fn hit_at(&self, x: f32, y: f32) -> Option<HitTarget> {
        let (x, y) = (x * self.scale, y * self.scale);
        self.hits
            .iter()
            .find(|region| region.contains(x, y))
            .map(|region| region.target)
    }

    /// 候选最上沿在位图里的像素纵坐标；没有候选时是位图高。候选条的壳以它为界：上面的拼音行钉住，下面的候选随滚动。
    pub fn candidates_top(&self) -> u32 {
        let top = self
            .hits
            .iter()
            .filter(|region| matches!(region.target, HitTarget::Candidate(_)))
            .map(|region| region.y)
            .fold(f32::INFINITY, f32::min);
        if top.is_finite() {
            self.content_y + top.max(0.0) as u32
        } else {
            self.pixmap.height()
        }
    }

    /// 位图在内容区四边伸出去、看得见的像素数（投影外圈淡到看不出的那截不算）。
    /// 壳把窗口贴在输入行上下并夹进屏幕工作区时按它避让：只让开看得见的投影与外探装饰，
    /// 不按模糊半径的理论范围空出一大段。
    pub fn visible_overhang(&self) -> VisibleOverhang {
        let (width, height) = (self.pixmap.width() as usize, self.pixmap.height() as usize);
        if width == 0 || height == 0 {
            return VisibleOverhang::default();
        }
        let data = self.pixmap.data();
        let row_visible = |row: usize| {
            data[row * width * 4..(row + 1) * width * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] >= VISIBLE_ALPHA)
        };
        let top_edge = (self.content_y as usize).min(height);
        let bottom_edge = (top_edge + self.content_height as usize).min(height);
        let left_edge = (self.content_x as usize).min(width);
        let right_edge = (left_edge + self.content_width as usize).min(width);

        let first_top = (0..top_edge).find(|&row| row_visible(row));
        let top = first_top.map_or(0, |row| top_edge - row);
        let last_bottom = (bottom_edge..height).rev().find(|&row| row_visible(row));
        let bottom = last_bottom.map_or(0, |row| row + 1 - bottom_edge);

        // 水平扫描只看有可见像素的纵向区间，跳过上下全透明留边
        let scan_top = first_top.unwrap_or(top_edge);
        let scan_bottom = last_bottom.map_or(bottom_edge, |row| row + 1);
        let col_visible = |col: usize| {
            (scan_top..scan_bottom).any(|row| data[(row * width + col) * 4 + 3] >= VISIBLE_ALPHA)
        };
        let left = (0..left_edge)
            .find(|&col| col_visible(col))
            .map_or(0, |col| left_edge - col);
        let right = (right_edge..width)
            .rev()
            .find(|&col| col_visible(col))
            .map_or(0, |col| col + 1 - right_edge);

        VisibleOverhang {
            left: left as u32,
            top: top as u32,
            right: right as u32,
            bottom: bottom as u32,
        }
    }

    /// 内容区宽高换回点。
    pub fn content_size_points(&self) -> (f32, f32) {
        (
            self.content_width as f32 / self.scale,
            self.content_height as f32 / self.scale,
        )
    }
}
