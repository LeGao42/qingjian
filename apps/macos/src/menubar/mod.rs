//! 系统输入源菜单里的青简条目。
//!
//! 菜单挂在系统自带输入源图标（IMK `menu` 回调）下，不再额外创建第二个状态项图标。
//!
//! 菜单只是配置文件的运行时前端：每个开关点下去先改 `config.toml` 再热加载，不另存一套状态；
//! 手改配置文件与点菜单走的是同一条 [`crate::host::Host::apply_config`] 通路。
//!
//! 动作本身编码在菜单项的 tag 里，由 `menuAction:` 统一派发；[`action_from_sender`]
//! 同时兼容 IMK 转发的字典 sender（带 `IMKCommandMenuItem` 键）和直接的 `NSMenuItem`。

mod action;
mod menu;
mod target;

use objc2::runtime::AnyObject;
use objc2_app_kit::NSMenuItem;
use objc2_foundation::NSDictionary;
use objc2_input_method_kit::kIMKCommandMenuItemName;

pub use action::MenuAction;
pub use menu::InputMenu;

/// 从 `menuAction:` 的 sender 里认出被点的是哪一项。
pub fn action_from_sender(sender: Option<&AnyObject>) -> Option<MenuAction> {
    let sender = sender?;
    let tag = if let Some(item) = sender.downcast_ref::<NSMenuItem>() {
        item.tag()
    } else {
        let info = sender.downcast_ref::<NSDictionary<AnyObject, AnyObject>>()?;
        // SAFETY: 只读 IMK 导出的常量字符串
        let key: &AnyObject = unsafe { kIMKCommandMenuItemName };
        info.objectForKey(key)?.downcast::<NSMenuItem>().ok()?.tag()
    };
    MenuAction::from_tag(tag)
}
