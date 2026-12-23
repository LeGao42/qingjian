//! 直接下载模式（[`crate::Install::DirectFiles`]）中的单个文件描述。

use serde::{Deserialize, Serialize};

/// 从上游模型仓库直接下载并校验的单个文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectFile {
    /// 写入目标目录的单段文件名（如 `model.safetensors`）。
    pub name: String,

    /// 多个镜像的完整下载地址（按序尝试，失败自动切换下一个）。
    pub urls: Vec<String>,

    /// 预期文件字节数，用于进度汇报与防截断/超限校验。
    pub bytes: u64,

    /// 可选 SHA-256（小写十六进制）；Hugging Face LFS 文件提供精确哈希。
    #[serde(default)]
    pub sha256: Option<String>,
}
