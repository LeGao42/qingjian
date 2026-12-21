//! 候选窗口宽度下限与步进分档：用于单次组句会话内锁住窗口宽度，防止候选窗随按键忽长忽短。

mod scenes;

use qingjian_render::{FontLibrary, Layout, Renderer, Theme};

#[test]
fn horizontal_width_respects_floor_and_snaps_to_step() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let theme = Theme::builtin("liquid-glass", false).unwrap();
    let frame = scenes::nihao();
    let mut renderer = Renderer::new(library);
    renderer.set_material_support(true);

    let natural = renderer
        .render(&frame, Layout::Horizontal, &theme, 2.0)
        .unwrap()
        .content_size_points()
        .0;

    // 下限高于自然宽度时，窗口撑到下限
    let floor = (natural + 80.0).ceil();
    renderer.set_width_constraint(Some(floor), Some(32.0));
    let floored = renderer
        .render(&frame, Layout::Horizontal, &theme, 2.0)
        .unwrap()
        .content_size_points()
        .0;
    assert!(
        (floored - floor).abs() <= 1.0,
        "下限 {floor} 应生效，实际 {floored}"
    );

    // 自然宽度略高于下限时，向上取整到 step 边界
    let low_floor = (natural - 10.0).max(100.0);
    renderer.set_width_constraint(Some(low_floor), Some(32.0));
    let snapped = renderer
        .render(&frame, Layout::Horizontal, &theme, 2.0)
        .unwrap()
        .content_size_points()
        .0;
    let expected = low_floor + ((natural - low_floor) / 32.0).ceil() * 32.0;
    assert!(
        (snapped - expected).abs() <= 1.0,
        "自然宽 {natural} 相对下限 {low_floor} 应取整到 {expected}，实际 {snapped}"
    );
}

#[test]
fn floor_never_shrinks_theme_min_width_and_ignores_strip() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let theme = Theme::builtin("sakura", false).unwrap();
    let frame = scenes::nihao();
    let mut renderer = Renderer::new(library);

    // sakura 横排自带 min_width = 440，传入更小的下限不能把它压窄
    renderer.set_width_constraint(Some(240.0), Some(32.0));
    let wide = renderer
        .render(&frame, Layout::Horizontal, &theme, 2.0)
        .unwrap()
        .content_size_points()
        .0;
    assert!(wide >= 439.0, "sakura 自带 min_width=440，实际 {wide}");

    // Strip 不受桌面候选窗宽度约束影响
    let strip_unconstrained = {
        renderer.set_width_constraint(None, None);
        renderer
            .render(&frame, Layout::Strip, &theme, 2.0)
            .unwrap()
            .content_size_points()
            .0
    };
    renderer.set_width_constraint(Some(800.0), Some(32.0));
    let strip_constrained = renderer
        .render(&frame, Layout::Strip, &theme, 2.0)
        .unwrap()
        .content_size_points()
        .0;
    assert_eq!(strip_unconstrained, strip_constrained);
}

#[test]
fn hysteresis_absorbs_small_drops_and_shrinks_after_large_deletions() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let theme = Theme::builtin("liquid-glass", true).unwrap();
    let frame = scenes::nihao();
    let mut renderer = Renderer::new(library);
    renderer.set_material_support(true);
    renderer.set_host_material_surface(true);

    let natural = renderer
        .render(&frame, Layout::Horizontal, &theme, 2.0)
        .unwrap()
        .content_size_points()
        .0;
    let floor = 280.0_f32;
    let base_quantized = if natural <= floor {
        floor
    } else {
        floor + ((natural - floor) / 24.0).ceil() * 24.0
    };

    // 上一帧只比当前多 24pt（<= 36pt 宽容度）：保持旧宽避免轻微抖动
    let small_hold = base_quantized + 24.0;
    renderer.set_width_constraint(Some(floor), Some(24.0));
    renderer.set_width_hysteresis(Some(small_hold), 36.0);
    let held = renderer
        .render(&frame, Layout::Horizontal, &theme, 2.0)
        .unwrap();
    assert!(
        (held.content_size_points().0 - small_hold).abs() <= 1.0,
        "小幅回落应维持 {small_hold}，实际 {}",
        held.content_size_points().0
    );
    assert!(
        held.material_surface.is_some(),
        "启用 host_material_surface 后应返回液态玻璃底层着色与边框"
    );

    // 上一帧是长句（宽出 240pt > 36pt）：立即回缩到当前自然分档宽度，不在右边留大段空白
    renderer.set_width_hysteresis(Some(base_quantized + 240.0), 36.0);
    let shrunk = renderer
        .render(&frame, Layout::Horizontal, &theme, 2.0)
        .unwrap()
        .content_size_points()
        .0;
    assert!(
        (shrunk - base_quantized).abs() <= 1.0,
        "删除长句后应回缩到 {base_quantized}，实际 {shrunk}"
    );
}
