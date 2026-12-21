//! 在线词库订阅的增删改、子词库开关与手动同步收尾。

use qingjian_download::subscriptions::{SyncReport, remove_managed_files};
use qingjian_platform::{Config, DictSubscription, DictSubscriptionKind, RIME_ICE_AVAILABLE_FILES};

use super::Settings;
use crate::i18n::tr;
use crate::jobs::dict_sync::DictSyncJob;
use crate::library::{Kind, Library};
use crate::message::FieldId;

impl Settings {
    /// 一键添加雾凇拼音预设订阅并立即拉取（测试等无窗口叫醒句柄的场景只写配置不联网）。
    pub(super) fn add_rime_ice_subscription(&mut self) {
        self.reload();
        let mut list = self.config.dictionaries.subscriptions.clone();
        if list.iter().any(DictSubscription::is_rime_ice) {
            self.sync_subscriptions(Some(qingjian_platform::RIME_ICE_ID));
            return;
        }
        let sub = DictSubscription::rime_ice(tr("dictionaries.sub_rime_ice"));
        let id = sub.id.clone();
        let stems = sub.output_stems();
        list.push(sub);
        if self.write_subscriptions(&list) {
            self.set_stems_disabled(&stems, false);
            if self.waker.is_some() {
                self.sync_subscriptions(Some(&id));
            }
        }
    }

    /// 解析自定义订阅输入框中的链接，添加订阅并触发首次同步。
    pub(super) fn add_subscription_url(&mut self) {
        let raw = self
            .fields
            .get(&FieldId::SubscriptionUrl)
            .map(|edit| edit.text().trim().to_owned())
            .unwrap_or_default();
        if raw.is_empty() {
            return;
        }
        self.reload();
        let mut list = self.config.dictionaries.subscriptions.clone();
        let existing: Vec<&str> = list.iter().map(|sub| sub.id.as_str()).collect();
        let Some(sub) = DictSubscription::from_url(&raw, &existing) else {
            self.notice = Some((
                "dict_subscriptions",
                tr("dictionaries.sub_bad_url").to_owned(),
            ));
            return;
        };
        if list
            .iter()
            .any(|item| item.kind == DictSubscriptionKind::Url && item.url == sub.url)
        {
            self.notice = Some((
                "dict_subscriptions",
                tr("dictionaries.sub_exists").to_owned(),
            ));
            return;
        }
        let id = sub.id.clone();
        let stems = sub.output_stems();
        list.push(sub);
        if self.write_subscriptions(&list) {
            self.set_stems_disabled(&stems, false);
            self.reset_field(FieldId::SubscriptionUrl);
            if self.waker.is_some() {
                self.sync_subscriptions(Some(&id));
            }
        }
    }

    /// 切换一条订阅的启用开关：关闭时同步禁用其产出 `.qj`（保留文件免重下）；重新打开时若缺文件则立即补拉。
    pub(super) fn toggle_subscription(&mut self, id: &str) {
        self.reload();
        let mut list = self.config.dictionaries.subscriptions.clone();
        let Some(sub) = list.iter_mut().find(|sub| sub.id == id) else {
            return;
        };
        sub.enabled = !sub.enabled;
        let enabled = sub.enabled;
        let stems = sub.output_stems();
        if !self.write_subscriptions(&list) {
            return;
        }
        self.set_stems_disabled(&stems, !enabled);
        if enabled && self.waker.is_some() {
            let missing = Kind::Dictionary.user_dir().is_some_and(|dir| {
                stems
                    .iter()
                    .any(|stem| !dir.join(format!("{stem}.qj")).is_file())
            });
            if missing {
                self.sync_subscriptions(Some(id));
            }
        }
    }

    /// 切换多文件仓库订阅中的某一份词库文件：取消勾选立即挪进 `removed/`，新勾选立即拉取。
    pub(super) fn toggle_subscription_file(&mut self, id: &str, file: &str) {
        self.reload();
        let mut list = self.config.dictionaries.subscriptions.clone();
        let Some(sub) = list.iter_mut().find(|sub| sub.id == id) else {
            return;
        };
        if sub.kind != DictSubscriptionKind::GithubDir {
            return;
        }
        let stem = sub.stem_for_file(file);
        let enabled = sub.enabled;
        let added = if let Some(pos) = sub.files.iter().position(|item| item == file) {
            sub.files.remove(pos);
            false
        } else {
            sub.files.push(file.to_owned());
            if sub.is_rime_ice() {
                sub.files.sort_by_key(|name| {
                    RIME_ICE_AVAILABLE_FILES
                        .iter()
                        .position(|known| known == name)
                        .unwrap_or(usize::MAX)
                });
            }
            true
        };
        if !self.write_subscriptions(&list) {
            return;
        }
        if added {
            self.set_stems_disabled(&[stem], false);
            if enabled && self.waker.is_some() {
                self.sync_subscriptions(Some(id));
            }
        } else {
            if let Some(dir) = Kind::Dictionary.user_dir() {
                remove_managed_files(&dir, std::slice::from_ref(&stem));
            }
            self.set_stems_disabled(&[stem], false);
            self.library = Library::scan();
        }
    }

    /// 启动一次手动检查更新或单条订阅更新。
    pub(super) fn sync_subscriptions(&mut self, only_id: Option<&str>) {
        if self.dict_sync.running() {
            return;
        }
        match self.dict_sync.start(
            &self.config.dictionaries.subscriptions,
            only_id,
            self.waker.clone(),
        ) {
            Ok(()) => {
                self.notice = Some((
                    "dict_subscriptions",
                    tr("dictionaries.sub_syncing").to_owned(),
                ));
            }
            Err(error) => {
                self.notice = Some(("dict_subscriptions", error));
            }
        }
    }

    /// 移除一条订阅（点两下确认）：把该订阅管理的 `.qj` 移到 `removed/`、清掉缓存与配置。
    pub(super) fn remove_subscription(&mut self, id: &str, armed: Option<String>) {
        if armed.as_deref() != Some(id) {
            self.sub_remove_armed = Some(id.to_owned());
            return;
        }
        self.reload();
        let mut list = self.config.dictionaries.subscriptions.clone();
        let Some(pos) = list.iter().position(|sub| sub.id == id) else {
            return;
        };
        let removed = list.remove(pos);
        let mut stems = removed.output_stems();
        if let Some(cached) = self.dict_sync.state().entries.get(id) {
            for stem in &cached.files {
                if !stems.contains(stem) {
                    stems.push(stem.clone());
                }
            }
        }
        if !self.write_subscriptions(&list) {
            return;
        }
        if let Some(dir) = Kind::Dictionary.user_dir() {
            remove_managed_files(&dir, &stems);
        }
        self.set_stems_disabled(&stems, false);
        self.dict_sync.forget(id);
        self.library = Library::scan();
    }

    /// 后台同步完成：重新启用本轮更新的主干、重扫词库清单、显示结果摘要。
    pub(super) fn dict_sync_finished(&mut self, report: SyncReport) {
        if !report.imported_stems.is_empty() {
            self.set_stems_disabled(&report.imported_stems, false);
        }
        self.library = Library::scan();
        self.notice = Some(("dict_subscriptions", DictSyncJob::format_report(&report)));
    }

    fn write_subscriptions(&mut self, list: &[DictSubscription]) -> bool {
        if let Err(error) = Config::set_dict_subscriptions(&self.path, list) {
            tracing::error!(%error, "failed to write dictionary subscriptions");
            return false;
        }
        self.reload();
        true
    }

    fn set_stems_disabled(&mut self, stems: &[String], disable: bool) {
        if stems.is_empty() {
            return;
        }
        let mut disabled = self.config.dictionaries.disabled.clone();
        let original_len = disabled.len();
        if disable {
            for stem in stems {
                if !disabled.contains(stem) {
                    disabled.push(stem.clone());
                }
            }
            if disabled.len() != original_len {
                self.write_list("dictionaries", "disabled", &disabled);
            }
        } else {
            disabled.retain(|stem| !stems.contains(stem));
            if disabled.len() != original_len {
                self.write_list("dictionaries", "disabled", &disabled);
            }
        }
    }
}
