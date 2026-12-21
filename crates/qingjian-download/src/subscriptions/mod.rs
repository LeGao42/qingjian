//! 在线词库订阅：拉取远程 Rime / TSV / QJ 词库并编译为 `.qj` 落盘，支持周期性自动检查更新。

mod checker;
mod error;
mod progress;
mod spec;
mod state;
mod sync;

#[cfg(test)]
mod tests;

pub use checker::SubscriptionChecker;
pub use error::SyncError;
pub use progress::{SyncProgress, SyncReport};
pub use spec::{Endpoints, Source, Subscription};
pub use state::{EntryState, STATE_FILE, SyncState};
pub use sync::{remove_managed_files, sync_subscriptions};
