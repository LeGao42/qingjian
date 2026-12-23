use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// 知意模型的检查与下载来源：青简官方仓库（打包镜像，稳定验证）或知意上游仓库（Hugging Face 直连，第一时间获取新版）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ZhiyiSource {
    #[default]
    Official,
    Upstream,
}

impl ZhiyiSource {
    /// 全部取值，按设置页里列出的顺序。
    pub const ALL: [Self; 2] = [Self::Official, Self::Upstream];

    /// 配置文件里的写法。
    pub fn key(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Upstream => "upstream",
        }
    }

    /// 界面上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Official => tr("zhiyi_source.official"),
            Self::Upstream => tr("zhiyi_source.upstream"),
        }
    }
}
