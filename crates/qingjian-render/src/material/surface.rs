//! 材质窗口根节点的着色与描边（边框宽度为点）：由壳在系统材质层上绘制后，候选位图只留透明前景，扩缩变形时不出现接缝。

use bamboo_slip::Color;

use super::MaterialTint;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaterialSurface {
    pub tint: Option<MaterialTint>,

    /// 边框宽度（点）与颜色。
    pub border: Option<(f32, Color)>,
}

impl MaterialSurface {
    pub fn is_empty(&self) -> bool {
        self.tint.is_none() && self.border.is_none()
    }
}
