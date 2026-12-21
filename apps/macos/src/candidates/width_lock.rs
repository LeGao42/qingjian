//! 单次组句会话内的弹性滞回锁宽：小幅字宽波动（打字微调、翻页）保持稳态防抖，
//! 长句删除或部分选词使内容明显变短时立刻放开回缩，配合液态变形动画平滑收拢，避免右侧出现大段空当。

use qingjian_platform::LayoutMode;

/// 横排候选窗的保底内容宽度（点）：兼顾常见 5 个单字候选与紧凑观感，避免短词右侧留白过多。
const HORIZONTAL_MIN_WIDTH: f64 = 280.0;

/// 竖排候选窗的保底内容宽度（点）。
const VERTICAL_MIN_WIDTH: f64 = 220.0;

/// 超出保底宽度后的向上分档步长（点）：吸收常见 1–2 字宽度波动。
const WIDTH_STEP: f64 = 24.0;

/// 触发回缩前的最大宽容差（点）：回落不超过 1.5 档时维持原宽防抖，超出则立即回缩。
const SHRINK_SLACK: f64 = 36.0;

/// 交给渲染器的本帧宽度约束参数（均为点）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WidthConstraint {
    /// 保底最小宽度；`None` 表示不约束（符号面板 / 矩阵）。
    pub min_width: Option<f32>,

    /// 超出保底后的步进分档。
    pub step: Option<f32>,

    /// 当前保持的宽度（传给渲染器做滞回判断）。
    pub hold: Option<f32>,

    /// 触发回缩前的滞回宽容差。
    pub shrink_slack: f32,
}

#[derive(Debug, Default)]
pub struct WidthLock {
    /// 当前锁定的排布；`None` 表示会话未开始或已重置。
    mode: Option<LayoutMode>,

    /// 上一帧稳定下来的内容宽度（点）；允许扩宽，也允许在超出滞回阈值后回缩。
    held: f64,
}

impl WidthLock {
    /// 清空本段会话记下的宽度（窗口收起、换主题、换字体、切进面板或矩阵时调）。
    pub fn reset(&mut self) {
        self.mode = None;
        self.held = 0.0;
    }

    /// 计算本帧应交给渲染器的弹性滞回宽度约束；符号面板与横排矩阵不约束并顺手重置。
    pub fn constraint(&mut self, layout: LayoutMode, matrix: bool, panel: bool) -> WidthConstraint {
        if panel || matrix {
            self.reset();
            return WidthConstraint {
                min_width: None,
                step: None,
                hold: None,
                shrink_slack: 0.0,
            };
        }
        let base = base_min_width(layout);
        if self.mode != Some(layout) {
            self.mode = Some(layout);
            self.held = base;
        }
        WidthConstraint {
            min_width: Some(base as f32),
            step: Some(WIDTH_STEP as f32),
            hold: Some(self.held as f32),
            shrink_slack: SHRINK_SLACK as f32,
        }
    }

    /// 记下这一帧实际排版出的内容宽度（点）：扩宽与触发回缩后的新宽度都会同步跟进。
    pub fn observe(&mut self, width: f64) {
        if let Some(mode) = self.mode
            && width.is_finite()
            && width > 0.0
        {
            self.held = width.max(base_min_width(mode));
        }
    }
}

fn base_min_width(layout: LayoutMode) -> f64 {
    match layout {
        LayoutMode::Horizontal => HORIZONTAL_MIN_WIDTH,
        LayoutMode::Vertical => VERTICAL_MIN_WIDTH,
    }
}

#[cfg(test)]
mod tests {
    use qingjian_platform::LayoutMode;

    use super::{HORIZONTAL_MIN_WIDTH, SHRINK_SLACK, VERTICAL_MIN_WIDTH, WIDTH_STEP, WidthLock};

    #[test]
    fn tracks_both_growth_and_shrink_and_resets_on_hide() {
        let mut lock = WidthLock::default();

        let first = lock.constraint(LayoutMode::Horizontal, false, false);
        assert_eq!(first.min_width, Some(HORIZONTAL_MIN_WIDTH as f32));
        assert_eq!(first.step, Some(WIDTH_STEP as f32));
        assert_eq!(first.hold, Some(HORIZONTAL_MIN_WIDTH as f32));
        assert_eq!(first.shrink_slack, SHRINK_SLACK as f32);

        // 长句扩宽
        lock.observe(568.0);
        assert_eq!(
            lock.constraint(LayoutMode::Horizontal, false, false).hold,
            Some(568.0)
        );

        // 删除长句后渲染器放开回缩到 328：锁随之更新为 328，不再死抱 568
        lock.observe(328.0);
        assert_eq!(
            lock.constraint(LayoutMode::Horizontal, false, false).hold,
            Some(328.0)
        );

        // 低于保底时钳回保底宽度
        lock.observe(200.0);
        assert_eq!(
            lock.constraint(LayoutMode::Horizontal, false, false).hold,
            Some(HORIZONTAL_MIN_WIDTH as f32)
        );

        lock.reset();
        assert_eq!(
            lock.constraint(LayoutMode::Horizontal, false, false).hold,
            Some(HORIZONTAL_MIN_WIDTH as f32)
        );
    }

    #[test]
    fn resets_when_switching_layout_or_entering_matrix_or_panel() {
        let mut lock = WidthLock::default();
        lock.constraint(LayoutMode::Horizontal, false, false);
        lock.observe(448.0);

        let vert = lock.constraint(LayoutMode::Vertical, false, false);
        assert_eq!(vert.min_width, Some(VERTICAL_MIN_WIDTH as f32));
        assert_eq!(vert.hold, Some(VERTICAL_MIN_WIDTH as f32));

        let matrix = lock.constraint(LayoutMode::Horizontal, true, false);
        assert_eq!(matrix.min_width, None);
        assert_eq!(matrix.hold, None);

        let panel = lock.constraint(LayoutMode::Horizontal, false, true);
        assert_eq!(panel.min_width, None);
        assert_eq!(panel.hold, None);
    }
}
