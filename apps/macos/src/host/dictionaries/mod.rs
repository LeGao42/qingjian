//! 附加词库热加载、快照与在线订阅规格转换。

use super::init::user_dict_dirs;
use super::*;

impl Host {
    /// 按当前配置重新加载附加词库（配置变更、设置程序导入 / 移除 / 下载之后）。
    pub fn reload_dictionaries(&mut self) {
        let config = self.settings.config().dictionaries.clone();
        let custom = paths::dicts_dir();
        let downloads = paths::downloaded_dicts_dir();
        let custom_dirs: Vec<&std::path::Path> = custom.iter().map(PathBuf::as_path).collect();
        let download_dirs: Vec<&std::path::Path> = downloads.iter().map(PathBuf::as_path).collect();
        let loaded = extra_dictionaries::load(
            paths::bundled_dicts_dir().as_deref(),
            &custom_dirs,
            &download_dirs,
            &config,
        );
        tracing::info!(count = loaded.len(), "附加词库已装配");
        self.engine.set_extra_dictionaries(loaded);
        self.engine.set_blocked_words(config.blocked.clone());
        self.engine.set_base_words(config.base);
        self.applied_dictionaries = config;
        self.dictionary_files = dictionary_files();
    }
}

/// 用户附加词库（导入的与下载的）的快照，只 stat。
pub(super) fn dictionary_files() -> Vec<(std::path::PathBuf, Option<std::time::SystemTime>, u64)> {
    user_dict_dirs()
        .iter()
        .flat_map(|dir| extra_dictionaries::snapshot(dir))
        .collect()
}

/// 无读音词表的参考词库：随包基础词库加随包领域词库，读不到的跳过。
pub(super) fn reference_dictionaries() -> Vec<qingjian_dictionary::Dictionary> {
    use qingjian_dictionary::Dictionary;
    let mut references = Vec::new();
    let mut read = |path: &std::path::Path| match Dictionary::from_path(path) {
        Ok(dictionary) => references.push(dictionary),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "reference dictionary unreadable")
        }
    };
    if let Ok(base) = paths::resource("dict.qj") {
        read(&base);
    }
    if let Some(dir) = paths::bundled_dicts_dir() {
        for (_, path) in extra_dictionaries::list(&dir) {
            read(&path);
        }
    }
    references
}

/// 把配置里的在线词库订阅转成下载器规格。
pub(super) fn subscription_specs(
    config: &DictionariesConfig,
) -> Vec<qingjian_download::subscriptions::Subscription> {
    use qingjian_download::subscriptions::{Source, Subscription};
    use qingjian_platform::DictSubscriptionKind;

    config
        .subscriptions
        .iter()
        .map(|sub| {
            let source = match sub.kind {
                DictSubscriptionKind::GithubDir => Source::GithubDir {
                    repo: sub.repo.clone(),
                    branch: sub.branch.clone(),
                    path: sub.path.clone(),
                    files: sub.files.clone(),
                },
                DictSubscriptionKind::Url => Source::Url {
                    url: sub.url.clone(),
                },
            };
            Subscription {
                id: sub.id.clone(),
                name: sub.name.clone(),
                enabled: sub.enabled,
                source,
                license: sub.license.clone(),
            }
        })
        .collect()
}
