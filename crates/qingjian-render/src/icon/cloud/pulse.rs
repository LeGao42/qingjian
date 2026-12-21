//! 云联想微动效图标：与静态 `cloud` 共用同一轮廓，在停键等待 / 冷却时由下而上缓缓蓄满液态微光，
//! 请求在途时转为轻柔悬浮流光并伴随三颗微光点涟漪；减少动态效果时退回静止小云朵。

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use bamboo_slip::tiny_skia::{BlendMode, PathBuilder, Pixmap, Transform};
use bamboo_slip::{Canvas, Color, Icon};

use super::{STROKE_RATIO, cloud_outline_pixmap, cloud_shape};
use crate::frame::CloudStatus;

/// 自动联想蓄力云的静默缓冲（秒）：超过普通连续打字的按键间隔后才柔和显现，彻底消除快打闪动。
const QUIET_TYPING_GRACE: f32 = 0.32;

/// 动效帧间隔（60fps）。
const FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// 兜底最长动画时长，避免意外孤立帧持续耗电。
const MAX_FETCH_SECONDS: f32 = 15.0;

#[derive(Debug, Clone, Copy)]
pub(in crate::icon) struct CloudPulse {
    status: CloudStatus,
}

impl CloudPulse {
    pub(in crate::icon) fn new(status: CloudStatus) -> Self {
        Self { status }
    }

    fn draw_waiting(
        canvas: &mut Canvas,
        (x, y): (f32, f32),
        size: f32,
        color: Color,
        timing: (Instant, Duration, bool),
        now: Instant,
    ) {
        let (started, duration, manual) = timing;
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        let total = duration.as_secs_f32().max(0.05);
        // 快打静默缓冲：自动联想在真实停顿满 320ms 前完全保持隐形，避免连续打字间隙闪动
        let grace = if manual { 0.0 } else { QUIET_TYPING_GRACE };
        if elapsed <= grace {
            return;
        }
        let fade_span = if manual { 0.08 } else { 0.18 };
        let fade_in = smoothstep(((elapsed - grace) / fade_span).clamp(0.0, 1.0));
        if fade_in <= 0.005 {
            return;
        }
        let raw = (elapsed / total).clamp(0.0, 1.0);
        let progress = 0.78 * raw + 0.22 * smoothstep(raw);

        let stroke = (size * STROKE_RATIO).max(1.0);
        if progress > 0.01
            && let Some(liquid) =
                waiting_liquid_pixmap(size, stroke, color, progress, fade_in, elapsed)
        {
            canvas.draw_transformed(&liquid, Transform::from_translate(x, y), 1.0);
        }
        let outline_alpha = (0.38 + 0.56 * progress) * fade_in;
        if let Some(outline) = cloud_outline_pixmap(size, with_alpha(color, outline_alpha)) {
            canvas.draw_transformed(&outline, Transform::from_translate(x, y), 1.0);
        }
    }

    fn draw_fetching(
        canvas: &mut Canvas,
        (x, y): (f32, f32),
        size: f32,
        color: Color,
        started: Instant,
        from_waiting: bool,
        now: Instant,
    ) {
        let t = now.saturating_duration_since(started).as_secs_f32();
        let scale = (size / 13.0).max(0.5);
        // 从空闲直接进入请求态时做 180ms 柔和淡入，从已显现的蓄力云衔接时保持 1.0 不眨眼
        let cloud_in = if from_waiting {
            1.0
        } else {
            smoothstep((t / 0.18).clamp(0.0, 1.0))
        };
        if cloud_in <= 0.005 {
            return;
        }
        let breath = (t * 2.7).sin();
        let bob_y = -0.65 * scale * breath * cloud_in;
        let stroke = (size * STROKE_RATIO).max(1.0);

        if let Some(body) = fetching_body_pixmap(size, stroke, color, breath, t, cloud_in) {
            canvas.draw_transformed(&body, Transform::from_translate(x, y + bob_y), 1.0);
        }
        let outline_alpha = (0.86 + 0.14 * breath) * cloud_in;
        if let Some(outline) = cloud_outline_pixmap(size, with_alpha(color, outline_alpha)) {
            canvas.draw_transformed(&outline, Transform::from_translate(x, y + bob_y), 1.0);
        }
        draw_pearls(canvas, x, y, size, scale, color, t);
    }
}

impl Icon for CloudPulse {
    fn draw(&self, canvas: &mut Canvas, x: f32, y: f32, size: f32, color: Color) {
        let scale = (size / 13.0).max(0.5);
        match self.status {
            CloudStatus::Idle => {}
            CloudStatus::Waiting { .. } => {
                if let Some(outline) = cloud_outline_pixmap(size, with_alpha(color, 0.50)) {
                    canvas.blend_pixmap(x.round() as i32, y.round() as i32, &outline);
                }
            }
            CloudStatus::Fetching { .. } => {
                let stroke = (size * STROKE_RATIO).max(1.0);
                if let Some(body) = static_cloud_fill(size, stroke, with_alpha(color, 0.22)) {
                    canvas.blend_pixmap(x.round() as i32, y.round() as i32, &body);
                }
                if let Some(outline) = cloud_outline_pixmap(size, with_alpha(color, 0.86)) {
                    canvas.blend_pixmap(x.round() as i32, y.round() as i32, &outline);
                }
                let alphas = [0.42_f32, 0.72, 0.42];
                let dot_x0 = x + size + 3.0 * scale;
                let dot_step = 3.5 * scale;
                let dot_cy = y + 0.60 * size;
                let radius = 0.90 * scale;
                for (i, alpha) in alphas.into_iter().enumerate() {
                    if let Some(dot) = circle_path(dot_x0 + i as f32 * dot_step, dot_cy, radius) {
                        canvas.fill_path(&dot, with_alpha(color, alpha), BlendMode::SourceOver);
                    }
                }
            }
        }
    }

    fn draw_at(&self, canvas: &mut Canvas, x: f32, y: f32, size: f32, color: Color, now: Instant) {
        match self.status {
            CloudStatus::Idle => {}
            CloudStatus::Waiting {
                started,
                duration,
                manual,
            } => Self::draw_waiting(
                canvas,
                (x, y),
                size,
                color,
                (started, duration, manual),
                now,
            ),
            CloudStatus::Fetching {
                started,
                from_waiting,
            } => Self::draw_fetching(canvas, (x, y), size, color, started, from_waiting, now),
        }
    }

    fn is_dynamic(&self) -> bool {
        !self.status.is_idle()
    }

    fn next_frame(&self, now: Instant) -> Option<Duration> {
        match self.status {
            CloudStatus::Idle => None,
            CloudStatus::Waiting {
                started,
                duration,
                manual,
            } => {
                let elapsed = now.saturating_duration_since(started);
                let grace = if manual {
                    Duration::ZERO
                } else {
                    Duration::from_secs_f32(QUIET_TYPING_GRACE)
                };
                // 静默缓冲期内一次睡到显现点，快打时零多余动画帧
                if elapsed < grace {
                    return Some((grace - elapsed).max(FRAME_INTERVAL));
                }
                // 多留两帧余量确保 100% 满格状态画完，再静候 Worker 切换为 Fetching
                let limit = duration + Duration::from_millis(36);
                (elapsed < limit).then_some(FRAME_INTERVAL)
            }
            CloudStatus::Fetching { started, .. } => {
                let elapsed = now.saturating_duration_since(started).as_secs_f32();
                (elapsed < MAX_FETCH_SECONDS).then_some(FRAME_INTERVAL)
            }
        }
    }
}

/// 停键蓄力阶段：云朵内部自下而上缓升的半透明液态填充与微弱液面高光。
fn waiting_liquid_pixmap(
    size: f32,
    stroke: f32,
    color: Color,
    progress: f32,
    fade_in: f32,
    elapsed: f32,
) -> Option<Pixmap> {
    let side = size.ceil() as u32 + 1;
    let pixmap = Pixmap::new(side, side)?;
    let mut layer = Canvas::from_pixmap(pixmap);
    let inner = cloud_shape(size, stroke * 0.65)?;
    layer.fill_path(
        &inner,
        with_alpha(color, 0.42 * fade_in),
        BlendMode::SourceOver,
    );

    let y_bottom = 0.88 * size;
    let y_top = 0.20 * size;
    let y_level = y_bottom - (y_bottom - y_top) * progress;
    let wave_amp = if progress > 0.05 && progress < 0.96 {
        (size * 0.028).max(0.45)
    } else {
        0.0
    };
    let phase = elapsed * 7.5;

    // 挖去液面以上的部分，让液面带极细微的柔波
    if y_level > y_top - 1.0 {
        let mut cut = PathBuilder::new();
        cut.move_to(0.0, 0.0);
        cut.line_to(size + 1.0, 0.0);
        let right_y = y_level + wave_amp * (phase + 2.4).sin();
        cut.line_to(size + 1.0, right_y.max(0.0));
        let steps = 8;
        for step in (0..=steps).rev() {
            let u = step as f32 / steps as f32;
            let px = u * (size + 1.0);
            let py = (y_level + wave_amp * (u * 2.4 + phase).sin()).max(0.0);
            cut.line_to(px, py);
        }
        cut.close();
        if let Some(path) = cut.finish() {
            layer.fill_path(&path, Color::rgb(0, 0, 0), BlendMode::Clear);
        }
    }

    // 液面边缘一条极细的高光弧，增强小尺寸下的蓄力读数清晰度
    if progress > 0.06 && progress < 0.96 {
        let crest_h = (size * 0.075).max(1.1);
        let mut crest = PathBuilder::new();
        let steps = 8;
        for step in 0..=steps {
            let u = step as f32 / steps as f32;
            let px = u * (size + 1.0);
            let py = y_level + wave_amp * (u * 2.4 + phase).sin();
            if step == 0 {
                crest.move_to(px, py);
            } else {
                crest.line_to(px, py);
            }
        }
        for step in (0..=steps).rev() {
            let u = step as f32 / steps as f32;
            let px = u * (size + 1.0);
            let py = y_level + wave_amp * (u * 2.4 + phase).sin() + crest_h;
            crest.line_to(px, py);
        }
        crest.close();
        if let Some(path) = crest.finish() {
            layer.fill_path(
                &path,
                with_alpha(brighten(color, 0.48), 0.72 * fade_in),
                BlendMode::SourceAtop,
            );
        }
    }

    Some(layer.into_pixmap())
}

/// 请求在途阶段：柔和呼吸内核 + 斜向 22° 液态流光扫过云朵内部。
fn fetching_body_pixmap(
    size: f32,
    stroke: f32,
    color: Color,
    breath: f32,
    t: f32,
    cloud_in: f32,
) -> Option<Pixmap> {
    let side = size.ceil() as u32 + 1;
    let pixmap = Pixmap::new(side, side)?;
    let mut layer = Canvas::from_pixmap(pixmap);
    let inner = cloud_shape(size, stroke * 0.65)?;
    let base_alpha = (0.24 + 0.08 * breath) * cloud_in;
    layer.fill_path(&inner, with_alpha(color, base_alpha), BlendMode::SourceOver);

    let sweep = smoothstep((t / 1.15).fract());
    let cx = (-0.38 + 1.76 * sweep) * size;
    let hw = 0.22 * size;
    let slant = 0.24 * size;
    let mut band = PathBuilder::new();
    band.move_to(cx - hw + slant, 0.0);
    band.line_to(cx + hw + slant, 0.0);
    band.line_to(cx + hw - slant, size);
    band.line_to(cx - hw - slant, size);
    band.close();
    if let Some(path) = band.finish() {
        layer.fill_path(
            &path,
            with_alpha(brighten(color, 0.58), 0.50 * cloud_in),
            BlendMode::SourceAtop,
        );
    }
    Some(layer.into_pixmap())
}

fn static_cloud_fill(size: f32, stroke: f32, color: Color) -> Option<Pixmap> {
    let side = size.ceil() as u32 + 1;
    let pixmap = Pixmap::new(side, side)?;
    let mut layer = Canvas::from_pixmap(pixmap);
    let inner = cloud_shape(size, stroke * 0.65)?;
    layer.fill_path(&inner, color, BlendMode::SourceOver);
    Some(layer.into_pixmap())
}

/// 云朵右侧三颗微光点：依次舒展并做柔和波浪起伏。
fn draw_pearls(canvas: &mut Canvas, x: f32, y: f32, size: f32, scale: f32, color: Color, t: f32) {
    let dot_x0 = x + size + 3.0 * scale;
    let dot_step = 3.5 * scale;
    let dot_cy = y + 0.60 * size;
    let base_r = 0.92 * scale;
    for i in 0..3 {
        let unfurl = smoothstep(((t - i as f32 * 0.045) / 0.14).clamp(0.0, 1.0));
        if unfurl <= 0.01 {
            continue;
        }
        let phase = ((t - i as f32 * 0.16) / 1.05).rem_euclid(1.0);
        let wave = 0.5 - 0.5 * (phase * TAU).cos();
        let radius = base_r * (0.82 + 0.28 * wave);
        let dy = -1.25 * scale * wave;
        let alpha = (0.26 + 0.68 * wave) * unfurl;
        if let Some(dot) = circle_path(dot_x0 + i as f32 * dot_step, dot_cy + dy, radius) {
            canvas.fill_path(&dot, with_alpha(color, alpha), BlendMode::SourceOver);
        }
    }
}

fn circle_path(cx: f32, cy: f32, radius: f32) -> Option<bamboo_slip::tiny_skia::Path> {
    let mut path = PathBuilder::new();
    path.push_circle(cx, cy, radius.max(0.3));
    path.finish()
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn with_alpha(color: Color, factor: f32) -> Color {
    let a = (f32::from(color.a) * factor.clamp(0.0, 1.0))
        .round()
        .clamp(0.0, 255.0) as u8;
    Color { a, ..color }
}

fn brighten(color: Color, amount: f32) -> Color {
    let lift = |c: u8| {
        (f32::from(c) + (255.0 - f32::from(c)) * amount.clamp(0.0, 1.0))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color {
        r: lift(color.r),
        g: lift(color.g),
        b: lift(color.b),
        a: color.a,
    }
}
