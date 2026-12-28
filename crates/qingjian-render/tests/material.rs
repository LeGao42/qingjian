//! 系统材质：壳垫得了时窗口底色换成着色、不画投影，并报出材质与圆角；垫不了时照旧画主题的底色。

mod scenes;

use qingjian_render::{FontLibrary, Layout, Material, MaterialBacking, Renderer, Theme};

const THEME: &str = r##"{
  "extends": "qingjian",
  "schema": 1,
  "meta": { "id": "glass-test", "name": "测试", "author": "测试", "license": "MIT" },
  "variables": { "surface": "#ff0000" },
  "material": { "kind": "glass", "tint": "#00000000" },
  "windows": { "vertical": { "radius": 12 } }
}"##;

#[test]
fn material_replaces_the_window_fill_only_when_the_shell_supports_it() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let theme = Theme::from_json(THEME, false).unwrap();
    let frame = scenes::nihao();
    let mut renderer = Renderer::new(library);

    let opaque = renderer
        .render(&frame, Layout::Vertical, &theme, 2.0)
        .unwrap();
    assert_eq!(opaque.material, None);
    // 不透明窗口：投影留了边，内容区左上角往里一点是红底
    assert!(opaque.content_x > 0);
    let red = pixel(&opaque, opaque.content_x + 30, opaque.content_y + 4);
    assert_eq!((red[0], red[3]), (255, 255), "垫不了材质时照旧画 fill");

    renderer.set_material_support(true);
    let backed = renderer
        .render(&frame, Layout::Vertical, &theme, 2.0)
        .unwrap();
    assert_eq!(
        backed.material,
        Some(MaterialBacking {
            kind: Material::Glass,
            radius: 24.0,
            follows_backdrop: true,
            locked_dark: None,
        })
    );
    assert_eq!(
        (backed.content_x, backed.content_y),
        (0, 0),
        "投影交给系统，不留边"
    );
    assert_eq!(
        pixel(&backed, 30, 4)[3],
        0,
        "底色换成透明着色，材质从下面透出来"
    );
}

fn pixel(rendered: &qingjian_render::Rendered, x: u32, y: u32) -> [u8; 4] {
    let pixmap = &rendered.pixmap;
    let i = ((y * pixmap.width() + x) * 4) as usize;
    pixmap.data()[i..i + 4].try_into().unwrap()
}

/// 文字跟不跟着材质反色：`glass` 缺省跟，写 `system` 不跟，`blur` 缺省不跟；锁定了外观的主题只有一套颜色，写了 auto 也不跟。
#[test]
fn only_auto_follows_the_backdrop_and_a_locked_theme_never_does() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let mut renderer = Renderer::new(library);
    renderer.set_material_support(true);
    let frame = scenes::nihao();
    let backing = |renderer: &mut Renderer, json: &str| {
        let theme = Theme::from_json(json, false).unwrap();
        let rendered = renderer
            .render(&frame, Layout::Vertical, &theme, 2.0)
            .unwrap();
        rendered.material.unwrap()
    };
    let auto = THEME.replace(
        r#""kind": "glass""#,
        r#""kind": "glass", "appearance": "auto""#,
    );
    let followed = backing(&mut renderer, &auto);
    assert!(followed.follows_backdrop);
    assert_eq!(followed.locked_dark, None);

    let locked = auto.replace(
        r#""license": "MIT""#,
        r#""license": "MIT", "appearance": "light""#,
    );
    let pinned = backing(&mut renderer, &locked);
    assert!(!pinned.follows_backdrop);
    assert_eq!(pinned.locked_dark, Some(false));
}

/// 壳的材质圆角由系统定死时（Windows 11），根节点按它画、报给壳的也是它（不定死时是主题的 12 点，见第一个测试）。
#[test]
fn a_fixed_material_corner_replaces_the_theme_radius() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let theme = Theme::from_json(THEME, false).unwrap();
    let frame = scenes::nihao();
    let mut renderer = Renderer::new(library);
    renderer.set_material_corner_radius(Some(8.0));

    renderer.set_material_support(true);
    let backed = renderer
        .render(&frame, Layout::Vertical, &theme, 2.0)
        .unwrap();
    assert_eq!(backed.material.map(|backing| backing.radius), Some(16.0));
}

/// 液态玻璃主题：材质着色支持按浅深色分开的渐变，垫上系统材质时暗色输出半透明冷黑曜石着色而非全不透明兜底。
#[test]
fn liquid_glass_uses_adaptive_gradient_tint_when_backed() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let frame = scenes::nihao();
    let mut renderer = Renderer::new(library);
    renderer.set_material_support(true);

    let dark = Theme::builtin("liquid-glass", true).expect("内置主题里有液态玻璃");
    let light = Theme::builtin("liquid-glass", false).expect("内置主题里有液态玻璃");
    let dark_frame = renderer
        .render(&frame, Layout::Vertical, &dark, 2.0)
        .unwrap();
    let light_frame = renderer
        .render(&frame, Layout::Vertical, &light, 2.0)
        .unwrap();

    assert_eq!(
        dark_frame.material,
        Some(MaterialBacking {
            kind: Material::Glass,
            radius: 32.0,
            follows_backdrop: true,
            locked_dark: None,
        })
    );
    assert_eq!(
        (dark_frame.content_x, dark_frame.content_y),
        (0, 0),
        "液态玻璃不应有外溢阴影撑大位图"
    );
    // 内容区中部的半透明着色像素都不应是 0 或 255，且深色更偏暗以便在暗底上稳住文字对比度
    let dark_mid = pixel(&dark_frame, dark_frame.content_width - 20, 30);
    let light_mid = pixel(&light_frame, light_frame.content_width - 20, 30);
    assert!(
        (40..180).contains(&dark_mid[3]),
        "深色液态玻璃着色应为半透明，实际 alpha={}",
        dark_mid[3]
    );
    assert!(
        (10..140).contains(&light_mid[3]),
        "浅色液态玻璃着色应为轻薄半透明，实际 alpha={}",
        light_mid[3]
    );
    assert!(
        dark_mid[0] < light_mid[0] || dark_mid[3] > light_mid[3],
        "深浅色液态玻璃着色应有区分: dark={dark_mid:?} light={light_mid:?}"
    );
}

/// 宿主不支持系统材质时，液态玻璃主题必须退回不透明自绘底色与投影，横排与竖排均可正常渲染。
#[test]
fn liquid_glass_falls_back_cleanly_without_system_material() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("没有系统字体，跳过");
        return;
    };
    let frame = scenes::nihao();
    let mut renderer = Renderer::new(library);
    renderer.set_material_support(false);

    for (dark_mode, layout) in [
        (false, Layout::Vertical),
        (true, Layout::Vertical),
        (false, Layout::Horizontal),
        (true, Layout::Horizontal),
    ] {
        let theme = Theme::builtin("liquid-glass", dark_mode).expect("内置主题里有液态玻璃");
        let rendered = renderer.render(&frame, layout, &theme, 2.0).unwrap();
        assert_eq!(rendered.material, None, "无系统材质支持时不应上报材质请求");
        assert!(
            rendered.content_x > 0 && rendered.content_y > 0,
            "无系统材质支持时应保留自绘投影留边: dark={dark_mode} layout={layout:?}"
        );
        let bg = pixel(&rendered, rendered.content_x + 24, rendered.content_y + 12);
        assert!(
            bg[3] >= 200,
            "无系统材质支持时兜底底色应足够不透明，实际 alpha={}",
            bg[3]
        );
    }
}
