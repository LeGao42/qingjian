//! 看得见的投影与装饰伸出量：壳避让按四边算，比位图留的边（模糊半径的理论范围）小，又不为零。

mod scenes;

use qingjian_render::{FontLibrary, Layout, Renderer, Theme, ThemeLibrary};

#[test]
fn visible_overhang_is_the_shadow_you_can_see_not_the_whole_margin() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let theme = Theme::from_json(
        r#"{ "extends": "qingjian", "schema": 1, "meta": { "id": "t", "name": "t" } }"#,
        false,
    )
    .unwrap();
    let mut renderer = Renderer::new(library);
    for layout in [Layout::Vertical, Layout::Horizontal] {
        let rendered = renderer
            .render(&scenes::nihao(), layout, &theme, 2.0)
            .unwrap();
        let margin_above = rendered.content_y;
        let margin_below = rendered.pixmap.height() - rendered.content_y - rendered.content_height;
        let margin_left = rendered.content_x;
        let margin_right = rendered.pixmap.width() - rendered.content_x - rendered.content_width;
        let overhang = rendered.visible_overhang();
        eprintln!(
            "{layout:?}: 留边 ({margin_left}, {margin_above}, {margin_right}, {margin_below})，看得见 {overhang:?}"
        );
        assert!(
            overhang.bottom > 0 && overhang.bottom < margin_below,
            "下沿投影看得见，但不到留的边"
        );
        assert!(overhang.top < margin_above, "投影往下偏，上沿看得见的更少");
        assert!(overhang.bottom > overhang.top);
        assert!(overhang.left > 0 && overhang.left < margin_left);
        assert!(overhang.right > 0 && overhang.right < margin_right);
    }
}

#[test]
fn visible_overhang_captures_side_and_top_decorations() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let themes = ThemeLibrary::load(None);
    let bocchi = themes.resolve("bocchi", false);
    let mut renderer = Renderer::new(library);

    let horizontal = renderer
        .render(&scenes::nihao(), Layout::Horizontal, &bocchi, 1.0)
        .unwrap();
    let horizontal_overhang = horizontal.visible_overhang();
    assert!(
        horizontal_overhang.top >= 80,
        "横排顶部立绘应计入上沿可见伸出: {horizontal_overhang:?}"
    );

    let vertical = renderer
        .render(&scenes::nihao(), Layout::Vertical, &bocchi, 1.0)
        .unwrap();
    let vertical_overhang = vertical.visible_overhang();
    assert!(
        vertical_overhang.left >= 60,
        "竖排左侧立绘应计入左沿可见伸出: {vertical_overhang:?}"
    );
}
