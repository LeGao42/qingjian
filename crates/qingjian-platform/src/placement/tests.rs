use crate::LayoutMode;

use super::{
    HORIZONTAL_MIN_WIDTH, Overhang, Rect, SHRINK_SLACK, VERTICAL_JUMP_RESET, VERTICAL_MIN_WIDTH,
    VerticalLock, VerticalSide, WIDTH_STEP, WidthLock, place,
};

const WORK: Rect = Rect::new(0.0, 0.0, 1440.0, 860.0);

#[test]
fn places_below_by_default_and_flips_above_near_bottom() {
    let high = Rect::from_xywh(300.0, 340.0, 2.0, 20.0);
    let below = place((220.0, 200.0), high, WORK, 4.0, Overhang::ZERO, None);
    assert_eq!(below.x, 300.0);
    assert_eq!(below.y, 364.0);
    assert!(!below.above);
    assert_eq!(below.side, Some(VerticalSide::Below));

    let low = Rect::from_xywh(300.0, 740.0, 2.0, 20.0);
    let above = place((220.0, 200.0), low, WORK, 4.0, Overhang::ZERO, None);
    assert_eq!(above.x, 300.0);
    assert_eq!(above.y, 536.0);
    assert!(above.above);
    assert_eq!(above.side, Some(VerticalSide::Above));
}

#[test]
fn respects_four_sided_overhang_for_caret_and_screen_edges() {
    // 顶部立绘向上探出 115：摆在光标下方时内容区再下移 115，避免立绘盖住输入行
    let top_mascot = Overhang::new(20.0, 115.0, 20.0, 12.0);
    let anchor = Rect::from_xywh(400.0, 200.0, 2.0, 20.0);
    let below = place((440.0, 90.0), anchor, WORK, 4.0, top_mascot, None);
    assert_eq!(below.y, 220.0 + 4.0 + 115.0);
    assert!(!below.above);

    // 左侧立绘向左探出 95：在屏幕左缘起手打字时把内容区右推，保证立绘不被屏幕左缘裁切
    let left_mascot = Overhang::new(95.0, 12.0, 16.0, 10.0);
    let near_left = Rect::from_xywh(16.0, 200.0, 2.0, 20.0);
    let shifted_right = place((220.0, 200.0), near_left, WORK, 4.0, left_mascot, None);
    assert_eq!(shifted_right.x, 95.0);

    // 右侧立绘向右探出 117：贴右缘时连同右侧立绘一起收进工作区
    let right_mascot = Overhang::new(0.0, 10.0, 117.0, 10.0);
    let near_right = Rect::from_xywh(1350.0, 200.0, 2.0, 20.0);
    let shifted_left = place((220.0, 200.0), near_right, WORK, 4.0, right_mascot, None);
    assert_eq!(shifted_left.x, 1440.0 - 220.0 - 117.0);

    // 顶部立绘翻到光标上方时，若顶边被 work.top 顶住但下方够放，优先留在下方
    let near_top = Rect::from_xywh(400.0, 180.0, 2.0, 20.0);
    let stays_below = place(
        (440.0, 90.0),
        near_top,
        WORK,
        4.0,
        top_mascot,
        Some(VerticalSide::Above),
    );
    assert!(!stays_below.above);
    assert_eq!(stays_below.side, Some(VerticalSide::Below));
}

#[test]
fn falls_back_to_content_bounds_on_narrow_or_short_screens() {
    // 极窄屏：内容 + 装饰宽过屏幕时保内容区不出屏
    let narrow = Rect::new(0.0, 0.0, 260.0, 600.0);
    let left_mascot = Overhang::new(95.0, 0.0, 0.0, 0.0);
    let anchor = Rect::from_xywh(10.0, 100.0, 2.0, 20.0);
    let placed = place((220.0, 120.0), anchor, narrow, 4.0, left_mascot, None);
    assert_eq!(placed.x, 10.0);

    // 极矮屏：上下都放不下时贴工作区底边，不把兜底算成在光标上方
    let short = Rect::new(0.0, 0.0, 800.0, 260.0);
    let mid = Rect::from_xywh(100.0, 120.0, 2.0, 20.0);
    let tight = place((220.0, 200.0), mid, short, 4.0, Overhang::ZERO, None);
    assert_eq!(tight.y, 60.0);
    assert!(!tight.above);
    assert_eq!(tight.side, None);

    // 光标在顶部菜单栏/刘海之上：就近贴工作区顶边，不瞬移到屏底
    let below_menu = Rect::new(0.0, 38.0, 1440.0, 860.0);
    let in_menu = Rect::from_xywh(300.0, 4.0, 2.0, 16.0);
    let top_clamped = place(
        (220.0, 120.0),
        in_menu,
        below_menu,
        4.0,
        Overhang::ZERO,
        None,
    );
    assert_eq!(top_clamped.y, 38.0);
    assert!(!top_clamped.above);
}

#[test]
fn vertical_lock_prevents_flip_flopping_near_bottom_and_resets_on_jump() {
    let mut lock = VerticalLock::default();
    let anchor = Rect::from_xywh(300.0, 720.0, 2.0, 20.0);

    // 第 1 键：矮窗口放得下，落在下方
    let p1 = lock.preferred(anchor.top, VERTICAL_JUMP_RESET);
    let r1 = place((220.0, 100.0), anchor, WORK, 4.0, Overhang::ZERO, p1);
    lock.observe(anchor.top, r1);
    assert_eq!(r1.side, Some(VerticalSide::Below));

    // 第 2 键：长出更多候选，下方放不下，翻到上方
    let p2 = lock.preferred(anchor.top, VERTICAL_JUMP_RESET);
    let r2 = place((220.0, 200.0), anchor, WORK, 4.0, Overhang::ZERO, p2);
    lock.observe(anchor.top, r2);
    assert_eq!(r2.side, Some(VerticalSide::Above));

    // 第 3 键：退格变矮，锁定生效，留在上方不再来回跳
    let p3 = lock.preferred(anchor.top, VERTICAL_JUMP_RESET);
    let r3 = place((220.0, 100.0), anchor, WORK, 4.0, Overhang::ZERO, p3);
    lock.observe(anchor.top, r3);
    assert_eq!(r3.side, Some(VerticalSide::Above));

    // 换到靠上的输入框（纵向大跳）：解除锁定，重新落回下方
    let jumped = Rect::from_xywh(300.0, 300.0, 2.0, 20.0);
    let p4 = lock.preferred(jumped.top, VERTICAL_JUMP_RESET);
    assert_eq!(p4, None);
    let r4 = place((220.0, 100.0), jumped, WORK, 4.0, Overhang::ZERO, p4);
    lock.observe(jumped.top, r4);
    assert_eq!(r4.side, Some(VerticalSide::Below));
}

#[test]
fn width_lock_tracks_both_growth_and_shrink_and_resets() {
    let mut lock = WidthLock::default();

    let first = lock.constraint(LayoutMode::Horizontal, false, false);
    assert_eq!(first.min_width, Some(HORIZONTAL_MIN_WIDTH as f32));
    assert_eq!(first.step, Some(WIDTH_STEP as f32));
    assert_eq!(first.hold, Some(HORIZONTAL_MIN_WIDTH as f32));
    assert_eq!(first.shrink_slack, SHRINK_SLACK as f32);

    lock.observe(568.0);
    assert_eq!(
        lock.constraint(LayoutMode::Horizontal, false, false).hold,
        Some(568.0)
    );

    lock.observe(328.0);
    assert_eq!(
        lock.constraint(LayoutMode::Horizontal, false, false).hold,
        Some(328.0)
    );

    lock.observe(200.0);
    assert_eq!(
        lock.constraint(LayoutMode::Horizontal, false, false).hold,
        Some(HORIZONTAL_MIN_WIDTH as f32)
    );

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
