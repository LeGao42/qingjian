//! 在线词库订阅同步的进度通知与汇总报告。

use super::SyncError;

/// 同步过程中的实时进度，供界面显示「正在同步 xxx (2/4)…」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncProgress {
    /// 正在处理的订阅 id。
    pub subscription_id: String,

    /// 正在处理的订阅名。
    pub subscription_name: String,

    /// 正在下载或编译的文件名；检查更新阶段为空。
    pub file: String,

    /// 当前订阅已完成的文件数。
    pub done_files: usize,

    /// 当前订阅总文件数。
    pub total_files: usize,
}

/// 一轮订阅同步的汇总结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// 检查过的订阅条数。
    pub checked: usize,

    /// 实际下载或编译更新过的订阅条数。
    pub updated: usize,

    /// 本轮已是最新、无需下载的订阅条数。
    pub unchanged: usize,

    /// 失败的订阅（展示名与原因）。
    pub failed: Vec<(String, SyncError)>,

    /// 本轮新写入或更新的 `.qj` 主干名列表（不含 `.qj`）。
    pub imported_stems: Vec<String>,
}
