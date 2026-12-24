//! 右边的内容区，按外观排：竹青整页可滚；macOS 顶上浮着一条工具栏（前后箭头加页名），下面居中一栏从它底下滚过；
//! Windows 内容区顶上是 28 点的页标题，跟着整页一起滚。

use std::sync::Arc;

use bamboo_slip::taffy::{
    AlignItems, Dimension, FlexDirection, JustifyContent, LengthPercentage, LengthPercentageAuto,
    NodeId, Position, Rect, Size, Style,
};
use bamboo_slip::{
    BoxPaint, Color, Cursor, Easing, Fill, Interact, Look, RenderError, ScrollArea, TITLEBAR, Ui,
    Visual, paragraph,
};

use super::Page;
use super::icons::Glyph;
use crate::i18n::tr_args;
use crate::message::Message;

/// macOS 工具栏的高度（点）。
const TOOLBAR: f32 = 52.0;

/// 滚动多少点后工具栏底部的细分隔线完全显现（点）。
const DIVIDER_SCROLL_RANGE: f32 = 12.0;

/// 内容区左右的边距（点）。
pub fn padding(look: Look) -> f32 {
    match look {
        Look::Plain => 36.0,
        Look::Mac => 24.0,
        Look::Fluent => 24.0,
    }
}

/// 内容一栏最宽多少点：窗口拉宽时 macOS 居中、Windows 靠左。
pub fn max_width(look: Look) -> Option<f32> {
    match look {
        Look::Plain => None,
        Look::Mac => Some(620.0),
        Look::Fluent => Some(1000.0),
    }
}

pub fn content(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let look = page.theme.look;
    let mut children = Vec::new();
    match look {
        Look::Fluent => children.push(heading(ui, page, 28.0, 16.0, 10.0)?),
        Look::Plain if page.settings.page.parent().is_some() => {
            children.push(heading(ui, page, 18.0, 12.0, 6.0)?);
        }
        Look::Plain | Look::Mac => {}
    }
    // 配置文件读不了时每页顶上都说一声：界面这时是缺省值，不是文件里写的
    if let Some(error) = &page.settings.config_error {
        let text = tr_args("common.config_error", &[("error", error)]);
        children.push(paragraph(ui, &page.theme, &text, None)?);
    }
    children.extend(super::page_children(ui, page, page.settings.page)?);
    children.extend(super::help::help(ui, page)?);
    let side = LengthPercentage::length(page.px(padding(look)));
    let top = match look {
        Look::Plain => TITLEBAR + 12.0,
        // 工具栏不渐隐，下一级页与一级页同样留白
        Look::Mac => TOOLBAR + 10.0,
        Look::Fluent => 4.0,
    };
    let min_height = if page.settings.page.is_table_page() {
        let titlebar_px = if look == Look::Fluent {
            page.px(super::titlebar::HEIGHT)
        } else {
            0.0
        };
        LengthPercentageAuto::length((page.window.1 - titlebar_px).max(0.0))
    } else {
        LengthPercentageAuto::auto()
    };
    let column = ui.scene().node(
        Style {
            flex_direction: FlexDirection::Column,
            gap: page.gap(10.0),
            size: Size {
                width: Dimension::percent(1.0),
                height: Dimension::auto(),
            },
            min_size: Size {
                width: LengthPercentageAuto::auto(),
                height: min_height,
            },
            max_size: Size {
                width: max_width(look).map_or(LengthPercentageAuto::auto(), |width| {
                    LengthPercentageAuto::length(page.px(width + padding(look) * 2.0))
                }),
                height: LengthPercentageAuto::auto(),
            },
            padding: Rect {
                left: side,
                right: side,
                top: LengthPercentage::length(page.px(top)),
                bottom: LengthPercentage::length(page.px(32.0)),
            },
            ..Style::default()
        },
        Visual::Group,
        &children,
    )?;
    let column = if look == Look::Mac {
        ui.scene().node(
            Style {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::CENTER,
                ..Style::default()
            },
            Visual::Group,
            &[column],
        )?
    } else {
        column
    };
    // 每页各记各的滚动位置
    let scroll_local = ("content", page.settings.page);
    let scroll_y = ui.scroll(ui.key(scroll_local)).0.1;
    let mut scroll = ScrollArea::new(Style {
        flex_grow: 1.0,
        ..Style::default()
    });
    if look == Look::Mac {
        scroll = scroll.obscured_top(TOOLBAR);
    }
    let scroll = scroll.build(ui, &page.theme, scroll_local, column)?;
    if look != Look::Mac {
        return Ok(scroll);
    }
    // 系统设置的工具栏固定在内容区顶部；未滚动时与底色融为一体，滚动后出现半点细线分隔，不再往下盖阴影渐变
    let toolbar = toolbar(ui, page, scroll_y)?;
    ui.scene().node(
        Style {
            flex_grow: 1.0,
            flex_direction: FlexDirection::Column,
            min_size: Size {
                width: LengthPercentageAuto::length(0.0),
                height: LengthPercentageAuto::auto(),
            },
            ..Style::default()
        },
        Visual::Group,
        &[scroll, toolbar],
    )
}

/// macOS 的工具栏：前后箭头的胶囊加当前页名；不写应用名。
fn toolbar(ui: &mut Ui<Message>, page: &Page, scroll_y: f32) -> Result<NodeId, RenderError> {
    let settings = page.settings;
    let can_back = !settings.back.is_empty() || settings.page.parent().is_some();
    let back = arrow(ui, page, Glyph::Back, can_back.then_some(Message::Back))?;
    let forward = arrow(
        ui,
        page,
        Glyph::Forward,
        (!settings.forward.is_empty()).then_some(Message::Forward),
    )?;
    let colors = &page.theme.colors;
    let hairline = page.px(0.5).max(1.0);
    let separator = ui.scene().node(
        Style {
            size: Size {
                width: Dimension::length(hairline),
                height: Dimension::length(page.px(14.0)),
            },
            flex_shrink: 0.0,
            ..Style::default()
        },
        Visual::solid(colors.line, 0.0),
        &[],
    )?;
    let capsule_radius = page.px(14.0);
    let capsule = ui.scene().node(
        Style {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::CENTER,
            flex_shrink: 0.0,
            ..Style::default()
        },
        Visual::Box(BoxPaint {
            fill: Some(Fill::Solid(colors.button)),
            border: Some((hairline, colors.line)),
            radius: capsule_radius,
        }),
        &[back, separator, forward],
    )?;
    ui.scene().set_clip(capsule, capsule_radius);
    let title = text(ui, page, settings.page.label(), 15.0, 700)?;
    let height = page.px(TOOLBAR);
    let mut bar_children = vec![capsule, title];
    let scroll_ratio = (scroll_y / page.px(DIVIDER_SCROLL_RANGE)).clamp(0.0, 1.0);
    if scroll_ratio > 0.01 {
        let divider_color = Color {
            a: (f32::from(colors.line.a) * scroll_ratio).round() as u8,
            ..colors.line
        };
        let divider = ui.scene().node(
            Style {
                position: Position::Absolute,
                inset: Rect {
                    left: LengthPercentageAuto::length(0.0),
                    right: LengthPercentageAuto::length(0.0),
                    top: LengthPercentageAuto::auto(),
                    bottom: LengthPercentageAuto::length(0.0),
                },
                size: Size {
                    width: Dimension::auto(),
                    height: Dimension::length(hairline),
                },
                ..Style::default()
            },
            Visual::solid(divider_color, 0.0),
            &[],
        )?;
        bar_children.push(divider);
    }
    ui.scene().node(
        Style {
            position: Position::Absolute,
            inset: Rect {
                left: LengthPercentageAuto::length(0.0),
                right: LengthPercentageAuto::length(0.0),
                top: LengthPercentageAuto::length(0.0),
                bottom: LengthPercentageAuto::auto(),
            },
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::CENTER,
            gap: page.gap(10.0),
            size: Size {
                width: Dimension::auto(),
                height: Dimension::length(height),
            },
            padding: Rect {
                left: LengthPercentage::length(page.px(16.0)),
                right: LengthPercentage::length(page.px(16.0)),
                top: LengthPercentage::length(0.0),
                bottom: LengthPercentage::length(0.0),
            },
            ..Style::default()
        },
        Visual::Box(BoxPaint {
            fill: Some(Fill::Solid(page.palette.window)),
            border: None,
            radius: 0.0,
        }),
        &bar_children,
    )
}

/// 胶囊里的一个箭头；没得翻（`message` 为空）时变淡、点了没反应；可用时带悬停与按下反馈。
fn arrow(
    ui: &mut Ui<Message>,
    page: &Page,
    glyph: Glyph,
    message: Option<Message>,
) -> Result<NodeId, RenderError> {
    let key = ui.key(("toolbar", format!("{glyph:?}")));
    let state = ui.state(key);
    let colors = &page.theme.colors;
    let enabled = message.is_some();
    let color = if enabled {
        colors.text
    } else {
        Color {
            a: (u16::from(colors.secondary.a) * 38 / 100) as u8,
            ..colors.secondary
        }
    };
    let fill = (enabled && (state.hovered || state.pressed)).then_some(if state.pressed {
        colors.pressed
    } else {
        colors.hover
    });
    let (width, height, size) = (page.px(29.0), page.px(28.0), page.px(13.0));
    let icon = ui.scene().node(
        Style {
            size: Size {
                width: Dimension::length(size),
                height: Dimension::length(size),
            },
            flex_shrink: 0.0,
            ..Style::default()
        },
        Visual::Icon {
            icon: Arc::new(glyph),
            size,
            color,
        },
        &[],
    )?;
    let node = ui.scene().node(
        Style {
            size: Size {
                width: Dimension::length(width),
                height: Dimension::length(height),
            },
            justify_content: JustifyContent::CENTER,
            align_items: AlignItems::CENTER,
            flex_shrink: 0.0,
            ..Style::default()
        },
        Visual::Box(BoxPaint {
            fill: fill.map(Fill::Solid),
            border: None,
            radius: 0.0,
        }),
        &[icon],
    )?;
    ui.fade(node, key, page.theme.hover, Easing::Ease);
    let interact = match message {
        Some(message) => Interact::new().on_click(message).cursor(Cursor::Pointer),
        None => Interact::new().disabled(true),
    };
    ui.interact(node, key, interact);
    Ok(node)
}

/// 页标题；下一级页写成「上级 › 本页」，点上级返回。
fn heading(
    ui: &mut Ui<Message>,
    page: &Page,
    size: f32,
    chevron_size: f32,
    gap: f32,
) -> Result<NodeId, RenderError> {
    let current = page.settings.page;
    let Some(parent) = current.parent() else {
        return text(ui, page, current.label(), size, 600);
    };
    let key = ui.key(("breadcrumb", parent));
    let state = ui.state(key);
    let colors = &page.theme.colors;
    let parent_color = if state.hovered || state.pressed {
        colors.text
    } else {
        colors.secondary
    };
    // 放不下时上级的名字缩成「…」，本页的名字保持完整；估得不准时两个名字各自截短，不伸出窗口
    let needed = estimated_width(parent.label(), size)
        + estimated_width(current.label(), size)
        + chevron_size
        + gap * 2.0;
    let parent_label = if needed > page.content_width / page.scale {
        "…"
    } else {
        parent.label()
    };
    let parent_node = ui.scene().node(
        Style {
            flex_shrink: 100.0,
            min_size: Size {
                width: LengthPercentageAuto::length(page.px(size * 0.6)),
                height: LengthPercentageAuto::auto(),
            },
            ..Style::default()
        },
        Visual::Text {
            text: parent_label.to_owned(),
            style: page.theme.text(size, 600, parent_color).truncated(),
        },
        &[],
    )?;
    ui.interact(
        parent_node,
        key,
        Interact::new()
            .on_click(Message::Page(parent))
            .focusable()
            .cursor(Cursor::Pointer),
    );
    let icon_size = page.px(chevron_size);
    let sep = ui.scene().node(
        Style {
            size: Size {
                width: Dimension::length(icon_size),
                height: Dimension::length(icon_size),
            },
            flex_shrink: 0.0,
            ..Style::default()
        },
        Visual::Icon {
            icon: Arc::new(Glyph::Forward),
            size: icon_size,
            color: colors.secondary,
        },
        &[],
    )?;
    let title = ui.scene().node(
        Style {
            flex_shrink: 1.0,
            min_size: Size {
                width: LengthPercentageAuto::length(0.0),
                height: LengthPercentageAuto::auto(),
            },
            ..Style::default()
        },
        Visual::Text {
            text: current.label().to_owned(),
            style: page.theme.text(size, 600, colors.text).truncated(),
        },
        &[],
    )?;
    ui.scene().node(
        Style {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::CENTER,
            gap: page.gap(gap),
            ..Style::default()
        },
        Visual::Group,
        &[parent_node, sep, title],
    )
}

/// 标题大约多宽（点）：汉字一个字号宽，拉丁字母按半个字号。
fn estimated_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| if c.is_ascii() { size * 0.5 } else { size })
        .sum()
}

fn text(
    ui: &mut Ui<Message>,
    page: &Page,
    text: &str,
    size: f32,
    weight: u16,
) -> Result<NodeId, RenderError> {
    ui.scene().node(
        Style::default(),
        Visual::Text {
            text: text.to_owned(),
            style: page.theme.text(size, weight, page.theme.colors.text),
        },
        &[],
    )
}
