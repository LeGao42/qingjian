//! 记住接口明确拒绝的可选参数；每次降级都改变请求，后续请求直接使用兼容写法。

use std::sync::atomic::{AtomicU8, Ordering};

use serde_json::Value;

use crate::chat::failure::ApiFailure;

const COMPLETION_TOKENS: u8 = 1;
const TEMPERATURE: u8 = 2;

/// 新 token 字段把推理也算在上限内；保留调用方额度，并预留有限的推理空间。
const REASONING_TOKENS: u64 = 4096;

const PARAMETERS: [(&str, u8); 2] = [
    ("max_tokens", COMPLETION_TOKENS),
    ("temperature", TEMPERATURE),
];

#[derive(Default)]
pub(super) struct RequestParameters {
    rejected: AtomicU8,
}

impl RequestParameters {
    pub fn apply(&self, body: &mut Value) {
        let Some(fields) = body.as_object_mut() else {
            return;
        };
        let rejected = self.rejected.load(Ordering::Relaxed);
        if rejected & COMPLETION_TOKENS != 0
            && let Some(tokens) = fields.get("max_tokens").and_then(Value::as_u64)
        {
            fields.remove("max_tokens");
            fields.insert(
                "max_completion_tokens".to_owned(),
                tokens.saturating_add(REASONING_TOKENS).into(),
            );
        }
        for (field, flag) in &PARAMETERS[1..] {
            if rejected & flag != 0 {
                fields.remove(*field);
            }
        }
    }

    pub fn reject(&self, error: &ApiFailure, body: &mut Value) -> bool {
        if !matches!(error.status, 400 | 422) {
            return false;
        }
        let message = error.message.to_lowercase();
        let unsupported = matches!(
            error.code.as_deref(),
            Some("unsupported_parameter" | "unknown_parameter" | "unsupported_value")
        ) || [
            "unsupported",
            "not supported",
            "does not support",
            "unknown parameter",
            "unrecognized parameter",
            "not allowed",
            "not permitted",
            "invalid option",
            "不支持",
            "未知参数",
        ]
        .iter()
        .any(|phrase| message.contains(phrase));
        if !unsupported {
            return false;
        }
        let parameter = if let Some(parameter) = error.param.as_deref() {
            // thinking.type 这类子字段被拒时，去掉整个可选对象。
            PARAMETERS
                .iter()
                .find(|(field, _)| parameter.split('.').next() == Some(*field))
        } else {
            // 没有结构化字段时，若报错同时点名多个可选参数（含 reasoning_effort / thinking），含糊报错不盲猜。
            let all_mentioned = ["max_tokens", "temperature", "reasoning_effort", "thinking"]
                .iter()
                .filter(|field| {
                    body.get(**field).is_some()
                        && message
                            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                            .any(|word| word == **field)
                })
                .count();
            if all_mentioned != 1 {
                return false;
            }
            PARAMETERS.iter().find(|(field, _)| {
                body.get(*field).is_some()
                    && message
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .any(|word| word == *field)
            })
        };
        let Some((parameter, flag)) = parameter else {
            return false;
        };
        if *parameter == "max_tokens" {
            let plain = message.replace(['\'', '"', '`'], "");
            let field_rejected = matches!(
                error.code.as_deref(),
                Some("unsupported_parameter" | "unknown_parameter")
            ) || [
                "unsupported parameter",
                "unknown parameter",
                "unrecognized parameter",
                "max_tokens is not supported",
                "max_tokens is unsupported",
                "max_completion_tokens",
            ]
            .iter()
            .any(|phrase| plain.contains(phrase));
            if !field_rejected {
                return false;
            }
        }
        if body.get(*parameter).is_none() {
            return false;
        }
        self.rejected.fetch_or(*flag, Ordering::Relaxed);
        self.apply(body);
        true
    }
}
