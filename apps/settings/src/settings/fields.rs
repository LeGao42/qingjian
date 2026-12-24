//! 输入框：编辑状态与配置之间的换入、存回。

use bamboo_slip::TextEdit;
use qingjian_core::CustomRule;

use super::Settings;
use crate::i18n::{tr, tr_args};
use crate::message::FieldId;
use crate::view::pages::cloud::presets;

impl Settings {
    pub(super) fn with_fields(mut self) -> Self {
        for id in FieldId::ALL {
            self.reset_field(id);
        }
        self
    }

    /// 输入框换回配置里的值（密钥框总是空的，不显示已存的密钥）。
    pub(super) fn reset_field(&mut self, id: FieldId) {
        let predict = &self.config.predict;
        let value = match id {
            FieldId::BaseUrl => predict.base_url.clone(),
            FieldId::Model => predict.model.clone(),
            FieldId::ApiKey => String::new(),
            FieldId::HalfWidthSymbols => self.config.general.half_width_symbols.clone(),
            FieldId::FuzzyCustom => self.config.fuzzy.custom.join(" "),
            FieldId::PhraseSearch
            | FieldId::LearnedSearch
            | FieldId::BlockedSearch
            | FieldId::GlossSearch
            | FieldId::VocabularySearch
            // 每次都是空的，等一条链接敲完再提交
            | FieldId::SubscriptionUrl => String::new(),
            FieldId::PhraseCode
            | FieldId::PhraseWeight
            | FieldId::PhraseComment
            | FieldId::PhraseText
            | FieldId::BlockedWord
            | FieldId::GlossWord
            | FieldId::GlossText => return,
        };
        self.fields.insert(id, TextEdit::new(value));
    }

    /// 搜索词变了：列出来的行换了一批，原来的选中与页码作废。
    pub(super) fn search_text_changed(&mut self, id: FieldId) {
        match id {
            FieldId::PhraseSearch => self.phrase_table.clear(),
            FieldId::LearnedSearch => self.learned_table.clear(),
            FieldId::BlockedSearch => self.blocked_table.clear(),
            FieldId::GlossSearch => self.gloss_table.clear(),
            FieldId::VocabularySearch => {
                if let Some(vocabulary) = self.vocabulary.as_mut() {
                    vocabulary.page = 0;
                }
            }
            _ => {}
        }
    }

    /// 存一个输入框：没改的不存；清空等于不改，保持半角的符号与自定义模糊音除外（清空就是一个都不要）。
    /// 返回是否成功通过校验（密钥格式有误时返回 `false` 并保留草稿方便用户修改）。
    pub(super) fn commit(&mut self, id: FieldId) -> bool {
        let Some(text) = self
            .fields
            .get(&id)
            .map(|edit| edit.text().trim().to_owned())
        else {
            return true;
        };
        match id {
            FieldId::BaseUrl | FieldId::Model => {
                let current = match id {
                    FieldId::BaseUrl => &self.config.predict.base_url,
                    _ => &self.config.predict.model,
                };
                if !text.is_empty() && text != *current {
                    self.write("predict", id.key(), text);
                    if id == FieldId::BaseUrl {
                        self.cloud_models.clear();
                    }
                }
            }
            // 只留会转全角的标点，存下来的就是生效的
            FieldId::HalfWidthSymbols => {
                let mut symbols = String::new();
                for c in text.chars() {
                    if qingjian_core::punctuation::converts(c) && !symbols.contains(c) {
                        symbols.push(c);
                    }
                }
                if symbols != self.config.general.half_width_symbols {
                    self.write("general", id.key(), symbols);
                }
            }
            FieldId::FuzzyCustom => self.commit_fuzzy_custom(&text),
            FieldId::PhraseCode
            | FieldId::PhraseWeight
            | FieldId::PhraseComment
            | FieldId::PhraseText
            | FieldId::PhraseSearch
            | FieldId::LearnedSearch
            | FieldId::BlockedSearch
            | FieldId::BlockedWord
            | FieldId::GlossSearch
            | FieldId::GlossWord
            | FieldId::GlossText
            | FieldId::VocabularySearch
            | FieldId::SubscriptionUrl => return true,
            FieldId::ApiKey if text.is_empty() => {}
            // 粘贴多了或含非可见 ASCII 时保留草稿，用户点「显示」即可直接删改
            FieldId::ApiKey if text.chars().any(|c| !c.is_ascii_graphic()) => {
                self.notice = Some(("cloud", tr("cloud.bad_key").to_owned()));
                return false;
            }
            FieldId::ApiKey => {
                qingjian_platform::logs::secrets::register(&text);
                self.write("predict", id.key(), text);
                self.cloud_key_visible = false;
                self.cloud_key_clear_armed = false;
                self.notice = Some(("cloud", tr("cloud.key_saved").to_owned()));
            }
        }
        self.reset_field(id);
        true
    }

    /// 发起云服务请求（测试连接、拉取模型）前先补存所有待保存的云服务输入框；密钥草稿非法时返回 `false`。
    pub(super) fn commit_cloud_fields(&mut self) -> bool {
        let mut ok = true;
        for id in [FieldId::BaseUrl, FieldId::Model, FieldId::ApiKey] {
            ok &= self.commit(id);
        }
        ok
    }

    /// 选一个云服务商预设：同步写入接口地址与该服务商的推荐模型，并清空旧接口的模型列表缓存。
    pub(super) fn select_cloud_provider(&mut self, index: usize) {
        self.menu = None;
        let Some(provider) = presets::PROVIDERS.get(index) else {
            return;
        };
        if self.config.predict.base_url != provider.base_url {
            self.write("predict", "base_url", provider.base_url);
            self.cloud_models.clear();
        }
        self.reset_field(FieldId::BaseUrl);
        if let Some(&default_model) = provider.models.first()
            && self.config.predict.model != default_model
        {
            self.write("predict", "model", default_model);
        }
        self.reset_field(FieldId::Model);
    }

    /// 从剪贴板一键粘贴 API 密钥：去掉首尾空白与换行，合法直接保存，非法留进框里方便查看修改。
    pub(super) fn paste_api_key(&mut self) {
        let Some(raw) = bamboo_slip::clipboard_text() else {
            self.notice = Some(("cloud", tr("cloud.clipboard_empty").to_owned()));
            return;
        };
        let cleaned: String = raw.trim().chars().filter(|c| !c.is_control()).collect();
        if cleaned.is_empty() {
            self.notice = Some(("cloud", tr("cloud.clipboard_empty").to_owned()));
            return;
        }
        self.fields.insert(FieldId::ApiKey, TextEdit::new(cleaned));
        let _ = self.commit(FieldId::ApiKey);
    }

    /// 存自定义模糊音：认得出的按规范写法存、去重；删掉的规则从关着的名单里也去掉；认不出的提示一句，不存。
    fn commit_fuzzy_custom(&mut self, text: &str) {
        let (rules, bad) = parse_custom_rules(text);
        let fuzzy = &self.config.fuzzy;
        if rules != fuzzy.custom {
            let off: Vec<String> = fuzzy
                .custom_off
                .iter()
                .filter(|rule| rules.contains(rule))
                .cloned()
                .collect();
            let off_changed = off != fuzzy.custom_off;
            self.write("fuzzy", "custom", toml_edit::Array::from_iter(&rules));
            if off_changed {
                self.write("fuzzy", "custom_off", toml_edit::Array::from_iter(&off));
            }
        }
        if !bad.is_empty() {
            let rules = bad.join(" ");
            self.notice = Some((
                "fuzzy-custom",
                tr_args("input.fuzzy_custom_bad", &[("rules", &rules)]),
            ));
        }
    }
}

/// 输入框里的几条规则：认得出的（规范写法、去重）与认不出的原文。等号两边的空格、全角等号都认，
/// 规则之间空格、逗号、顿号、分号隔开都行。
fn parse_custom_rules(text: &str) -> (Vec<String>, Vec<String>) {
    let mut joined = text.replace('＝', "=");
    while joined.contains(" =") || joined.contains("= ") {
        joined = joined.replace(" =", "=").replace("= ", "=");
    }
    let mut rules = Vec::new();
    let mut bad = Vec::new();
    for item in joined
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、' | ';' | '；'))
        .filter(|item| !item.is_empty())
    {
        match CustomRule::parse(item) {
            Some(rule) if !rules.contains(&rule.text()) => rules.push(rule.text()),
            Some(_) => {}
            None => bad.push(item.to_owned()),
        }
    }
    (rules, bad)
}

#[cfg(test)]
mod tests {
    use super::parse_custom_rules;

    #[test]
    fn custom_rules_are_normalized_and_bad_ones_reported() {
        let (rules, bad) = parse_custom_rules("ian = iang，FA=hua  ian＝iang zh=ang");
        assert_eq!(rules, ["ian=iang", "fa=hua"]);
        assert_eq!(bad, ["zh=ang"]);
    }
}
