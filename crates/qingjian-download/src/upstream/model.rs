//! 从知意上游解析出的一条可下载模型元数据（可直接序列化缓存）。

use serde::{Deserialize, Serialize};

use crate::{DirectFile, Install, Item, Repo, Target};

/// 知意上游模型的解析结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpstreamModel {
    pub id: String,

    pub name: String,

    /// 上游 Hugging Face 仓库名（如 `zhiyi-ime/zhiyi-zhen-feather-E25M`）。
    pub repo: String,

    /// 面向展示的版本标识（如 `zhen-feather-1212` 或日期）。
    pub version: String,

    /// 写入 `.release-tag` 的确定性标签（`upstream-<id>-<sha前12位>`）。
    pub tag: String,

    /// 由上游 `config.json` 推导出的最低引擎格式版本（3/4；遇到未知新架构时为 99）。
    pub engine_format: u16,

    pub description: String,

    pub license: String,

    #[serde(default)]
    pub recommended: bool,

    pub bytes: u64,

    pub files: Vec<DirectFile>,
}

impl UpstreamModel {
    /// 生成可供 [`crate::Downloads`] 执行的多文件直接下载目标。
    pub fn target(&self) -> Target {
        Target {
            item: Item::Model(self.id.clone()),
            repo: Repo::Models,
            tag: self.tag.clone(),
            install: Install::DirectFiles {
                install_dir: format!("models/{}", self.id),
                files: self.files.clone(),
            },
        }
    }
}
