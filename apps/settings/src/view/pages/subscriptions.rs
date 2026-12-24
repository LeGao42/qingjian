//! 「在线词库订阅」页：自动检查周期、手动检查更新、雾凇拼音一键订阅与子词库勾选、自定义远程链接订阅。

use std::time::{Duration, UNIX_EPOCH};

use bamboo_slip::taffy::{
    AlignItems, Dimension, FlexDirection, FlexWrap, LengthPercentage, LengthPercentageAuto, NodeId,
    Rect, Size, Style,
};
use bamboo_slip::{Button, Checkbox, RenderError, SettingRow, TextField, Ui, Visual, group};
use qingjian_platform::{DictSubscription, DictSubscriptionKind, RIME_ICE_AVAILABLE_FILES};

use crate::i18n::{tr, tr_args};
use crate::message::{FieldId, Message};
use crate::stats::compact;
use crate::view::Page;
use crate::view::parts::actions::with_notice;
use crate::view::parts::controls::{pick, switch};
use crate::view::parts::lists::fetched_time;

/// 自动检查周期选项（天）：每天、每 7 天、仅手动。
const INTERVAL_DAYS: [u32; 3] = [1, 7, 0];

pub fn subscriptions(ui: &mut Ui<Message>, page: &Page) -> Result<Vec<NodeId>, RenderError> {
    let theme = &page.theme;
    let config = &page.settings.config.dictionaries;
    let mut rows = Vec::new();

    rows.push(interval_row(ui, page)?);
    rows.push(check_now_row(ui, page)?);

    let has_rime_ice = config
        .subscriptions
        .iter()
        .any(DictSubscription::is_rime_ice);
    if !has_rime_ice {
        rows.push(rime_ice_preset_row(ui, page)?);
    }

    for sub in &config.subscriptions {
        rows.push(subscription_row(ui, page, sub)?);
    }

    if let Some(row) = custom_url_row(ui, page)? {
        rows.push(row);
    }

    Ok(vec![group(ui, theme, &rows)?])
}

/// Unix 秒时间戳写成本机时区的时间。
fn unix_time(secs: u64) -> String {
    fetched_time(UNIX_EPOCH + Duration::from_secs(secs))
}

/// 自动检查周期（每天 / 每 7 天 / 仅手动）。
fn interval_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let days = page.settings.config.dictionaries.subscription_interval_days;
    let selected = match days {
        0 => 2,
        1 => 0,
        _ => 1,
    };
    let labels = [
        tr("dictionaries.sub_interval_daily"),
        tr("dictionaries.sub_interval_weekly"),
        tr("dictionaries.sub_interval_manual"),
    ];
    let control = pick(
        ui,
        page,
        "dict-sub-interval",
        (&labels, selected),
        false,
        |index| {
            Message::set(
                "dictionaries",
                "subscription_interval_days",
                i64::from(INTERVAL_DAYS[index]),
            )
        },
    )?;
    SettingRow::new(tr("dictionaries.sub_auto_check"))
        .info(tr("dictionaries.sub_auto_check_info"))
        .control(control)
        .build(ui, &page.theme)
}

/// 手动「立即检查更新」行，带上次检查时间、实时进度与操作反馈提示。
fn check_now_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let theme = &page.theme;
    let sync = &page.settings.dict_sync;
    let running = sync.running();
    let has_enabled = page
        .settings
        .config
        .dictionaries
        .subscriptions
        .iter()
        .any(|sub| sub.enabled);

    let detail = if running {
        match sync.progress() {
            Some(progress) if !progress.file.is_empty() => tr_args(
                "dictionaries.sub_progress_file",
                &[
                    ("name", &progress.subscription_name),
                    ("file", &progress.file),
                    ("done", &(progress.done_files + 1)),
                    ("total", &progress.total_files.max(1)),
                ],
            ),
            Some(progress) => tr_args(
                "dictionaries.sub_progress",
                &[
                    ("name", &progress.subscription_name),
                    ("done", &(progress.done_files + 1)),
                    ("total", &progress.total_files.max(1)),
                ],
            ),
            None => tr("dictionaries.sub_syncing").to_owned(),
        }
    } else if sync.state().checked_at > 0 {
        tr_args(
            "dictionaries.sub_last_checked",
            &[("time", &unix_time(sync.state().checked_at))],
        )
    } else {
        tr("dictionaries.sub_never_checked").to_owned()
    };

    let button = Button::new(if running {
        tr("dictionaries.sub_checking_button")
    } else {
        tr("dictionaries.sub_check_button")
    })
    .disabled(running || !has_enabled)
    .build(ui, theme, "dict-sub-sync", Message::SyncSubscriptions(None))?;

    with_notice(
        ui,
        page,
        SettingRow::new(tr("dictionaries.sub_check_now"))
            .detail(&detail)
            .control(button),
        "dict_subscriptions",
    )
}

/// 未添加雾凇拼音时的预设快捷入口：一键添加默认 4 个词库并立即同步。
fn rime_ice_preset_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let running = page.settings.dict_sync.running();
    let button = Button::new(tr("dictionaries.sub_rime_ice_add"))
        .disabled(running)
        .build(
            ui,
            &page.theme,
            "dict-sub-add-rime-ice",
            Message::AddRimeIceSubscription,
        )?;
    SettingRow::new(tr("dictionaries.sub_rime_ice_title"))
        .detail(tr("dictionaries.sub_rime_ice_desc"))
        .control(button)
        .build(ui, &page.theme)
}

/// 一条已配置的在线词库订阅：名称、同步状态、开关、单条更新与两下确认移除。
fn subscription_row(
    ui: &mut Ui<Message>,
    page: &Page,
    sub: &DictSubscription,
) -> Result<NodeId, RenderError> {
    let theme = &page.theme;
    let running = page.settings.dict_sync.running();
    let detail = subscription_status(page, sub);
    let armed = page.settings.sub_remove_armed.as_deref() == Some(sub.id.as_str());

    let toggle = switch(page, sub.enabled).build(
        ui,
        theme,
        ("dict-sub-toggle", sub.id.as_str()),
        Message::ToggleSubscription(sub.id.clone()),
    )?;
    let update = Button::new(tr("dictionaries.sub_update_one"))
        .disabled(running || !sub.enabled)
        .build(
            ui,
            theme,
            ("dict-sub-update", sub.id.as_str()),
            Message::SyncSubscriptions(Some(sub.id.clone())),
        )?;
    let remove = Button::new(if armed {
        tr("dictionaries.sub_remove_confirm")
    } else {
        tr("dictionaries.sub_remove")
    })
    .disabled(running)
    .build(
        ui,
        theme,
        ("dict-sub-remove", sub.id.as_str()),
        Message::RemoveSubscription(sub.id.clone()),
    )?;

    let controls = ui.scene().node(
        Style {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::CENTER,
            gap: page.gap(8.0),
            ..Style::default()
        },
        Visual::Group,
        &[update, remove, toggle],
    )?;

    let header = SettingRow::new(&sub.name)
        .id(&sub.id)
        .detail(&detail)
        .control(controls)
        .build(ui, theme)?;
    if sub.kind != DictSubscriptionKind::GithubDir {
        return Ok(header);
    }
    let grid = file_grid(ui, page, sub)?;
    ui.scene().node(
        Style {
            flex_direction: FlexDirection::Column,
            ..Style::default()
        },
        Visual::Group,
        &[header, grid],
    )
}

/// 多文件仓库订阅的子词库两列勾选网格。
fn file_grid(
    ui: &mut Ui<Message>,
    page: &Page,
    sub: &DictSubscription,
) -> Result<NodeId, RenderError> {
    let running = page.settings.dict_sync.running();
    let available: Vec<String> = if sub.is_rime_ice() {
        let mut items: Vec<String> = RIME_ICE_AVAILABLE_FILES
            .iter()
            .map(|file| (*file).to_owned())
            .collect();
        for file in &sub.files {
            if !items.contains(file) {
                items.push(file.clone());
            }
        }
        items
    } else {
        sub.files.clone()
    };

    let mut cells = Vec::new();
    for file in available {
        let checked = sub.files.iter().any(|item| item == &file);
        let label = file_label(sub, &file);
        let checkbox = Checkbox::new(checked, &label).disabled(running).build(
            ui,
            &page.theme,
            ("dict-sub-file", sub.id.as_str(), file.as_str()),
            Message::ToggleSubscriptionFile(sub.id.clone(), file.clone()),
        )?;
        cells.push(ui.scene().node(
            Style {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::CENTER,
                size: Size {
                    width: Dimension::percent(0.5),
                    height: Dimension::auto(),
                },
                ..Style::default()
            },
            Visual::Group,
            &[checkbox],
        )?);
    }

    let gap = LengthPercentage::length(page.px(10.0));
    ui.scene().node(
        Style {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            gap: Size {
                width: LengthPercentage::length(0.0),
                height: gap,
            },
            padding: Rect {
                top: LengthPercentage::length(page.px(2.0)),
                bottom: LengthPercentage::length(page.px(14.0)),
                left: LengthPercentage::length(0.0),
                right: LengthPercentage::length(0.0),
            },
            ..Style::default()
        },
        Visual::Group,
        &cells,
    )
}

/// 添加自定义远程词库链接：全宽输入框 + 右侧「添加」按钮。
fn custom_url_row(ui: &mut Ui<Message>, page: &Page) -> Result<Option<NodeId>, RenderError> {
    let Some(edit) = page.settings.fields.get(&FieldId::SubscriptionUrl) else {
        return Ok(None);
    };
    let theme = &page.theme;
    let running = page.settings.dict_sync.running();
    let input = TextField::new(edit)
        .placeholder(tr("dictionaries.sub_add_placeholder"))
        .stretch()
        .build(
            ui,
            theme,
            ("field", FieldId::SubscriptionUrl),
            |edit| Message::Edit(FieldId::SubscriptionUrl, edit),
            Some(Message::AddSubscriptionUrl),
            Some(Message::Cancel(FieldId::SubscriptionUrl)),
        )?;
    let input_wrap = ui.scene().node(
        Style {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_direction: FlexDirection::Column,
            min_size: Size {
                width: LengthPercentageAuto::length(0.0),
                height: LengthPercentageAuto::auto(),
            },
            ..Style::default()
        },
        Visual::Group,
        &[input],
    )?;
    let add = Button::new(tr("dictionaries.sub_add_button"))
        .disabled(running)
        .build(ui, theme, "dict-sub-add-url", Message::AddSubscriptionUrl)?;
    let bar = ui.scene().node(
        Style {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::CENTER,
            gap: page.gap(8.0),
            ..Style::default()
        },
        Visual::Group,
        &[input_wrap, add],
    )?;
    SettingRow::new(tr("dictionaries.sub_add_custom"))
        .info(tr("dictionaries.sub_add_custom_info"))
        .stacked()
        .control(bar)
        .build(ui, theme)
        .map(Some)
}

fn subscription_status(page: &Page, sub: &DictSubscription) -> String {
    let Some(entry) = page.settings.dict_sync.state().entries.get(&sub.id) else {
        return tr("dictionaries.sub_status_not_synced").to_owned();
    };
    if let Some(error) = &entry.last_error {
        return tr_args("dictionaries.sub_status_failed", &[("error", error)]);
    }
    if entry.synced_at == 0 {
        return tr("dictionaries.sub_status_not_synced").to_owned();
    }
    let time = unix_time(entry.synced_at);
    let rev = entry.short_revision();
    let mut text = if rev.is_empty() {
        tr_args("dictionaries.sub_status_synced", &[("time", &time)])
    } else {
        tr_args(
            "dictionaries.sub_status_synced_rev",
            &[("rev", &rev), ("time", &time)],
        )
    };
    if entry.entries_count > 0 {
        let count = match compact(entry.entries_count as u64) {
            Some((number, unit)) => {
                tr_args("lists.entries_large", &[("n", &number), ("unit", &unit)])
            }
            None => tr_args("lists.entries", &[("n", &entry.entries_count)]),
        };
        text.push_str(" · ");
        text.push_str(&count);
    }
    text
}

fn file_label(sub: &DictSubscription, file: &str) -> String {
    if sub.is_rime_ice() {
        let key = match file {
            "base.dict.yaml" => Some("dictionaries.sub_file_base"),
            "ext.dict.yaml" => Some("dictionaries.sub_file_ext"),
            "others.dict.yaml" => Some("dictionaries.sub_file_others"),
            "8105.dict.yaml" => Some("dictionaries.sub_file_8105"),
            "tencent.dict.yaml" => Some("dictionaries.sub_file_tencent"),
            _ => None,
        };
        if let Some(key) = key {
            return tr(key).to_owned();
        }
    }
    file.to_owned()
}
