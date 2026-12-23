//! 次选差异字底部柔和圆角细线与云联想正文高对比度验证：
//! - 差异字文字本身保持高对比正文色，下方按主题 `diff` / `hl_diff` 颜色画柔和圆角细线，不改排版尺寸；
//! - 云联想候选与顶行整句的文字回归正文色，仅保留前缀云朵图标着色。

use qingjian_render::{FontLibrary, Frame, Layout, Mode, Preedit, Rendered, Renderer, Row, Theme};

const THEME: &str = r##"{
  "extends": "qingjian",
  "schema": 1,
  "meta": { "id": "diff-test", "name": "测试", "author": "测试", "license": "MIT" },
  "variables": { "diff": "#ff0000", "hl_diff": "#ff0000" }
}"##;

#[allow(clippy::single_range_in_vec_init)]
fn frame(diff: bool, highlighted: Option<usize>) -> Frame {
    let mut second = Row::plain(1, "今天天汽不错");
    let mut third = Row::plain(2, "今田天汽不措");
    let mut cloud = Row::plain(3, "今天天气正好");
    cloud.cloud = true;
    if diff {
        second.diff = vec![9..12];
        third.diff = vec![3..6, 9..12, 15..18];
        cloud.diff = vec![12..18];
    }
    Frame {
        preedit: Some(Preedit::plain("jintiantianqibucuo", 18)),
        rows: vec![Row::plain(0, "今天天气不错"), second, third, cloud],
        highlighted,
        footer: Some("1/3".to_owned()),
        previous_page: false,
        next_page: true,
        sentence: Some("今天天气不错啊".to_owned()),
        status: None,
        mode: Mode {
            input: "中".to_owned(),
            ..Mode::default()
        },
        columns: 0,
        column_ems: Vec::new(),
        reversed: false,
        keep_annotation_line: false,
        cloud_status: qingjian_render::CloudStatus::Idle,
    }
}

/// 偏红的像素数（红远大于绿蓝，不透明）。
fn reddish(rendered: &Rendered) -> usize {
    rendered
        .pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 200 && p[0] > 180 && p[1] < 90 && p[2] < 90)
        .count()
}

/// 高对比度深色字形像素数（浅色主题下 R/G/B 均偏低）。
fn dark_ink(rendered: &Rendered) -> usize {
    rendered
        .pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 180 && p[0] < 90 && p[1] < 90 && p[2] < 90)
        .count()
}

/// 青蓝色像素数（蓝绿远大于红，用于验证云朵图标与云端文字分离）。
fn cyanish(rendered: &Rendered) -> usize {
    rendered
        .pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 150 && p[2] > p[0].saturating_add(50) && p[1] > p[0].saturating_add(40))
        .count()
}

#[test]
fn differing_characters_keep_ink_and_paint_rounded_underline() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("no system fonts; skipping");
        return;
    };
    let theme = Theme::from_json(THEME, false).unwrap();
    let mut renderer = Renderer::new(library);
    let plain = renderer
        .render(&frame(false, Some(0)), Layout::Vertical, &theme, 2.0)
        .unwrap();
    let marked = renderer
        .render(&frame(true, Some(0)), Layout::Vertical, &theme, 2.0)
        .unwrap();
    assert_eq!(reddish(&plain), 0);
    assert!(reddish(&marked) > 20, "差异字下方应画出强调线");
    assert_eq!(
        dark_ink(&plain),
        dark_ink(&marked),
        "差异字字形本身应保持正文主色，不能被替换成强调色"
    );
    assert_eq!(
        (plain.pixmap.width(), plain.pixmap.height()),
        (marked.pixmap.width(), marked.pixmap.height()),
        "底部强调线不改排版尺寸"
    );
}

#[test]
fn cloud_text_uses_primary_ink_while_icon_keeps_cloud_color() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("no system fonts; skipping");
        return;
    };
    let theme = Theme::light();
    let mut renderer = Renderer::new(library);
    let mut local_frame = frame(false, Some(0));
    local_frame.sentence = None;
    for row in &mut local_frame.rows {
        row.cloud = false;
    }
    let mut cloud_frame = local_frame.clone();
    cloud_frame.rows[3].cloud = true;

    let local = renderer
        .render(&local_frame, Layout::Vertical, &theme, 2.0)
        .unwrap();
    renderer.forget();
    let cloud = renderer
        .render(&cloud_frame, Layout::Vertical, &theme, 2.0)
        .unwrap();

    assert_eq!(cyanish(&local), 0);
    assert!(cyanish(&cloud) > 30, "云朵图标应保持云色");
    assert_eq!(
        dark_ink(&local),
        dark_ink(&cloud),
        "云联想候选文字应保持与本地候选一致的高对比正文主色"
    );
}

#[test]
fn dump_diff_and_cloud_previews_when_requested() {
    let Ok(dir) = std::env::var("QINGJIAN_DUMP_DIFF_PNG") else {
        return;
    };
    let Ok(library) = FontLibrary::system("zh-CN") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut renderer = Renderer::new(library);
    renderer.set_background_raster(false);

    let cases = [
        (
            "qingjian-light-v",
            "qingjian",
            false,
            Layout::Vertical,
            Some(1),
        ),
        (
            "qingjian-dark-v",
            "qingjian",
            true,
            Layout::Vertical,
            Some(1),
        ),
        (
            "qingjian-dark-h",
            "qingjian",
            true,
            Layout::Horizontal,
            Some(1),
        ),
        (
            "liquid-glass-light-v",
            "liquid-glass",
            false,
            Layout::Vertical,
            Some(1),
        ),
        (
            "liquid-glass-dark-v",
            "liquid-glass",
            true,
            Layout::Vertical,
            Some(1),
        ),
        (
            "system-blue-dark-v",
            "system-blue",
            true,
            Layout::Vertical,
            Some(1),
        ),
        ("wechat-dark-v", "wechat", true, Layout::Vertical, Some(1)),
        ("slate-dark-v", "slate", true, Layout::Vertical, Some(1)),
        ("sakura-v", "sakura", false, Layout::Vertical, Some(1)),
        ("bocchi-v", "bocchi", false, Layout::Vertical, Some(1)),
        ("dafeiyu-v", "dafeiyu", false, Layout::Vertical, Some(1)),
        ("miku-v", "miku", false, Layout::Vertical, Some(1)),
        (
            "qingjian-dark-strip",
            "qingjian",
            true,
            Layout::Strip,
            Some(1),
        ),
    ];
    for (name, id, dark, layout, hl) in cases {
        let theme = Theme::builtin(id, dark).unwrap();
        renderer.forget();
        let out = renderer
            .render(&frame(true, hl), layout, &theme, 2.0)
            .unwrap();
        out.pixmap.save_png(format!("{dir}/{name}.png")).unwrap();
    }
}
