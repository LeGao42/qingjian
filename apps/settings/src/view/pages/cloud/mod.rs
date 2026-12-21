//! 「云服务」页：云联想（开关、云端词格数、整句补全、生词本整句翻译），服务（服务商预设、接口地址、模型与拉取、密钥、测试连接）。

pub mod presets;

use bamboo_slip::taffy::{AlignItems, FlexDirection, LengthPercentageAuto, NodeId, Size, Style};
use bamboo_slip::{
    Button, RenderError, SettingRow, Stepper, TextField, Ui, Visual, group, section_title,
};

use crate::i18n::{tr, tr_args};
use crate::message::{FieldId, Message, Popup};
use crate::support::Feature;
use crate::view::Page;
use crate::view::parts::actions::with_notice;
use crate::view::parts::controls::{pick, select, toggle_info};

/// 云端词最多补几格。
const MAX_SLOTS: usize = 4;

/// 思考强度选项对应的 `reasoning_effort` 配置值：默认 `none`（最低，模型不支持时自动步进到 `minimal` / `low`）。
const REASONING_VALUES: [&str; 4] = ["none", "minimal", "low", ""];

pub fn cloud(ui: &mut Ui<Message>, page: &Page) -> Result<Vec<NodeId>, RenderError> {
    let theme = &page.theme;
    let predict = &page.settings.config.predict;
    let off = !predict.enabled;
    let mut out = Vec::new();

    let slots = predict.slots.min(MAX_SLOTS);
    let label = if slots == 0 {
        tr("cloud.slots_none").to_owned()
    } else {
        tr_args("cloud.slots", &[("n", &slots)])
    };
    let stepper = Stepper::new(&label)
        .limits(slots > 0, slots < MAX_SLOTS)
        .disabled(off)
        .build(
            ui,
            theme,
            "slots",
            Message::set("predict", "slots", slots.saturating_sub(1) as i64),
            Message::set("predict", "slots", (slots + 1) as i64),
        )?;
    let mut rows = vec![toggle_info(
        ui,
        page,
        tr("cloud.enabled"),
        Some(tr("cloud.enabled_info")),
        ("predict", "enabled"),
        predict.enabled,
        false,
    )?];
    if Feature::CloudRequestControls.here() {
        rows.extend([
            toggle_info(
                ui,
                page,
                tr("cloud.auto"),
                Some(tr("cloud.auto_info")),
                ("predict", "automatic"),
                predict.automatic,
                off,
            )?,
            timing(
                ui,
                page,
                "debounce_ms",
                predict.debounce_ms,
                off || !predict.automatic,
            )?,
            timing(ui, page, "min_interval_ms", predict.min_interval_ms, off)?,
        ]);
    }
    rows.extend([
        SettingRow::new(tr("cloud.cloud_words"))
            .info(if Feature::CloudRequestControls.here() {
                tr("cloud.cloud_words_info")
            } else {
                tr("cloud.cloud_words_info_slots")
            })
            .control(stepper)
            .build(ui, theme)?,
        toggle_info(
            ui,
            page,
            tr("cloud.sentence"),
            Some(tr("cloud.sentence_info")),
            ("predict", "sentence"),
            predict.sentence,
            off,
        )?,
    ]);
    if Feature::VocabularyTranslation.here() {
        rows.push(toggle_info(
            ui,
            page,
            tr("cloud.vocabulary_translation"),
            Some(tr("cloud.vocabulary_translation_info")),
            ("predict", "vocabulary_translation"),
            predict.vocabulary_translation,
            off,
        )?);
    }
    out.push(section_title(ui, theme, tr("cloud.section_prediction"))?);
    out.push(group(ui, theme, &rows)?);

    let service_rows = vec![
        provider_row(ui, page)?,
        base_url_row(ui, page)?,
        model_row(ui, page)?,
        reasoning_effort_row(ui, page)?,
        api_key_row(ui, page)?,
        connection_row(ui, page)?,
    ];
    out.push(section_title(ui, theme, tr("cloud.section_service"))?);
    out.push(group(ui, theme, &service_rows)?);
    Ok(out)
}

/// 服务商预设下拉行：按当前接口地址自动认出预设，否则显示「自定义」。
fn provider_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let base_url = &page.settings.config.predict.base_url;
    let labels = presets::provider_labels();
    let option_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current = presets::match_provider(base_url)
        .map(|index| presets::PROVIDERS[index].label())
        .unwrap_or_else(|| tr("cloud.provider_custom"));
    let control = select(
        ui,
        page,
        Popup::CloudProvider,
        (current, &option_refs),
        170.0,
        false,
    )?;
    SettingRow::new(tr("cloud.provider"))
        .control(control)
        .build(ui, &page.theme)
}

/// 接口地址：全宽输入框，长地址一眼看得全。
fn base_url_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let placeholder = presets::match_provider(&page.settings.config.predict.base_url)
        .map(|index| presets::PROVIDERS[index].base_url)
        .unwrap_or("https://api.deepseek.com");
    let input = stretched_field(ui, page, FieldId::BaseUrl, placeholder, false)?;
    SettingRow::new(tr("cloud.base_url"))
        .stacked()
        .control(input)
        .build(ui, &page.theme)
}

/// 模型：全宽输入 + 右侧「获取模型」按钮，标题右侧挂预设 / 已拉取模型的快捷下拉框。
fn model_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let predict = &page.settings.config.predict;
    let fetched = page.settings.cloud_models.models_for(&predict.base_url);
    let choices = presets::model_choices(&predict.base_url, fetched);
    let choice_refs: Vec<&str> = choices.iter().map(String::as_str).collect();
    let picker_label = if !fetched.is_empty() {
        tr_args("cloud.model_list_count", &[("n", &fetched.len())])
    } else if !choices.is_empty() {
        tr("cloud.model_presets").to_owned()
    } else {
        tr("cloud.model_empty").to_owned()
    };
    let picker = select(
        ui,
        page,
        Popup::CloudModel,
        (&picker_label, &choice_refs),
        140.0,
        choices.is_empty(),
    )?;

    let placeholder = presets::match_provider(&predict.base_url)
        .and_then(|index| presets::PROVIDERS[index].models.first().copied())
        .unwrap_or("deepseek-flash");
    let input = stretched_field(ui, page, FieldId::Model, placeholder, false)?;
    let fetching = page.settings.cloud_models.running();
    let fetch_button = Button::new(if fetching {
        tr("cloud.fetching_models")
    } else {
        tr("cloud.fetch_models")
    })
    .disabled(fetching)
    .build(ui, &page.theme, "fetch-models", Message::FetchCloudModels)?;
    let bar = control_bar(ui, page, input, &[fetch_button])?;

    SettingRow::new(tr("cloud.model"))
        .stacked()
        .accessory(picker)
        .control(bar)
        .build(ui, &page.theme)
}

/// 思考强度：默认压到最低（`none`），不支持关闭或 `minimal` 的模型会在请求时自动步进到允许的最低档。
fn reasoning_effort_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let raw = page
        .settings
        .config
        .predict
        .reasoning_effort
        .trim()
        .to_ascii_lowercase();
    let selected = match raw.as_str() {
        "none" | "auto" | "lowest" => 0,
        "minimal" => 1,
        "low" => 2,
        _ => 3,
    };
    let labels = [
        tr("cloud.reasoning_lowest"),
        tr("cloud.reasoning_minimal"),
        tr("cloud.reasoning_low"),
        tr("cloud.reasoning_default"),
    ];
    let control = pick(
        ui,
        page,
        "cloud-reasoning-effort",
        (&labels, selected),
        false,
        |index| Message::set("predict", "reasoning_effort", REASONING_VALUES[index]),
    )?;
    SettingRow::new(tr("cloud.reasoning_effort"))
        .info(tr("cloud.reasoning_effort_info"))
        .control(control)
        .build(ui, &page.theme)
}

/// API 密钥：状态标签 + 全宽输入框 + 显示/隐藏（不抢焦点）、一键粘贴、两下确认清除。
fn api_key_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let predict = &page.settings.config.predict;
    let saved_in_config = predict
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let resolved = predict.resolve_api_key();
    let placeholder = if let Some(saved) = saved_in_config {
        if let Some(hint) = presets::mask_key_hint(saved) {
            tr_args("cloud.api_key_set_hint", &[("hint", &hint)])
        } else {
            tr("cloud.api_key_set").to_owned()
        }
    } else if resolved.is_some() {
        tr("cloud.api_key_set").to_owned()
    } else {
        tr("cloud.api_key_unset").to_owned()
    };

    let input = stretched_field(
        ui,
        page,
        FieldId::ApiKey,
        &placeholder,
        !page.settings.cloud_key_visible,
    )?;
    let reveal_label = if page.settings.cloud_key_visible {
        tr("cloud.hide_key")
    } else {
        tr("cloud.show_key")
    };
    let mut actions = vec![
        Button::new(reveal_label).keep_focus().build(
            ui,
            &page.theme,
            "toggle-api-key",
            Message::ToggleApiKeyVisibility,
        )?,
        Button::new(tr("cloud.paste_key")).build(
            ui,
            &page.theme,
            "paste-api-key",
            Message::PasteApiKey,
        )?,
    ];
    if saved_in_config.is_some() {
        let clear_label = if page.settings.cloud_key_clear_armed {
            tr("cloud.clear_key_confirm")
        } else {
            tr("cloud.clear_key")
        };
        actions.push(Button::new(clear_label).build(
            ui,
            &page.theme,
            "clear-api-key",
            Message::ClearApiKey,
        )?);
    }
    let bar = control_bar(ui, page, input, &actions)?;

    let mut row = SettingRow::new(tr("cloud.api_key"))
        .info(tr("cloud.api_key_info"))
        .stacked()
        .control(bar);
    if saved_in_config.is_some() {
        row = row.highlight(tr("cloud.key_badge_saved"));
    } else if resolved.is_some() {
        row = row.badge(tr("cloud.key_badge_env"));
    } else {
        row = row.badge(tr("cloud.key_badge_unset"));
    }
    row.build(ui, &page.theme)
}

fn connection_row(ui: &mut Ui<Message>, page: &Page) -> Result<NodeId, RenderError> {
    let running = page.settings.cloud_test.running();
    let button = Button::new(if running {
        tr("cloud.testing")
    } else {
        tr("cloud.test")
    })
    .disabled(running)
    .build(ui, &page.theme, "test-cloud", Message::TestCloud)?;
    with_notice(
        ui,
        page,
        SettingRow::new(tr("cloud.connection")).control(button),
        "cloud",
    )
}

/// 撑满可用宽度的单行输入框；长文字内部水平滚动，不把同行按钮挤出边界。
fn stretched_field(
    ui: &mut Ui<Message>,
    page: &Page,
    id: FieldId,
    placeholder: &str,
    secret: bool,
) -> Result<NodeId, RenderError> {
    let Some(edit) = page.settings.fields.get(&id) else {
        return ui.scene().node(Style::default(), Visual::Group, &[]);
    };
    TextField::new(edit)
        .placeholder(placeholder)
        .secret(secret)
        .stretch()
        .build(
            ui,
            &page.theme,
            ("field", id),
            move |edit| Message::Edit(id, edit),
            Some(Message::Commit(id)),
            Some(Message::Cancel(id)),
        )
}

/// 输入框（占满剩余宽度）+ 右边一排紧凑按钮。
fn control_bar(
    ui: &mut Ui<Message>,
    page: &Page,
    input: NodeId,
    buttons: &[NodeId],
) -> Result<NodeId, RenderError> {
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
    let mut children = Vec::with_capacity(1 + buttons.len());
    children.push(input_wrap);
    children.extend_from_slice(buttons);
    ui.scene().node(
        Style {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::CENTER,
            gap: page.gap(8.0),
            ..Style::default()
        },
        Visual::Group,
        &children,
    )
}

/// 请求节奏用步进控件，沿用 Windows 旧设置的范围；显示已保存的值，不在建页时改写配置。
fn timing(
    ui: &mut Ui<Message>,
    page: &Page,
    key: &'static str,
    value: u64,
    disabled: bool,
) -> Result<NodeId, RenderError> {
    let (title, info, minimum, maximum, step) = match key {
        "debounce_ms" => (
            tr("cloud.debounce"),
            tr("cloud.debounce_info"),
            100,
            10000,
            100,
        ),
        "min_interval_ms" => (
            tr("cloud.min_interval"),
            tr("cloud.min_interval_info"),
            1000,
            60000,
            1000,
        ),
        _ => unreachable!("unknown prediction timing"),
    };
    let label = tr_args("cloud.milliseconds", &[("n", &value)]);
    let control = Stepper::new(&label)
        .limits(value > minimum, value < maximum)
        .disabled(disabled)
        .build(
            ui,
            &page.theme,
            ("predict-timing", key),
            Message::set(
                "predict",
                key,
                value.saturating_sub(step).clamp(minimum, maximum) as i64,
            ),
            Message::set(
                "predict",
                key,
                value.saturating_add(step).clamp(minimum, maximum) as i64,
            ),
        )?;
    SettingRow::new(title)
        .info(info)
        .control(control)
        .build(ui, &page.theme)
}
