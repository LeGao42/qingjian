//! 画一个节点自己的画面（不含子节点）；阴影取形状时盒子可以外扩 / 内缩。

use std::time::Instant;

use super::draw_box;
use crate::canvas::Canvas;
use crate::scene::{BoxPaint, Visual};
use crate::text::TextPainter;

/// `rect` 是节点盒子（像素，画布坐标）。
pub(in crate::scene) fn draw_visual(
    canvas: &mut Canvas,
    text: &mut TextPainter,
    visual: &Visual,
    rect: (f32, f32, f32, f32),
    paint_time: Option<Instant>,
) {
    let (x, y, width, height) = rect;
    match visual {
        Visual::Box(paint) => draw_box(canvas, rect, paint),
        Visual::Text {
            text: content,
            style,
        } => {
            // 量出来的宽就是最长那行，原样再折一次可能因舍入多折一行，放宽半个像素
            let wrap = style.wrap.then_some(width + 0.5);
            let content = if style.truncate && !style.wrap {
                text.fit(content, style, width)
            } else {
                content.as_str().into()
            };
            text.draw_within(canvas, &content, style, (x, y), wrap);
        }
        Visual::RichText {
            text: content,
            style,
            spans,
        } => {
            let wrap = style.wrap.then_some(width + 0.5);
            text.draw_colored(canvas, content, style, (x, y), wrap, spans);
        }
        Visual::UnderlinedText {
            text: content,
            style,
            underlines,
        } => {
            let wrap = style.wrap.then_some(width + 0.5);
            let shown = if style.truncate && !style.wrap {
                text.fit(content, style, width)
            } else {
                content.as_str().into()
            };
            text.draw_within(canvas, &shown, style, (x, y), wrap);
            if !style.wrap && !underlines.is_empty() {
                if shown.as_ref() == content.as_str() {
                    text.draw_underlines(canvas, &shown, style, (x, y), underlines);
                } else {
                    let same = content
                        .bytes()
                        .zip(shown.bytes())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let kept: Vec<_> = underlines
                        .iter()
                        .filter(|(r, _)| r.end <= same && shown.is_char_boundary(r.end))
                        .cloned()
                        .collect();
                    text.draw_underlines(canvas, &shown, style, (x, y), &kept);
                }
            }
        }
        Visual::Icon { icon, size, color } => {
            let top = y + (height - size) / 2.0;
            match paint_time {
                Some(now) => icon.draw_at(canvas, x, top, *size, *color, now),
                None => icon.draw(canvas, x, top, *size, *color),
            }
        }
        Visual::Group => {}
    }
}

/// 阴影用的形状：盒子按 `spread` 外扩（负数内缩），圆角随之变；别的画面不管 `spread`。
pub(in crate::scene) fn draw_shape(
    canvas: &mut Canvas,
    text: &mut TextPainter,
    visual: &Visual,
    rect: (f32, f32, f32, f32),
    spread: f32,
) {
    let Visual::Box(paint) = visual else {
        return draw_visual(canvas, text, visual, rect, None);
    };
    let (x, y, width, height) = rect;
    let grown = (
        x - spread,
        y - spread,
        (width + spread * 2.0).max(0.0),
        (height + spread * 2.0).max(0.0),
    );
    let paint = BoxPaint {
        radius: if paint.radius > 0.0 {
            (paint.radius + spread).max(0.0)
        } else {
            0.0
        },
        ..paint.clone()
    };
    draw_box(canvas, grown, &paint);
}
