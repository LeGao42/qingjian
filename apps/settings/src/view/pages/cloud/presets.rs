//! 云服务商预设：主流 OpenAI 兼容服务的地址、推荐快模型，与自定义地址的匹配、密钥脱敏提示。

use crate::i18n::tr;

/// 一家云服务商的预设信息。
#[derive(Debug, Clone, Copy)]
pub struct CloudProvider {
    pub id: &'static str,

    /// 品牌名；需要随界面语言翻译时留空、走 `label_key`。
    brand: Option<&'static str>,

    /// 本地化名称的文案键（`brand` 为空时用）。
    label_key: Option<&'static str>,

    pub base_url: &'static str,

    /// 适合输入法低延迟联想的常用模型，第一项作为切换服务商时的缺省模型。
    pub models: &'static [&'static str],
}

impl CloudProvider {
    pub fn label(&self) -> &'static str {
        match (self.brand, self.label_key) {
            (Some(brand), _) => brand,
            (None, Some(key)) => tr(key),
            (None, None) => self.id,
        }
    }
}

pub const PROVIDERS: &[CloudProvider] = &[
    CloudProvider {
        id: "deepseek",
        brand: Some("DeepSeek"),
        label_key: None,
        base_url: "https://api.deepseek.com",
        models: &["deepseek-flash", "deepseek-chat"],
    },
    CloudProvider {
        id: "openai",
        brand: Some("OpenAI"),
        label_key: None,
        base_url: "https://api.openai.com/v1",
        models: &["gpt-4.1-nano", "gpt-4.1-mini", "gpt-4o-mini"],
    },
    CloudProvider {
        id: "gemini",
        brand: Some("Google Gemini"),
        label_key: None,
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        models: &[
            "gemini-2.5-flash-lite",
            "gemini-2.5-flash",
            "gemini-3.5-flash-lite",
            "gemini-3.1-flash-lite",
        ],
    },
    CloudProvider {
        id: "dashscope",
        brand: None,
        label_key: Some("cloud.provider_dashscope"),
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        models: &["qwen-turbo", "qwen-flash", "qwen-plus"],
    },
    CloudProvider {
        id: "volcengine",
        brand: None,
        label_key: Some("cloud.provider_volcengine"),
        base_url: "https://ark.cn-beijing.volces.com/api/v3",
        models: &["doubao-1-5-lite-32k-250115", "doubao-seed-1-6-flash-250615"],
    },
    CloudProvider {
        id: "zhipu",
        brand: None,
        label_key: Some("cloud.provider_zhipu"),
        base_url: "https://open.bigmodel.cn/api/paas/v4",
        models: &["glm-4.5-air", "glm-4-flash-250414"],
    },
    CloudProvider {
        id: "moonshot",
        brand: None,
        label_key: Some("cloud.provider_moonshot"),
        base_url: "https://api.moonshot.cn/v1",
        models: &["moonshot-v1-8k", "kimi-k2-0711-preview"],
    },
    CloudProvider {
        id: "siliconflow",
        brand: None,
        label_key: Some("cloud.provider_siliconflow"),
        base_url: "https://api.siliconflow.cn/v1",
        models: &["Qwen/Qwen2.5-7B-Instruct", "deepseek-ai/DeepSeek-V3"],
    },
    CloudProvider {
        id: "openrouter",
        brand: Some("OpenRouter"),
        label_key: None,
        base_url: "https://openrouter.ai/api/v1",
        models: &[
            "google/gemini-2.5-flash-lite",
            "openai/gpt-4.1-nano",
            "deepseek/deepseek-chat",
        ],
    },
    CloudProvider {
        id: "ollama",
        brand: None,
        label_key: Some("cloud.provider_ollama"),
        base_url: "http://localhost:11434/v1",
        models: &["qwen2.5:7b", "qwen3:4b", "llama3.2:3b"],
    },
];

/// 按接口地址匹配预设服务商；去首尾空白与末尾斜杠、忽略大小写，DeepSeek 兼容带 `/v1` 的写法。
pub fn match_provider(base_url: &str) -> Option<usize> {
    let normalized = normalize_url(base_url);
    if normalized.is_empty() {
        return None;
    }
    PROVIDERS.iter().position(|provider| {
        let preset = normalize_url(provider.base_url);
        normalized == preset
            || (provider.id == "deepseek" && normalized == "https://api.deepseek.com/v1")
    })
}

/// 服务商下拉框的全部标签：所有预设 + 末尾的「自定义」。
pub fn provider_labels() -> Vec<String> {
    PROVIDERS
        .iter()
        .map(|provider| provider.label().to_owned())
        .chain(std::iter::once(tr("cloud.provider_custom").to_owned()))
        .collect()
}

/// 当前服务商下供下拉挑选的模型列表：已拉取在线列表时把匹配预设的推荐模型排在最前，
/// 其余文本对话模型居中，图像 / 语音 / 实时流 / 向量等非文本补全模型挪到末尾；还没拉取时用当前预设的常用模型。
pub fn model_choices(base_url: &str, fetched: &[String]) -> Vec<String> {
    let preset_models = match_provider(base_url)
        .map(|index| PROVIDERS[index].models)
        .unwrap_or(&[]);
    if fetched.is_empty() {
        return preset_models.iter().map(|&id| id.to_owned()).collect();
    }
    let mut ordered = Vec::with_capacity(fetched.len());
    for &recommended in preset_models {
        if fetched.iter().any(|item| item == recommended) {
            ordered.push(recommended.to_owned());
        }
    }
    for item in fetched {
        if !is_non_chat_model(item) && !ordered.iter().any(|existing| existing == item) {
            ordered.push(item.clone());
        }
    }
    for item in fetched {
        if is_non_chat_model(item) && !ordered.iter().any(|existing| existing == item) {
            ordered.push(item.clone());
        }
    }
    ordered
}

/// 识别图像生成、语音合成、实时音视频、转写与向量模型：输入法联想用不上，排到列表末尾免得挤占视线。
fn is_non_chat_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    [
        "-image",
        "-tts",
        "-live",
        "-transcribe",
        "-audio",
        "embedding",
        "imagen",
        "veo",
        "whisper",
        "dall-e",
        "sora",
        "moderation",
        "rerank",
    ]
    .iter()
    .any(|tag| lower.contains(tag))
}

/// 生成已存密钥的安全脱敏预览（如 `sk-…a9f2`）；太短或含非 ASCII 可见字符时返回 `None`，不泄漏原文。
pub fn mask_key_hint(key: &str) -> Option<String> {
    let key = key.trim();
    if key.len() < 10 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return None;
    }
    let prefix = &key[..3];
    let suffix = &key[key.len() - 4..];
    Some(format!("{prefix}…{suffix}"))
}

fn normalize_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_providers_ignoring_trailing_slash_and_case() {
        assert_eq!(match_provider("https://api.deepseek.com/"), Some(0));
        assert_eq!(match_provider("https://API.DEEPSEEK.COM/v1/"), Some(0));
        assert_eq!(
            match_provider("https://generativelanguage.googleapis.com/v1beta/openai/"),
            Some(2)
        );
        assert_eq!(match_provider("http://localhost:11434/v1"), Some(9));
        assert_eq!(match_provider("https://my-proxy.example.com/v1"), None);
    }

    #[test]
    fn model_choices_prioritize_recommended_models_when_fetched() {
        let fetched = vec![
            "deepseek-chat".to_owned(),
            "deepseek-flash".to_owned(),
            "deepseek-reasoner".to_owned(),
        ];
        assert_eq!(
            model_choices("https://api.deepseek.com", &fetched),
            ["deepseek-flash", "deepseek-chat", "deepseek-reasoner"]
        );
        assert_eq!(
            model_choices("https://api.deepseek.com", &[]),
            ["deepseek-flash", "deepseek-chat"]
        );
        assert!(model_choices("https://custom.example.com/v1", &[]).is_empty());

        let mixed = vec![
            "gemini-3.1-flash-image".to_owned(),
            "gemini-3.1-flash-lite".to_owned(),
            "gemini-3.5-live-translate".to_owned(),
            "gemini-3.5-flash".to_owned(),
        ];
        assert_eq!(
            model_choices("https://custom.example.com/v1", &mixed),
            [
                "gemini-3.1-flash-lite",
                "gemini-3.5-flash",
                "gemini-3.1-flash-image",
                "gemini-3.5-live-translate",
            ]
        );
    }

    #[test]
    fn mask_key_hint_redacts_middle_and_rejects_short_keys() {
        assert_eq!(
            mask_key_hint("sk-1234567890abcdef").as_deref(),
            Some("sk-…cdef")
        );
        assert_eq!(mask_key_hint("short"), None);
        assert_eq!(mask_key_hint("sk-has space 1234"), None);
    }
}
