//! 菜单与快捷开关动作：只改 config.toml（或触发一次性操作），改完由 apply_config 统一生效。

use super::diagnostics::open_with_system;
use super::*;

impl Host {
    /// 菜单动作。开关类先落盘再热加载，菜单勾选状态永远来自文件里的值。
    pub fn perform(&mut self, action: MenuAction) {
        tracing::info!(?action, "菜单");
        match action {
            MenuAction::TogglePunctuation => self.toggle_punctuation(),
            MenuAction::SelectScheme(index) => {
                if let Some(scheme) = qingjian_platform::Scheme::ALL.get(index).copied()
                    && self.settings.set_value("general", "scheme", scheme.key())
                {
                    self.apply_config(false);
                }
            }
            MenuAction::ToggleCloud => {
                let on = !self.settings.config().predict.enabled;
                if self.settings.set_bool("predict", "enabled", on) {
                    self.apply_config(false);
                }
            }
            MenuAction::OpenSettings => {
                if let Some(app) = settings_app() {
                    open_with_system(&[&app.to_string_lossy()]);
                } else {
                    tracing::warn!("settings app missing from bundle");
                }
            }
            MenuAction::OpenDownload => open_with_system(&[qingjian_update::DOWNLOAD_URL]),
            // 要当前会话的文本客户端，控制器在 menuAction: 里先接走了
            MenuAction::OpenSymbolPanel => {}
        }
    }

    /// 标点切换键：翻转中文模式的全半角标点，落盘后热加载。英文模式一律半角，调用方不在英文模式下调。
    pub fn toggle_punctuation(&mut self) {
        let full_width = !self.settings.config().general.full_width_punctuation;
        tracing::debug!(full_width, "toggle full-width punctuation");
        if self
            .settings
            .set_bool("general", "full_width_punctuation", full_width)
        {
            self.apply_config(false);
        }
    }

    /// 简繁切换键：在简体与上次用的繁体之间切换输出字形，落盘后热加载并保留当前组句。
    pub fn toggle_traditional(&mut self) {
        let current = self.engine.traditional();
        let next = if current == qingjian_core::TraditionalVariant::Off {
            self.settings.config().general.last_traditional()
        } else {
            self.settings
                .set_value("general", "last_traditional", current.key());
            qingjian_core::TraditionalVariant::Off
        };
        tracing::debug!(traditional = next.key(), "toggle traditional output");
        if self
            .settings
            .set_value("general", "traditional_variant", next.key())
        {
            self.apply_config(false);
        }
    }

    /// 朗读当前高亮候选：优先读有音标或拉丁文的首条译词，否则读候选自身（英文候选）。
    pub fn pronounce_highlighted(&self) -> bool {
        let Some(candidate) = self.session.candidate(self.session.highlighted) else {
            return false;
        };
        let translation = self.engine.candidate_translation(&candidate.text);
        let translated = translation
            .as_ref()
            .and_then(|t| t.senses().first())
            .map(|sense| sense.text.trim())
            .filter(|text| !text.is_empty());
        let has_ipa = |word: &str| {
            let lowered = word.to_ascii_lowercase();
            self.engine
                .english_pronunciations()
                .and_then(|table| table.pronunciation(&lowered))
                .is_some()
        };
        let word = translated
            .filter(|w| has_ipa(w))
            .or_else(|| has_ipa(&candidate.text).then_some(candidate.text.as_str()))
            .or_else(|| {
                translated.filter(|w| {
                    w.chars()
                        .any(|c| c.is_ascii_alphabetic() || (0xC0..=0x24F).contains(&(c as u32)))
                })
            });
        if let Some(word) = word {
            tracing::info!(word, "pronounce highlighted candidate");
            speech::speak(word);
        } else {
            tracing::info!(candidate = %candidate.text, "pronounce shortcut: no speakable word");
        }
        true
    }
}

/// 随包的设置程序；直接跑二进制（不在 .app 里）或包里缺它时为 `None`。
fn settings_app() -> Option<std::path::PathBuf> {
    let bundle = objc2_foundation::NSBundle::mainBundle()
        .bundlePath()
        .to_string();
    let app = std::path::Path::new(&bundle).join("Contents/Applications/QingjianSettings.app");
    app.is_dir().then_some(app)
}
