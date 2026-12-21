//! 跨场景的图片填充缓存：使用方每帧重建场景树（换候选、挪高亮），同一张图按同样的参数画在同一位置、同样大小的框里时，
//! 直接拿上一棵树画好的位图，不再逐像素重新采样。舞台在两棵树之间转交，只留最近两次出帧用到的。
//!
//! 键里持有图片本身（按同一份比较）：缓存在时那份图不会释放，换了主题、新图碰巧分到同一地址也不会认错。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use tiny_skia::Pixmap;

use super::{BoxPaint, Fill, NineSlice, Visual};
use crate::svg_image::SvgImage;

/// 一块画好的图片填充框：只含位图（画时仅依赖小数对齐与宽高，不依赖整数坐标或画布总尺寸）。
#[derive(Clone)]
pub(super) struct MemoImage {
    pub(super) pixmap: Arc<Pixmap>,
}

/// 进缓存的最低渐变盒面积（像素²）：只缓存大面积背景 / 装饰渐变，小高亮条不占缓存名额。
const LINEAR_MEMO_MIN_AREA: f32 = 8192.0;

/// 图片或大面积渐变框的来源标识。
#[derive(Clone)]
enum Source {
    Pixmap(Arc<Pixmap>),

    Svg(Arc<SvgImage>),

    /// 线性 / 径向渐变（参数编码在 `ImageKey::params` 里）。
    Gradient(u8),
}

impl Source {
    fn tag_and_address(&self) -> (u8, usize) {
        match self {
            Self::Pixmap(pixmap) => (0, Arc::as_ptr(pixmap) as usize),
            Self::Svg(image) => (1, Arc::as_ptr(image) as usize),
            Self::Gradient(kind) => (2, usize::from(*kind)),
        }
    }
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Pixmap(a), Self::Pixmap(b)) => Arc::ptr_eq(a, b),
            (Self::Svg(a), Self::Svg(b)) => Arc::ptr_eq(a, b),
            (Self::Gradient(a), Self::Gradient(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Source {}

impl Hash for Source {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tag_and_address().hash(state);
    }
}

/// 什么样的图片框：图片本身、填充参数、边框与圆角、相对整像素网格的小数对齐与自身宽高。
/// 不含整数坐标与整张画布尺寸：窗口宽高变化或元素平移整像素时仍可 100% 跨帧复用。
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct ImageKey {
    image: Source,

    params: Vec<u32>,

    subpixel_rect: [u32; 4],
}

impl ImageKey {
    /// 图片填充或大面积渐变填充的框才有键；其余画面画起来便宜，不进缓存。
    pub(super) fn of(visual: &Visual, rect: (f32, f32, f32, f32)) -> Option<Self> {
        let Visual::Box(BoxPaint {
            fill: Some(fill),
            border,
            radius,
        }) = visual
        else {
            return None;
        };
        let mut params = Vec::new();
        let image = match fill {
            Fill::Image {
                pixmap,
                slice,
                pixels_per_px,
            } => {
                params.push(pixels_per_px.to_bits());
                params.push(radius.to_bits());
                if let Some(NineSlice { edges, repeat }) = slice {
                    params.extend(edges.iter().map(|edge| edge.to_bits()));
                    params.push(*repeat as u32);
                }
                Source::Pixmap(Arc::clone(pixmap))
            }
            Fill::Svg {
                image,
                slice,
                px_per_unit,
            } => {
                params.push(px_per_unit.to_bits());
                params.push(radius.to_bits());
                if let Some(NineSlice { edges, repeat }) = slice {
                    params.extend(edges.iter().map(|edge| edge.to_bits()));
                    params.push(*repeat as u32);
                }
                Source::Svg(Arc::clone(image))
            }
            Fill::Linear { angle, stops } if rect.2 * rect.3 >= LINEAR_MEMO_MIN_AREA => {
                params.push(radius.to_bits());
                params.push(angle.to_bits());
                for (color, pos) in stops {
                    params.push(u32::from_be_bytes([color.r, color.g, color.b, color.a]));
                    params.push(pos.to_bits());
                }
                Source::Gradient(0)
            }
            Fill::Radial { center, stops } if rect.2 * rect.3 >= LINEAR_MEMO_MIN_AREA => {
                params.push(radius.to_bits());
                params.push(center[0].to_bits());
                params.push(center[1].to_bits());
                for (color, pos) in stops {
                    params.push(u32::from_be_bytes([color.r, color.g, color.b, color.a]));
                    params.push(pos.to_bits());
                }
                Source::Gradient(1)
            }
            _ => return None,
        };
        if let Some((width, color)) = border {
            params.push(width.to_bits());
            params.push(u32::from_be_bytes([color.r, color.g, color.b, color.a]));
        }
        let fx = (rect.0 - rect.0.floor()) + 0.0;
        let fy = (rect.1 - rect.1.floor()) + 0.0;
        Some(Self {
            image,
            params,
            subpixel_rect: [
                fx.to_bits(),
                fy.to_bits(),
                rect.2.to_bits(),
                rect.3.to_bits(),
            ],
        })
    }
}

#[derive(Default)]
pub(crate) struct ImageMemo {
    /// 画好的框与最后一次用到时的出帧序号。
    entries: HashMap<ImageKey, (MemoImage, u64)>,

    /// 出帧序号，每转交给新的一棵树加一。
    generation: u64,
}

impl ImageMemo {
    /// 交给新的一棵树前调：上一次出帧也没用到的丢掉。
    pub(crate) fn advance(&mut self) {
        self.generation += 1;
        let keep_from = self.generation.saturating_sub(1);
        self.entries.retain(|_, (_, used)| *used >= keep_from);
    }

    pub(super) fn get(&mut self, key: &ImageKey) -> Option<MemoImage> {
        let generation = self.generation;
        self.entries.get_mut(key).map(|(image, used)| {
            *used = generation;
            image.clone()
        })
    }

    pub(super) fn put(&mut self, key: ImageKey, image: MemoImage) {
        self.entries.insert(key, (image, self.generation));
    }
}
