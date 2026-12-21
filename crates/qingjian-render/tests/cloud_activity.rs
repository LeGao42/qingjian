//! 云联想停键蓄力、请求流光与结果渐入微动效：验证快打静默缓冲、液面爬升、局部重画逐像素一致、
//! 高度零跳动与减少动态效果退路。

mod scenes;

use std::time::{Duration, Instant};

use qingjian_render::{CloudStatus, FontLibrary, Layout, Renderer, Row, Theme};

#[test]
fn cloud_activity_keeps_height_stable_and_animates_cleanly() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("no system fonts; skipping");
        return;
    };
    let liquid = Theme::builtin("liquid-glass", false).unwrap();
    let mut renderer = Renderer::new(library);
    renderer.set_background_raster(false);

    let t0 = Instant::now();
    let idle_frame = scenes::nihao();
    let idle = renderer
        .render_at(&idle_frame, Layout::Horizontal, &liquid, 2.0, t0)
        .unwrap();
    assert!(idle.next_frame.is_none());

    // 1. 冷却/长停键蓄力：前 320ms 静默缓冲期内像素与空闲一致，真正停顿后液态小云朵才柔和蓄满
    let mut waiting_frame = idle_frame.clone();
    waiting_frame.cloud_status = CloudStatus::Waiting {
        started: t0,
        duration: Duration::from_millis(1200),
        manual: false,
    };
    let grace = renderer
        .render_at(
            &waiting_frame,
            Layout::Horizontal,
            &liquid,
            2.0,
            t0 + Duration::from_millis(260),
        )
        .unwrap();
    assert_eq!(grace.content_height, idle.content_height);
    // 局部重画分段合成可能带来 ±1 的 8 位预乘舍入，但顶行云朵区本身应完全空白（零可见变化）
    let max_delta = grace
        .pixmap
        .data()
        .iter()
        .zip(idle.pixmap.data().iter())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_delta <= 1,
        "快打缓冲期内不应画任何可见图标，最大通道差={max_delta}"
    );
    // 静默缓冲期内一次性睡到 320ms 显现点，不空跑 60fps 帧
    assert!(
        grace
            .next_frame
            .is_some_and(|d| d >= Duration::from_millis(50))
    );

    let mid_wait = renderer
        .tick_at(t0 + Duration::from_millis(650))
        .unwrap()
        .expect("waiting frame at 650ms");
    let full_wait = renderer
        .tick_at(t0 + Duration::from_millis(1200))
        .unwrap()
        .expect("waiting frame at 1200ms");
    assert_ne!(mid_wait.pixmap, grace.pixmap, "蓄力中应画出液态云朵");
    assert_ne!(full_wait.pixmap, mid_wait.pixmap, "蓄满态应与半满态不同");

    // 2. 请求在途：流光呼吸 + 三颗微光点，局部重画应与整张重画逐像素完全一致
    let mut fetching_frame = idle_frame.clone();
    fetching_frame.cloud_status = CloudStatus::Fetching {
        started: t0,
        from_waiting: false,
    };
    let fetch_0 = renderer
        .render_at(&fetching_frame, Layout::Horizontal, &liquid, 2.0, t0)
        .unwrap();
    assert_eq!(fetch_0.content_height, idle.content_height);
    assert!(fetch_0.next_frame.is_some());

    let fetch_mid = renderer
        .tick_at(t0 + Duration::from_millis(350))
        .unwrap()
        .expect("fetching frame at 350ms");
    assert_ne!(fetch_mid.pixmap, fetch_0.pixmap);

    let mut fresh = Renderer::new(FontLibrary::system("zh-CN").unwrap());
    fresh.set_background_raster(false);
    let direct_mid = fresh
        .render_at(
            &fetching_frame,
            Layout::Horizontal,
            &liquid,
            2.0,
            t0 + Duration::from_millis(350),
        )
        .unwrap();
    assert_eq!(
        fetch_mid.pixmap, direct_mid.pixmap,
        "局部重画的动态图标帧必须与整张重画逐像素一致"
    );

    // 3. 结果到达：整句与云端词带入场过渡，播完后与静态终帧完全一致
    let mut arrived = scenes::nihao_with_sentence();
    arrived.rows.push(Row {
        index: "10".to_owned(),
        text: "云端补词".to_owned(),
        diff: Vec::new(),
        annotation: Vec::new(),
        cloud: true,
        code: None,
    });
    let enter_start = t0 + Duration::from_millis(500);
    let entered = renderer
        .render_at(&arrived, Layout::Horizontal, &liquid, 2.0, enter_start)
        .unwrap();
    assert!(entered.next_frame.is_some(), "结果刚到应有入场过渡");
    let settled = renderer
        .tick_at(enter_start + Duration::from_millis(260))
        .unwrap()
        .expect("settled arrived frame");
    assert!(settled.next_frame.is_none(), "入场过渡播完后应停止");
    assert_ne!(entered.pixmap, settled.pixmap);

    fresh.forget();
    let static_arrived = fresh
        .render_at(&arrived, Layout::Horizontal, &liquid, 2.0, enter_start)
        .unwrap();
    assert_eq!(settled.pixmap, static_arrived.pixmap);
}

#[test]
fn reduce_motion_stops_cloud_activity_ticks_and_draws_static_fallback() {
    let Ok(library) = FontLibrary::system("zh-CN") else {
        eprintln!("no system fonts; skipping");
        return;
    };
    let theme = Theme::light();
    let mut renderer = Renderer::new(library);
    renderer.set_reduce_motion(true);
    let t0 = Instant::now();
    let mut frame = scenes::nihao();
    frame.cloud_status = CloudStatus::Fetching {
        started: t0,
        from_waiting: true,
    };
    let rendered = renderer
        .render_at(&frame, Layout::Horizontal, &theme, 2.0, t0)
        .unwrap();
    assert!(rendered.next_frame.is_none());
    assert!(
        renderer
            .tick_at(t0 + Duration::from_millis(50))
            .unwrap()
            .is_none()
    );
}

#[test]
fn dump_cloud_animation_frames_when_requested() {
    let Ok(dir) = std::env::var("QINGJIAN_DUMP_CLOUD_PNG") else {
        return;
    };
    let Ok(library) = FontLibrary::system("zh-CN") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let t0 = Instant::now();
    let mut renderer = Renderer::new(library);
    renderer.set_background_raster(false);

    for (tag, dark) in [("light", false), ("dark", true)] {
        let theme = Theme::builtin("liquid-glass", dark).unwrap();
        renderer.forget();

        let mut waiting = scenes::nihao();
        waiting.cloud_status = CloudStatus::Waiting {
            started: t0,
            duration: Duration::from_millis(1200),
            manual: false,
        };
        for ms in [480_u64, 800, 1200] {
            let out = renderer
                .render_at(
                    &waiting,
                    Layout::Horizontal,
                    &theme,
                    2.0,
                    t0 + Duration::from_millis(ms),
                )
                .unwrap();
            out.pixmap
                .save_png(format!("{dir}/{tag}-wait-{ms}ms.png"))
                .unwrap();
        }

        let mut fetching = scenes::nihao();
        fetching.cloud_status = CloudStatus::Fetching {
            started: t0,
            from_waiting: true,
        };
        for ms in [180_u64, 480, 780] {
            let out = renderer
                .render_at(
                    &fetching,
                    Layout::Horizontal,
                    &theme,
                    2.0,
                    t0 + Duration::from_millis(ms),
                )
                .unwrap();
            out.pixmap
                .save_png(format!("{dir}/{tag}-fetch-{ms}ms.png"))
                .unwrap();
        }

        let mut arrived = scenes::nihao_with_sentence();
        arrived.rows.push(Row {
            index: "10".to_owned(),
            text: "云端词".to_owned(),
            diff: Vec::new(),
            annotation: Vec::new(),
            cloud: true,
            code: None,
        });
        let mid_start = t0 + Duration::from_secs(1);
        let _ = renderer
            .render_at(&arrived, Layout::Horizontal, &theme, 2.0, mid_start)
            .unwrap();
        if let Some(mid) = renderer
            .tick_at(mid_start + Duration::from_millis(80))
            .unwrap()
        {
            mid.pixmap
                .save_png(format!("{dir}/{tag}-arrived-mid.png"))
                .unwrap();
        }
        if let Some(settled) = renderer
            .tick_at(mid_start + Duration::from_millis(260))
            .unwrap()
        {
            settled
                .pixmap
                .save_png(format!("{dir}/{tag}-arrived-settled.png"))
                .unwrap();
        }
    }
}
