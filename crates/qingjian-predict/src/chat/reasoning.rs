//! 推理强度（`reasoning_effort`）与关思考参数的自适应管理：
//! 缺省优先发最低档（`none` / 智谱 `thinking: disabled`）；若模型不支持关闭思考或不支持 `minimal`
//! （如 Gemini 2.5 Pro / 3.x Pro / o3 等），按 `none → minimal → low → 不发` 自动步进到模型接受的最低档并记住，
//! 同时在被迫开启思考时为 `max_tokens` 预留思考预算，避免额度全耗在思考上导致正文为空。

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use serde_json::Value;

use crate::chat::failure::ApiFailure;
use crate::thinking_switch::ThinkingSwitch;

/// 最低思考档（`minimal` / `low`）额外预留的思考 token 空间，避免 `connection_test` 的 32 token 额度被思考吃光。
const LOW_THINKING_HEADROOM: u64 = 1024;

/// 更高档或被迫走模型默认思考时预留的思考 token 空间。
const DEFAULT_THINKING_HEADROOM: u64 = 2048;

/// 推理强度档位（按思考量从低到高排序，最后一项为不发参数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Effort {
    None = 0,
    Minimal = 1,
    Low = 2,
    Medium = 3,
    High = 4,
    XHigh = 5,
    Omitted = 6,
}

impl Effort {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "" => Self::Omitted,
            "none" | "auto" | "lowest" => Self::None,
            "minimal" => Self::Minimal,
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" => Self::XHigh,
            other => {
                tracing::warn!(value = other, "Unknown reasoning_effort; not sending it");
                Self::Omitted
            }
        }
    }

    pub fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::None,
            1 => Self::Minimal,
            2 => Self::Low,
            3 => Self::Medium,
            4 => Self::High,
            5 => Self::XHigh,
            _ => Self::Omitted,
        }
    }

    pub fn as_str(self) -> Option<&'static str> {
        match self {
            Self::None => Some("none"),
            Self::Minimal => Some("minimal"),
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
            Self::XHigh => Some("xhigh"),
            Self::Omitted => None,
        }
    }

    pub fn label(self) -> &'static str {
        self.as_str().unwrap_or("omitted")
    }

    /// 是不是已经明确开启了思考（`none` 与 `omitted` 以外的档位）。
    pub fn thinks(self) -> bool {
        matches!(
            self,
            Self::Minimal | Self::Low | Self::Medium | Self::High | Self::XHigh
        )
    }
}

/// 单个服务的推理强度状态：记住被接口拒绝后自动协商出来的最低可用档位。
pub(super) struct ReasoningControl {
    /// 接口关思考用的参数风格（OpenAI `reasoning_effort` 或智谱 `thinking`）。
    switch: ThinkingSwitch,

    /// 当前生效的档位（[`Effort`] 的 `u8` 编码）。
    effort: AtomicU8,

    /// 是否因为被迫开启思考而需要给 `max_tokens` 留出思考空间。
    headroom: AtomicBool,
}

impl ReasoningControl {
    pub fn new(base_url: &str, configured: &str) -> Self {
        let effort = Effort::parse(configured);
        Self {
            switch: ThinkingSwitch::for_url(base_url),
            effort: AtomicU8::new(effort as u8),
            headroom: AtomicBool::new(effort.thinks()),
        }
    }

    /// 把当前生效的推理强度与必要的思考 token 余量写进请求体；`base_max_tokens` 是调用方要求的原始正文上限。
    pub fn apply(&self, body: &mut Value, base_max_tokens: u32) {
        let effort = Effort::from_u8(self.effort.load(Ordering::Relaxed));
        if let Some(fields) = body.as_object_mut() {
            fields.remove("reasoning_effort");
            fields.remove("thinking");
            if let Some(value) = effort.as_str() {
                fields.insert("reasoning_effort".to_owned(), value.into());
            }
        }
        if effort == Effort::None {
            self.switch.disable(body);
        }
        if self.headroom.load(Ordering::Relaxed)
            && let Some(fields) = body.as_object_mut()
            && fields.contains_key("max_tokens")
        {
            let extra = match effort {
                Effort::Minimal | Effort::Low => LOW_THINKING_HEADROOM,
                _ => DEFAULT_THINKING_HEADROOM,
            };
            fields.insert(
                "max_tokens".to_owned(),
                u64::from(base_max_tokens).saturating_add(extra).into(),
            );
        }
    }

    /// 接口返回 400 / 422 时判断是不是拒绝了当前思考参数或档位；是就自动切到下一档最低可用值并改写请求体。
    pub fn retry(&self, failure: &ApiFailure, body: &mut Value, base_max_tokens: u32) -> bool {
        if !matches!(failure.status, 400 | 422) {
            return false;
        }
        let has_param = body.get("reasoning_effort").is_some() || body.get("thinking").is_some();
        if !has_param {
            return false;
        }
        let current = Effort::from_u8(self.effort.load(Ordering::Relaxed));
        if current == Effort::Omitted {
            return false;
        }

        // 有结构化 `param` 且指向别的字段（如 `temperature`、`max_tokens`）时，绝不越权改写思考参数
        if let Some(param) = failure.param.as_deref()
            && !matches!(
                param.split('.').next(),
                Some("reasoning_effort" | "thinking")
            )
        {
            return false;
        }
        // 没有结构化 `param` 且报错同时点名了别的可选参数（如 `temperature and reasoning_effort`），含糊报错不盲猜
        if failure.param.is_none() && mentions_other_optional_param(&failure.message) {
            return false;
        }

        // 「始终思考，不支持关闭思考」（如 GLM-5 系列）或智谱 `thinking` 字段被拒：摘掉思考开关按模型默认重试
        if failure.rejects_thinking_control()
            || (body.get("thinking").is_some() && rejects_thinking_field(failure))
        {
            self.effort.store(Effort::Omitted as u8, Ordering::Relaxed);
            self.apply(body, base_max_tokens);
            tracing::info!(
                error = %failure.message,
                "Model refuses thinking switch; retrying without thinking control"
            );
            return true;
        }
        if body.get("thinking").is_some() {
            return false;
        }

        // 接口完全不认识 `reasoning_effort` 参数名：直接摘掉，不做无意义档位试探
        if is_unknown_reasoning_param(failure) {
            self.effort.store(Effort::Omitted as u8, Ordering::Relaxed);
            self.apply(body, base_max_tokens);
            tracing::info!(
                error = %failure.message,
                "Endpoint does not recognize reasoning_effort; retrying without it"
            );
            return true;
        }

        if !is_reasoning_value_or_thinking_error(failure) {
            return false;
        }

        let next = next_lowest_effort(current, &failure.message);
        if next == current {
            return false;
        }
        self.effort.store(next as u8, Ordering::Relaxed);
        self.headroom.store(next.thinks(), Ordering::Relaxed);
        self.apply(body, base_max_tokens);
        tracing::info!(
            from = current.label(),
            to = next.label(),
            error = %failure.message,
            "Stepped reasoning_effort to lowest accepted level"
        );
        true
    }
}

/// 根据报错内容选下一个最低可用档：`none` 默认先试 `minimal`，若报错明确只列 `low`（不含 `minimal`）直接跳到 `low`；
/// `minimal` 被拒则试 `low`；`low` 及以上再被拒则去掉参数交给模型默认。
fn next_lowest_effort(current: Effort, message: &str) -> Effort {
    match current {
        Effort::None => {
            if message_lists_low_without_minimal(message) {
                Effort::Low
            } else {
                Effort::Minimal
            }
        }
        Effort::Minimal => Effort::Low,
        Effort::Low | Effort::Medium | Effort::High | Effort::XHigh => Effort::Omitted,
        Effort::Omitted => Effort::Omitted,
    }
}

/// 报错里列出了允许的档位且含 `low`、不含 `minimal`（如 `Supported values are: 'low', 'medium', 'high'`）。
fn message_lists_low_without_minimal(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let lists_options = [
        "supported",
        "allowed",
        "valid",
        "must be",
        "one of",
        "only",
        "expected",
        "请使用",
    ]
    .iter()
    .any(|hint| lower.contains(hint));
    if !lists_options {
        return false;
    }
    let has_low = has_word(&lower, "low");
    let has_minimal = has_word(&lower, "minimal");
    has_low && !has_minimal
}

/// 接口不认识 `reasoning_effort` 字段本身（而不是嫌取值不对）。
fn is_unknown_reasoning_param(failure: &ApiFailure) -> bool {
    let lower = failure.message.to_ascii_lowercase();
    let mentions_field = failure
        .param
        .as_deref()
        .is_some_and(|p| p.split('.').next() == Some("reasoning_effort"))
        || has_word(&lower, "reasoning_effort");
    if !mentions_field {
        return false;
    }
    // 明确说是取值不对或思考模式限制的，不按未知参数直接删掉，走档位步进
    if failure.code.as_deref() == Some("unsupported_value")
        || [
            "invalid value",
            "unsupported value",
            "supported values",
            "must be one of",
            "thinking",
            "minimal",
            "budget",
            "思考",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase))
    {
        return false;
    }
    matches!(
        failure.code.as_deref(),
        Some("unknown_parameter" | "unsupported_parameter")
    ) || [
        "unknown parameter",
        "unrecognized parameter",
        "unrecognized request argument",
        "unsupported parameter",
        "extra_forbidden",
        "extra inputs are not permitted",
        "additional properties are not allowed",
        "未知参数",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}

/// 报错是不是在拒绝 `reasoning_effort` 的取值或思考控制（如 Gemini 报 `Budget 0 is invalid` / `thinking_level` 不支持）。
fn is_reasoning_value_or_thinking_error(failure: &ApiFailure) -> bool {
    if failure
        .param
        .as_deref()
        .is_some_and(|p| matches!(p.split('.').next(), Some("reasoning_effort" | "thinking")))
    {
        return true;
    }
    let lower = failure.message.to_ascii_lowercase();
    [
        "reasoning_effort",
        "reasoning effort",
        "thinking_level",
        "thinking level",
        "thinking_budget",
        "thinking budget",
        "thinking_config",
        "thinking mode",
        "thinking is mandatory",
        "thinking is required",
        "thinking cannot",
        "budget 0",
        "disable thinking",
        "cannot disable",
        "cannot turn off thinking",
        "only works in thinking",
        "must think",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}

fn mentions_other_optional_param(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    ["temperature", "max_tokens", "max_completion_tokens"]
        .iter()
        .any(|field| has_word(&lower, field))
}

fn rejects_thinking_field(failure: &ApiFailure) -> bool {
    if failure
        .param
        .as_deref()
        .is_some_and(|p| p.split('.').next() == Some("thinking"))
    {
        return true;
    }
    let lower = failure.message.to_ascii_lowercase();
    has_word(&lower, "thinking")
        && [
            "unsupported",
            "not supported",
            "does not support",
            "unknown",
            "invalid",
            "not allowed",
            "不支持",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase))
}

fn has_word(lower: &str, needle: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|word| word == needle)
}
