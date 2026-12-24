//! 显示器工作区与缩放查询，以及按光标所在显示器摆窗口；Server 与 TSF DLL 共用。
//! DLL 跑在宿主应用的 DPI 上下文里，屏幕坐标与 DPI 都按宿主那一套来。

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITOR_FROM_FLAGS,
    MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

use crate::placement::{Overhang, Placed, VERTICAL_JUMP_RESET, VerticalSide, place};

/// 光标行与候选窗、符号面板之间的间隙（逻辑像素，按 DPI 放大）。
const CARET_GAP: f64 = 2.0;

/// `point` 所在（最近）显示器的工作区。
pub fn work_area_near(point: POINT) -> RECT {
    work_area(point, MONITOR_DEFAULTTONEAREST)
}

/// 主显示器的工作区。
pub fn primary_work_area() -> RECT {
    work_area(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
}

/// 拿不到时给个大范围，至少别把窗口夹没。
fn work_area(point: POINT, flags: MONITOR_FROM_FLAGS) -> RECT {
    let mut info = MONITORINFO {
        cbSize: core::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let found = unsafe {
        let monitor = MonitorFromPoint(point, flags);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    };
    if found {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: i32::MAX,
            bottom: i32::MAX,
        }
    }
}

/// `point` 所在（最近）显示器的有效 DPI；取不到为 `None`。
pub fn dpi_near(point: POINT) -> Option<u32> {
    let (mut x, mut y) = (0, 0);
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).ok()?;
    }
    Some(x.max(96))
}

/// 解除上下边锁定的光标纵向跳跃阈值（按 DPI 换算成物理像素）。
pub fn jump_threshold(dpi: u32) -> f64 {
    VERTICAL_JUMP_RESET * scale(dpi)
}

/// 把内容区 `content` 大的窗口贴着光标行 `caret` 放，连同四边看得见的投影与装饰（`overhang`）尽量夹在光标所在显示器的工作区里。
/// 让开投影才不会罩在输入行刚打的字上（微信聊天框实测）；`preferred` 是上下边锁定给的优先侧。
pub fn place_beside_caret(
    caret: RECT,
    content: (i32, i32),
    overhang: Overhang,
    dpi: u32,
    preferred: Option<VerticalSide>,
) -> Placed {
    let work = work_area_near(POINT {
        x: caret.left,
        y: caret.top,
    });
    place(
        (content.0.into(), content.1.into()),
        caret.into(),
        work.into(),
        (CARET_GAP * scale(dpi)).round(),
        overhang,
        preferred,
    )
}

fn scale(dpi: u32) -> f64 {
    f64::from(dpi.max(96)) / 96.0
}
