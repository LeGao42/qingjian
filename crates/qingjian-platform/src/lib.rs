//! 平台层共用的、与具体窗口系统无关的部分：配置文件，以及将来 Core 与壳之间的协议类型。
//!
//! 这里的类型必须可序列化：macOS / Linux 上 Core 与壳同进程，Windows 上 Core 在独立
//! Server 进程，同一套类型两边都用。

pub mod aux_schemes;
pub mod candidate_menu;
pub mod code_schemes;
pub mod code_tables;
mod config;
pub mod dirs;
mod error;
pub mod extra_dictionaries;
pub mod glyph_locale;
mod i18n;
pub mod input_indicator;
pub mod logs;
#[cfg(windows)]
pub mod monitor;
#[cfg(windows)]
pub mod pipe;
pub mod placement;
pub mod pronunciations;
pub mod protocol;
pub mod resources;
mod scheme;
pub mod shuangpin_schemes;
mod text_wrap;
mod user_dirs;

pub use config::{
    Appearance, AppsConfig, AutoPhraseConfig, AuxCodeConfig, CHINESE_GLOSS_FILE,
    CLIPBOARD_HISTORY_LIMITS, CUSTOM_PHRASES_FILE, CandidateRenderer, ClipboardConfig,
    ClipboardEdge, CodeRules, CommitKey, CommitKeys, CommitRoute, Config,
    DEFAULT_CLIPBOARD_EXCLUDED_APPS, DEFAULT_DOMAINS, DEFAULT_ENGLISH_CANDIDATES_ON,
    DEFAULT_ENGLISH_CANDIDATES_ON_LINUX, DEFAULT_ENGLISH_CANDIDATES_ON_MACOS,
    DEFAULT_ENGLISH_CANDIDATES_ON_WINDOWS, DEFAULT_KEY_HINT_OPACITY, DEFAULT_PAGE_KEYS,
    DEFAULT_PAGE_SIZE, DEFAULT_SUBSCRIPTION_INTERVAL_DAYS, DEFAULT_THEME, DictSubscription,
    DictSubscriptionKind, DictionariesConfig, EmojiCount, FontSize, GeneralConfig, HighlightKeys,
    KeyCombo, KeyHintMode, LEARNING_LANGUAGE_OFF, LayoutMode, LocalModel, LocalModelConfig,
    LogLevel, MAX_PAGE_SIZE, ModelFilesStamp, Modifiers, NumpadDigit, PAGE_KEY_OPTIONS, PageKeys,
    PreeditMode, QuickSelectKeys, RIME_ICE_AVAILABLE_FILES, RIME_ICE_BRANCH,
    RIME_ICE_DEFAULT_FILES, RIME_ICE_ID, RIME_ICE_LICENSE, RIME_ICE_PATH, RIME_ICE_REPO, Scheme,
    ShiftLetter, ShortcutConfig, SwitchKey, SwitchKeys, ThirdInputMethod, UI_LANGUAGE_DEFAULT,
    UI_LANGUAGE_SYSTEM, UpdateChannel, UpdateConfig, ZhiyiSource, ZhiyiTier, chinese_gloss_path,
    clear_chinese_glossary, export_phrases, export_phrases_tsv, export_settings,
    import_chinese_glossary, import_phrases, import_settings, load_chinese_glossary, load_phrases,
    model_dir_stamp, normalize_remote_url, phrases_path, save_chinese_glossary, scheme_label,
    scheme_name, slot_label, strip_dict_extension,
};
pub use error::ConfigError;
pub use scheme::{PreparedScheme, SchemeMeta, SchemeSlot};
pub use text_wrap::{TRANSLATION_LINE_EMS, TRANSLATION_MAX_LINES, wrap_translation_lines};
pub use user_dirs::UserDirs;
