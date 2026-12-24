//! 设置程序启动：配置文件写坏了也要打得开，下线的取值改写成现在的。

use qingjian_platform::{Config, LocalModel};

use super::Settings;

fn temp_config(name: &str, text: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("qingjian-settings-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, text).unwrap();
    path
}

/// 语法错、类型错都按缺省值打开并记下错误，文件原样不动；每页都建得出来（顶上多一条提示）。
#[test]
fn a_broken_config_still_opens_with_defaults() {
    for (name, text) in [
        ("syntax", "[general\npage_size = 5\n"),
        ("type", "[general]\npage_size = \"五\"\n"),
    ] {
        let path = temp_config(name, text);
        let settings = Settings::load(path.clone());
        assert!(settings.config_error.is_some(), "{name}");
        assert_eq!(settings.config, Config::default(), "{name}");
        let _ = crate::view::index(&settings);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "{name}");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn retired_zhiwei_is_rewritten_on_start() {
    let path = temp_config("zhiwei", "[model]\nenabled = true\nname = \"zhiwei\"\n");
    let settings = Settings::load(path.clone());
    assert!(settings.config_error.is_none());
    assert_eq!(settings.config.model.name, LocalModel::Tongbian);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("name = \"tongbian\"")
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn auto_phrase_controls_write_shared_settings_and_are_searchable() {
    use crate::message::Message;
    use bamboo_slip::App;

    let path = temp_config("auto-phrase", "");
    let mut settings = Settings::load(path.clone());
    settings.update(Message::set("auto_phrase", "enabled", false));
    settings.update(Message::set("auto_phrase", "max_chars", 10_i64));
    assert!(!settings.config.auto_phrase.enabled);
    assert_eq!(settings.config.auto_phrase.max_chars, 10);
    assert_eq!(
        Config::load(&path).unwrap().auto_phrase,
        settings.config.auto_phrase
    );
    let index = crate::view::index(&settings);
    assert_eq!(
        index
            .iter()
            .any(|entry| entry.title == crate::i18n::tr("input.auto_phrase")),
        crate::support::Feature::Schemes.here()
    );
    assert_eq!(
        index
            .iter()
            .any(|entry| entry.title == crate::i18n::tr("input.auto_phrase_length")),
        crate::support::Feature::Schemes.here()
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// 设置开着时候选右键往配置里加的屏蔽词，在设置页再删一条之后还在。
#[test]
fn blocked_words_keep_entries_added_outside_the_settings_page() {
    use crate::message::Message;
    use bamboo_slip::App;

    let path = temp_config("blocked", "[dictionaries]\nblocked = [\"优惠券\"]\n");
    let mut settings = Settings::load(path.clone());
    let added_by_menu = ["优惠券".to_owned(), "代金券".to_owned()];
    Config::set_array(&path, "dictionaries", "blocked", &added_by_menu).unwrap();
    settings.update(Message::DeleteBlockedDirect(vec![0]));
    assert_eq!(
        Config::load(&path).unwrap().dictionaries.blocked,
        ["代金券"]
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// 切主题时把旧版 `[general] font` 迁到原主题名下，新主题回到「跟随主题」，切回原主题仍记住原字体。
#[test]
fn per_theme_font_migrates_legacy_and_remembers_each_theme() {
    use crate::message::Message;
    use bamboo_slip::App;

    let path = temp_config(
        "per-theme-font",
        "[general]\ntheme = \"qingjian\"\nfont = \"Maple Mono NF CN\"\n",
    );
    let mut settings = Settings::load(path.clone());
    assert_eq!(settings.config.active_font(), "Maple Mono NF CN");

    // 切去像素主题：旧全局 font 迁到 qingjian，像素主题回到「跟随主题」
    settings.update(Message::set("general", "theme", "retro-pixel"));
    assert_eq!(settings.config.general.font, "");
    assert_eq!(settings.config.active_font(), "");
    assert_eq!(
        settings.config.font_for_theme("qingjian"),
        "Maple Mono NF CN"
    );

    // 像素主题单独选一款字体，再切回 qingjian 与樱花各自独立记忆
    settings.update(Message::SetThemeFont("Helvetica".to_owned()));
    assert_eq!(settings.config.active_font(), "Helvetica");

    settings.update(Message::set("general", "theme", "qingjian"));
    assert_eq!(settings.config.active_font(), "Maple Mono NF CN");

    settings.update(Message::set("general", "theme", "sakura"));
    assert_eq!(settings.config.active_font(), "");

    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// 云服务页：切服务商预设同步地址与模型；非法密钥保留草稿方便点显示修改；清除密钥需点两下确认。
#[test]
fn cloud_service_presets_bad_key_draft_and_two_step_clear() {
    use crate::message::{FieldId, Message};
    use bamboo_slip::{App, Edit, TextInput};

    let path = temp_config("cloud-ux", "");
    let mut settings = Settings::load(path.clone());

    // 切到 Google Gemini 预设：地址、模型与输入框同步更新
    settings.update(Message::SelectCloudProvider(2));
    assert_eq!(
        settings.config.predict.base_url,
        "https://generativelanguage.googleapis.com/v1beta/openai"
    );
    assert_eq!(settings.config.predict.model, "gemini-2.5-flash-lite");
    assert_eq!(
        settings.fields.get(&FieldId::BaseUrl).unwrap().text(),
        "https://generativelanguage.googleapis.com/v1beta/openai"
    );
    assert_eq!(
        settings.fields.get(&FieldId::Model).unwrap().text(),
        "gemini-2.5-flash-lite"
    );

    // 含空格的密钥不保存，并保留草稿供用户切换显示后修改
    settings.update(Message::Edit(
        FieldId::ApiKey,
        Edit::Text(TextInput::Insert("Bearer sk-demo".to_owned())),
    ));
    settings.update(Message::Commit(FieldId::ApiKey));
    assert!(settings.config.predict.api_key.is_none());
    assert_eq!(
        settings.fields.get(&FieldId::ApiKey).unwrap().text(),
        "Bearer sk-demo"
    );
    settings.update(Message::ToggleApiKeyVisibility);
    assert!(settings.cloud_key_visible);

    // 改成合法密钥后提交保存、清空草稿并自动隐藏
    settings.update(Message::Edit(FieldId::ApiKey, Edit::SelectLine(0)));
    settings.update(Message::Edit(
        FieldId::ApiKey,
        Edit::Text(TextInput::Insert("sk-demo-1234567890".to_owned())),
    ));
    settings.update(Message::Commit(FieldId::ApiKey));
    assert_eq!(
        settings.config.predict.api_key.as_deref(),
        Some("sk-demo-1234567890")
    );
    assert_eq!(settings.fields.get(&FieldId::ApiKey).unwrap().text(), "");
    assert!(!settings.cloud_key_visible);

    // 清除密钥需要点两下确认
    settings.update(Message::ClearApiKey);
    assert!(settings.cloud_key_clear_armed);
    assert_eq!(
        settings.config.predict.api_key.as_deref(),
        Some("sk-demo-1234567890")
    );
    settings.update(Message::ClearApiKey);
    assert!(!settings.cloud_key_clear_armed);
    assert!(settings.config.predict.resolve_api_key().is_none());

    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// 在线词库订阅：雾凇拼音一键添加与子词库勾选、开关联动 disabled、自定义链接规范化、移除需两下确认。
#[test]
fn dictionary_subscriptions_manage_preset_files_custom_urls_and_two_step_remove() {
    use crate::message::{FieldId, Message};
    use bamboo_slip::{App, Edit, TextInput};
    use qingjian_platform::{DictSubscriptionKind, RIME_ICE_ID};

    let path = temp_config("dict-subs", "");
    let mut settings = Settings::load(path.clone());

    // 1. 一键添加雾凇拼音预设（4 个默认子词库）
    settings.update(Message::AddRimeIceSubscription);
    assert_eq!(settings.config.dictionaries.subscriptions.len(), 1);
    let rime = &settings.config.dictionaries.subscriptions[0];
    assert_eq!(rime.id, RIME_ICE_ID);
    assert_eq!(
        rime.files,
        [
            "base.dict.yaml",
            "ext.dict.yaml",
            "others.dict.yaml",
            "8105.dict.yaml"
        ]
    );

    // 2. 勾选 tencent.dict.yaml，再取消 others.dict.yaml
    settings.update(Message::ToggleSubscriptionFile(
        RIME_ICE_ID.to_owned(),
        "tencent.dict.yaml".to_owned(),
    ));
    assert_eq!(
        settings.config.dictionaries.subscriptions[0].files,
        [
            "base.dict.yaml",
            "ext.dict.yaml",
            "others.dict.yaml",
            "8105.dict.yaml",
            "tencent.dict.yaml",
        ]
    );
    settings.update(Message::ToggleSubscriptionFile(
        RIME_ICE_ID.to_owned(),
        "others.dict.yaml".to_owned(),
    ));
    assert_eq!(
        settings.config.dictionaries.subscriptions[0].files,
        [
            "base.dict.yaml",
            "ext.dict.yaml",
            "8105.dict.yaml",
            "tencent.dict.yaml",
        ]
    );

    // 3. 关闭订阅开关：产出主干记入 disabled；重新打开时从 disabled 移出
    settings.update(Message::ToggleSubscription(RIME_ICE_ID.to_owned()));
    assert!(!settings.config.dictionaries.subscriptions[0].enabled);
    assert!(
        settings
            .config
            .dictionaries
            .disabled
            .contains(&"rime-ice-base".to_owned())
    );
    settings.update(Message::ToggleSubscription(RIME_ICE_ID.to_owned()));
    assert!(settings.config.dictionaries.subscriptions[0].enabled);
    assert!(
        !settings
            .config
            .dictionaries
            .disabled
            .contains(&"rime-ice-base".to_owned())
    );

    // 4. 非法自定义链接拒收；合法 GitHub blob 链接自动换成 raw 直链
    settings.update(Message::Edit(
        FieldId::SubscriptionUrl,
        Edit::Text(TextInput::Insert(
            "http://insecure.example.com/a.tsv".to_owned(),
        )),
    ));
    settings.update(Message::AddSubscriptionUrl);
    assert_eq!(settings.config.dictionaries.subscriptions.len(), 1);
    assert!(settings.notice.is_some());

    settings.update(Message::Edit(FieldId::SubscriptionUrl, Edit::SelectLine(0)));
    settings.update(Message::Edit(
        FieldId::SubscriptionUrl,
        Edit::Text(TextInput::Insert(
            "https://github.com/demo/dicts/blob/main/tech.dict.yaml".to_owned(),
        )),
    ));
    settings.update(Message::AddSubscriptionUrl);
    assert_eq!(settings.config.dictionaries.subscriptions.len(), 2);
    let custom = &settings.config.dictionaries.subscriptions[1];
    assert_eq!(custom.kind, DictSubscriptionKind::Url);
    assert_eq!(
        custom.url,
        "https://raw.githubusercontent.com/demo/dicts/main/tech.dict.yaml"
    );

    // 5. 移除订阅需点两下确认
    let custom_id = custom.id.clone();
    settings.update(Message::RemoveSubscription(custom_id.clone()));
    assert_eq!(
        settings.sub_remove_armed.as_deref(),
        Some(custom_id.as_str())
    );
    assert_eq!(settings.config.dictionaries.subscriptions.len(), 2);
    settings.update(Message::RemoveSubscription(custom_id));
    assert!(settings.sub_remove_armed.is_none());
    assert_eq!(settings.config.dictionaries.subscriptions.len(), 1);

    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// 切换知意模型来源会写回配置，且模型来源与内建引擎行均可被设置页搜索索引到。
#[test]
fn zhiyi_model_source_persists_and_is_searchable() {
    use crate::message::Message;
    use bamboo_slip::App;
    use qingjian_platform::ZhiyiSource;

    let path = temp_config("zhiyi-source", "");
    let mut settings = Settings::load(path.clone());
    assert_eq!(settings.config.model.zhiyi_source, ZhiyiSource::Official);

    settings.update(Message::set("model", "zhiyi_source", "upstream"));
    assert_eq!(settings.config.model.zhiyi_source, ZhiyiSource::Upstream);
    assert_eq!(
        Config::load(&path).unwrap().model.zhiyi_source,
        ZhiyiSource::Upstream
    );

    let index = crate::view::index(&settings);
    assert_eq!(
        index
            .iter()
            .any(|entry| entry.title == crate::i18n::tr("experimental.model_source")),
        crate::support::Feature::ExperimentalModels.here()
    );
    assert_eq!(
        index
            .iter()
            .any(|entry| entry.title == crate::i18n::tr("experimental.zhiyi_engine")),
        crate::support::Feature::ExperimentalModels.here()
    );

    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// 下一级页的前进后退按浏览历史走；搜索索引能搜到下一级页与里面的设置项，且不重复列总页导航行。
#[test]
fn words_subpages_support_history_and_search() {
    use crate::message::Message;
    use crate::page_id::PageId;
    use bamboo_slip::App;

    let path = temp_config("words-subpages", "");
    let mut settings = Settings::load(path.clone());

    assert_eq!(PageId::Phrases.parent(), Some(PageId::Words));
    assert_eq!(PageId::Dictionaries.parent(), Some(PageId::Words));
    assert_eq!(PageId::ChineseGloss.parent(), Some(PageId::Words));
    assert_eq!(PageId::Words.parent(), None);

    // 浏览历史：Input -> Words -> Phrases -> Back(Words) -> Forward(Phrases)
    settings.update(Message::Page(PageId::Words));
    settings.update(Message::Page(PageId::Phrases));
    assert_eq!(settings.page, PageId::Phrases);
    settings.update(Message::Back);
    assert_eq!(settings.page, PageId::Words);
    settings.update(Message::Forward);
    assert_eq!(settings.page, PageId::Phrases);

    // 历史为空时在下一级页点返回，回到上级总页
    settings.back.clear();
    settings.forward.clear();
    settings.update(Message::Back);
    assert_eq!(settings.page, PageId::Words);
    settings.update(Message::Forward);
    assert_eq!(settings.page, PageId::Phrases);

    // 搜索索引包含下一级页本身与页内项，但不把总页上的入口行重复登记
    let index = crate::view::index(&settings);
    let phrases_hits: Vec<_> = index
        .iter()
        .filter(|entry| entry.title == PageId::Phrases.label())
        .collect();
    assert_eq!(phrases_hits.len(), 1);
    assert_eq!(phrases_hits[0].page, PageId::Phrases);
    assert!(
        index
            .iter()
            .any(|entry| entry.page == PageId::ChineseGloss && entry.key.is_none())
    );
    assert!(index.iter().any(|entry| {
        entry.page == PageId::Dictionaries && entry.title == crate::i18n::tr("dictionaries.import")
    }));

    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
