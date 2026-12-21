//! 一次请求：请求体与它用的回复格式。

use serde_json::Value;

use crate::reply::{ReplyFormat, ReplySchema};

/// 一次请求：请求体，以及降级回复格式或步进思考档位时要用的形状。由 [`ChatPolicy`](super::ChatPolicy) 造出、改写。
pub struct ChatAttempt {
    pub(super) body: Value,

    /// 调用方要求的原始正文 token 上限（不含思考预留，步进思考档位时按它重算）。
    pub(super) base_max_tokens: u32,

    /// 这次请求的 `response_format` 在哪一级。
    pub(super) format: ReplyFormat,

    pub(super) schema: ReplySchema,
}

impl ChatAttempt {
    /// OpenAI 兼容 `/chat/completions` 的请求体，原样发出去。
    pub fn body(&self) -> &Value {
        &self.body
    }
}
