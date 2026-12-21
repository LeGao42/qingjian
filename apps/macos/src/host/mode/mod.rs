//! 中 / 英切换：单击 Shift 的边沿检测、激活期模式轮询，与切换时右上角的提示。

mod osd;
mod poller;
mod switch;

pub use osd::ModeOsd;
pub use poller::ModePoller;
pub use switch::ModeSwitch;
