use objc2_foundation::NSInteger;
use qingjian_platform::Scheme;

/// 拼音方案条目的 tag 起点，后面加方案在 [`Scheme::ALL`] 里的下标。
const SCHEME_TAG_BASE: NSInteger = 100;

/// 菜单能触发的动作。编码进 NSMenuItem 的 tag，派发时再解出来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    /// 开关中文模式全角标点（写 `[general] full_width_punctuation`）。
    TogglePunctuation,

    /// 开关云联想（写 `[predict] enabled`）。
    ToggleCloud,

    /// 切换拼音 / 双拼 / 注音方案，值是 [`Scheme::ALL`] 的下标。
    SelectScheme(usize),

    /// 在光标处打开符号面板（控制器处理，要当前会话的文本客户端）。
    OpenSymbolPanel,

    /// 打开设置程序（装在 `Qingjian.app/Contents/Applications/` 里的 `QingjianSettings.app`）。
    OpenSettings,

    /// 打开下载页（菜单里「有新版本」那一行）。
    OpenDownload,
}

impl MenuAction {
    pub fn tag(self) -> NSInteger {
        match self {
            Self::TogglePunctuation => 1,
            Self::ToggleCloud => 2,
            Self::OpenSymbolPanel => 3,
            Self::OpenSettings => 4,
            Self::OpenDownload => 5,
            Self::SelectScheme(index) => SCHEME_TAG_BASE + index as NSInteger,
        }
    }

    pub fn from_tag(tag: NSInteger) -> Option<Self> {
        Some(match tag {
            1 => Self::TogglePunctuation,
            2 => Self::ToggleCloud,
            3 => Self::OpenSymbolPanel,
            4 => Self::OpenSettings,
            5 => Self::OpenDownload,
            _ => {
                let index = usize::try_from(tag.checked_sub(SCHEME_TAG_BASE)?).ok()?;
                (index < Scheme::ALL.len()).then_some(Self::SelectScheme(index))?
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_round_trip() {
        let all = [
            MenuAction::TogglePunctuation,
            MenuAction::ToggleCloud,
            MenuAction::OpenSymbolPanel,
            MenuAction::OpenSettings,
            MenuAction::OpenDownload,
            MenuAction::SelectScheme(0),
            MenuAction::SelectScheme(Scheme::ALL.len() - 1),
        ];
        for action in all {
            assert_eq!(MenuAction::from_tag(action.tag()), Some(action));
        }
        assert_eq!(MenuAction::from_tag(0), None);
        assert_eq!(MenuAction::from_tag(6), None);
        assert_eq!(
            MenuAction::from_tag(SCHEME_TAG_BASE + Scheme::ALL.len() as NSInteger),
            None
        );
        assert_eq!(MenuAction::from_tag(-1), None);
    }
}
