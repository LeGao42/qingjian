//! 快捷键与上屏键路由的纯辅助判定：自定义上屏键折算、组合键匹配、以词定字与非美式键盘 Option 翻页识别。

use qingjian_platform::Modifiers;

/// 把 macOS 按键事件折算成 `CommitKeys::route` 认的协议按键（空格 / 回车 / 单符号）。
pub(super) fn macos_commit_key_event(
    key: u16,
    pressed: Modifiers,
    produced: Option<&str>,
) -> qingjian_platform::protocol::KeyEvent {
    let virtual_key = match key {
        49 => 0x20,
        36 | 76 => 0x0D,
        _ => 0,
    };
    let character = produced.and_then(|text| {
        let mut chars = text.chars();
        let ch = chars.next()?;
        chars.next().is_none().then_some(ch)
    });
    qingjian_platform::protocol::KeyEvent::new(
        virtual_key,
        character,
        qingjian_platform::protocol::KeyModifiers {
            ctrl: pressed.control,
            shift: pressed.shift,
            alt: pressed.option,
            win: pressed.command,
            caps: false,
            english_mode: false,
            vietnamese_mode: false,
        },
    )
}

/// 比较修饰键与无修饰主字符是否命中组合键。
pub(super) fn matches_combo(
    combo: qingjian_platform::KeyCombo,
    pressed: Modifiers,
    typed: Option<&str>,
) -> bool {
    pressed == combo.modifiers && typed.and_then(|t| t.chars().next()) == Some(combo.key)
}

/// 以词定字快捷键匹配：原修饰键取首字，叠 Shift 取尾字。
pub(super) fn matches_pick_char(
    combo: qingjian_platform::KeyCombo,
    pressed: Modifiers,
    typed: Option<&str>,
) -> bool {
    let shifted = Modifiers {
        shift: true,
        ..combo.modifiers
    };
    (pressed == combo.modifiers || pressed == shifted)
        && typed.and_then(|t| t.chars().next()) == Some(combo.key)
}

/// 跟随系统键盘布局时，德语等非美式键盘用 `Option + 数字` 输入 `[` / `]`（如 `⌥5` / `⌥6`）；
/// 若生成的字符正是已启用的翻页键，则优先当作翻页键，不被 `⌥ + 数字` 译词快捷键截走。
pub(super) fn option_produced_page_step(
    follow_system_keyboard: bool,
    pressed: Modifiers,
    characters: Option<&str>,
    page_step: impl FnOnce(char) -> Option<isize>,
) -> Option<(char, isize)> {
    if !follow_system_keyboard || !pressed.option || pressed.command || pressed.control {
        return None;
    }
    let mut chars = characters?.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    page_step(c).map(|step| (c, step))
}

#[cfg(test)]
mod tests {
    use qingjian_platform::{CommitKey, CommitKeys, CommitRoute, KeyCombo, Modifiers};

    use super::{
        macos_commit_key_event, matches_combo, matches_pick_char, option_produced_page_step,
    };

    #[test]
    fn macos_commit_key_routing_supports_rebound_space_enter_and_symbol() {
        let swapped = CommitKeys {
            candidate: CommitKey::ENTER,
            raw: CommitKey::Enter { shift: true },
        };
        let enter = macos_commit_key_event(36, Modifiers::default(), Some("\r"));
        let shift_enter = macos_commit_key_event(
            36,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            Some("\r"),
        );
        let space = macos_commit_key_event(49, Modifiers::default(), Some(" "));
        assert_eq!(swapped.route(&enter), CommitRoute::Candidate);
        assert_eq!(swapped.route(&shift_enter), CommitRoute::Raw);
        assert_eq!(swapped.route(&space), CommitRoute::Unbound);

        let symbol = CommitKeys {
            candidate: CommitKey::Symbol(';'),
            raw: CommitKey::ENTER,
        };
        let semi = macos_commit_key_event(41, Modifiers::default(), Some(";"));
        assert_eq!(symbol.route(&semi), CommitRoute::Candidate);
        assert_eq!(symbol.route(&space), CommitRoute::Unbound);
    }

    #[test]
    fn combo_and_pick_char_matching_handles_plain_and_shifted_chords() {
        let single = KeyCombo::SINGLE_CHARS_DEFAULT;
        assert!(matches_combo(single, Modifiers::CONTROL, Some("d")));
        assert!(!matches_combo(single, Modifiers::SHIFT_CONTROL, Some("d")));

        let pick = KeyCombo {
            modifiers: Modifiers::CONTROL,
            key: 'e',
        };
        assert!(matches_pick_char(pick, Modifiers::CONTROL, Some("e")));
        assert!(matches_pick_char(pick, Modifiers::SHIFT_CONTROL, Some("e")));
        assert!(!matches_pick_char(pick, Modifiers::OPTION, Some("e")));
    }

    #[test]
    fn option_produced_page_key_matches_only_when_following_system_keyboard() {
        let opt = Modifiers {
            option: true,
            ..Modifiers::default()
        };
        let lookup = |c| match c {
            '[' => Some(-1),
            ']' => Some(1),
            _ => None,
        };
        assert_eq!(
            option_produced_page_step(true, opt, Some("["), lookup),
            Some(('[', -1))
        );
        assert_eq!(
            option_produced_page_step(true, opt, Some("]"), lookup),
            Some((']', 1))
        );
        assert_eq!(
            option_produced_page_step(true, opt, Some("∞"), lookup),
            None
        );
        assert_eq!(
            option_produced_page_step(false, opt, Some("["), lookup),
            None
        );
    }
}
