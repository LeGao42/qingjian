//! 输入框的点击与拖选命中：按各排版单位布局后的矩形，把根坐标 `(x, y)` 换算成正文里的字节下标。

use super::FlowTarget;
use crate::ui::Key;

type Rect = (f32, f32, f32, f32);

/// 输入框一帧里所有可命中的单位与行尾（存的是 [`Key`]，命中时向交互层查最新布局矩形）。
pub(super) struct HitMap {
    tokens: Vec<(Key, Vec<usize>)>,

    lines: Vec<(Key, usize)>,

    end: usize,

    multiline: bool,
}

impl HitMap {
    pub(super) fn new(end: usize, multiline: bool) -> Self {
        Self {
            tokens: Vec::new(),
            lines: Vec::new(),
            end,
            multiline,
        }
    }

    pub(super) fn push_token(&mut self, key: Key, bounds: Vec<usize>) {
        self.tokens.push((key, bounds));
    }

    pub(super) fn push_line(&mut self, key: Key, end: usize) {
        self.lines.push((key, end));
    }

    /// 把根坐标 `(x, y)` 换算成正文里的字节下标；拖到框外时夹到当前视觉行的两头（多行拖到最后一行下方夹到末尾）。
    pub(super) fn resolve(&self, x: f32, y: f32, rects: &dyn Fn(Key) -> Option<Rect>) -> usize {
        let mut located_tokens: Vec<(Rect, &[usize])> = self
            .tokens
            .iter()
            .filter_map(|(key, bounds)| rects(*key).map(|rect| (rect, bounds.as_slice())))
            .collect();
        if located_tokens.is_empty() {
            return self.resolve_empty_lines(y, rects);
        }
        if self.multiline {
            // 落到所有行下面时直接夹到正文末尾
            let bottom = located_tokens
                .iter()
                .map(|((_, ty, _, th), _)| ty + th)
                .fold(f32::NEG_INFINITY, f32::max);
            if y > bottom {
                return self.end;
            }
            // 先找包含 y 或离 y 最近的视觉排（按垂直距离选）
            let closest = located_tokens
                .iter()
                .map(|((_, ty, _, th), _)| vertical_distance(y, *ty, *th))
                .fold(f32::INFINITY, f32::min);
            // 也检查有没有空行比所有文字排更靠近 y
            if let Some((line_dist, line_end)) = self.closest_line(y, rects)
                && line_dist + 0.5 < closest
            {
                return line_end;
            }
            // 只留这一视觉排上的单位（同一排顶底有重叠）
            let anchor = located_tokens
                .iter()
                .min_by(|((_, ay, _, ah), _), ((_, by, _, bh), _)| {
                    vertical_distance(y, *ay, *ah).total_cmp(&vertical_distance(y, *by, *bh))
                })
                .map(|((_, ty, _, th), _)| (*ty, *ty + *th));
            if let Some((top, bot)) = anchor {
                let mid = (top + bot) / 2.0;
                located_tokens.retain(|((_, ty, _, th), _)| *ty <= mid && mid <= ty + th);
            }
        }
        located_tokens.sort_by(|((ax, ..), _), ((bx, ..), _)| ax.total_cmp(bx));
        let Some(&((first_x, ..), first_bounds)) = located_tokens.first() else {
            return self.end;
        };
        if x <= first_x {
            return first_bounds[0];
        }
        for ((tx, _, tw, _), bounds) in &located_tokens {
            if x <= tx + tw {
                let fraction = if *tw > 0.0 { (x - tx) / tw } else { 0.0 };
                return FlowTarget::caret_at(bounds, fraction);
            }
        }
        located_tokens
            .last()
            .and_then(|(_, bounds)| bounds.last().copied())
            .unwrap_or(self.end)
    }

    fn resolve_empty_lines(&self, y: f32, rects: &dyn Fn(Key) -> Option<Rect>) -> usize {
        self.closest_line(y, rects).map_or(self.end, |(_, end)| end)
    }

    fn closest_line(&self, y: f32, rects: &dyn Fn(Key) -> Option<Rect>) -> Option<(f32, usize)> {
        self.lines
            .iter()
            .filter_map(|(key, end)| {
                let (_, ly, _, lh) = rects(*key)?;
                Some((vertical_distance(y, ly, lh), *end))
            })
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
    }
}

fn vertical_distance(y: f32, top: f32, height: f32) -> f32 {
    if y < top {
        top - y
    } else if y > top + height {
        y - (top + height)
    } else {
        0.0
    }
}
