//! 单次组句会话内的弹性滞回锁宽：小幅字宽波动（打字微调、翻页）保持稳态防抖，
//! 长句删除或部分选词使内容明显变短时立刻放开回缩，避免贴屏右缘时左右晃动或右侧留出大段空当。

use crate::LayoutMode;

use super::WidthConstraint;

/// 横排候选窗的保底内容宽度（点）：兼顾常见 5 个单字候选与紧凑观感，避免短词右侧留白过多。
pub const HORIZONTAL_MIN_WIDTH: f64 = 280.0;

/// 竖排候选窗的保底内容宽度（点）。
pub const VERTICAL_MIN_WIDTH: f64 = 220.0;

/// 超出保底宽度后的向上分档步长（点）：吸收常见 1–2 字宽度波动。
pub const WIDTH_STEP: f64 = 24.0;

/// 触发回缩前的最大宽容差（点）：回落不超过 1.5 档时维持原宽防抖，超出则立即回缩。
pub const SHRINK_SLACK: f64 = 36.0;

#[derive(Debug, Default, Clone, Copy)]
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
            return WidthConstraint::default();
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
