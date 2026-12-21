use qingjian_core::PredictionKind;

use super::*;

const DEEPSEEK: &str = "https://api.deepseek.com";

fn request() -> PredictionRequest {
    PredictionRequest {
        sequence: 7,
        manual: false,
        kind: PredictionKind::Compose,
        before: "今天".into(),
        after: String::new(),
        pinyin: "tian'qi".into(),
        letters: "tianqi".into(),
        syllables: 2,
        candidates: vec!["天气".into()],
        guess: "天气".into(),
        max_items: 4,
        want_sentence: true,
        text: String::new(),
        source_language: String::new(),
        target_language: String::new(),
    }
}

#[test]
fn prediction_body_carries_the_shared_prompt_and_turns_thinking_off() {
    let policy = ChatPolicy::new(DEEPSEEK, " deepseek-flash ", "none");
    let request = request();
    let attempt = policy.prediction(&request);
    let body = attempt.body();
    assert_eq!(body["model"], "deepseek-flash");
    assert_eq!(body["messages"][0]["content"], prompt::SYSTEM_PROMPT);
    assert_eq!(
        body["messages"][1]["content"],
        prompt::user_prompt(&request)
    );
    assert_eq!(body["max_tokens"], MAX_TOKENS);
    assert_eq!(body["reasoning_effort"], "none");
    assert_eq!(body["response_format"], json!({ "type": "json_object" }));
}

/// 回归 #287 Bug 1：温度上到线上不能带 f32→f64 的精度尾巴。
#[test]
fn temperature_is_sent_with_at_most_two_decimals() {
    let policy = ChatPolicy::new(DEEPSEEK, "m", "none");
    let body = policy.connection_test().body().clone();
    assert_eq!(body["temperature"].as_f64(), Some(0.3));
    assert_eq!(body["temperature"].to_string(), "0.3");
}

#[test]
fn zhipu_hosts_disable_thinking_with_their_own_field() {
    let policy = ChatPolicy::new("https://open.bigmodel.cn/api/paas/v4", "glm", "none");
    let body = policy.connection_test().body().clone();
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("reasoning_effort").is_none());
    assert!(
        ChatPolicy::new(DEEPSEEK, "m", "")
            .connection_test()
            .body()
            .get("reasoning_effort")
            .is_none()
    );
}

#[test]
fn reasoning_effort_parses_known_values_and_ignores_the_rest() {
    use crate::chat::reasoning::Effort;

    assert_eq!(Effort::parse("none").as_str(), Some("none"));
    assert_eq!(Effort::parse("auto").as_str(), Some("none"));
    assert_eq!(Effort::parse(" High ").as_str(), Some("high"));
    assert!(Effort::parse("").as_str().is_none());
    assert!(Effort::parse("maximum").as_str().is_none());
}

#[test]
fn unsupported_none_and_minimal_step_up_to_lowest_accepted_effort_with_headroom() {
    let gemini = "https://generativelanguage.googleapis.com/v1beta/openai";
    let policy = ChatPolicy::new(gemini, "gemini-3.1-pro-preview", "none");
    let mut attempt = policy.connection_test();
    assert_eq!(attempt.body()["reasoning_effort"], "none");
    assert_eq!(attempt.body()["max_tokens"], 32);

    // 1. 拒绝 none（Gemini Budget 0 报错）：自动步进到 minimal 并留出思考余量
    let budget_zero = ApiFailure::from_http(
        400,
        r#"{"error":{"message":"Budget 0 is invalid. This model only works in thinking mode."}}"#,
    );
    assert!(policy.retry(&mut attempt, &budget_zero));
    assert_eq!(attempt.body()["reasoning_effort"], "minimal");
    assert_eq!(attempt.body()["max_tokens"], 32 + 1024);

    // 2. 该模型也不支持 minimal：继续步进到 low（不重复叠加 max_tokens）
    let no_minimal = ApiFailure::from_http(
        400,
        r#"{"error":{"message":"Unsupported value: 'minimal' is not supported for reasoning_effort.","param":"reasoning_effort","code":"unsupported_value"}}"#,
    );
    assert!(policy.retry(&mut attempt, &no_minimal));
    assert_eq!(attempt.body()["reasoning_effort"], "low");
    assert_eq!(attempt.body()["max_tokens"], 32 + 1024);

    // 后续请求直接发 low，不再先踩 none/minimal 的 400
    let next = policy.connection_test();
    assert_eq!(next.body()["reasoning_effort"], "low");
    assert_eq!(next.body()["max_tokens"], 32 + 1024);

    // 3. 若接口明确列出仅支持 low/medium/high（不含 minimal），直接从 none 一步跳到 low
    let direct = ChatPolicy::new(gemini, "gemini-2.5-pro", "none");
    let mut direct_attempt = direct.connection_test();
    let lists_low = ApiFailure::from_http(
        400,
        r#"{"error":{"message":"Invalid value for reasoning_effort. Supported values are: 'low', 'medium', 'high'.","param":"reasoning_effort"}}"#,
    );
    assert!(direct.retry(&mut direct_attempt, &lists_low));
    assert_eq!(direct_attempt.body()["reasoning_effort"], "low");

    // 4. 若服务端根本不认识 reasoning_effort 参数名，直接摘掉
    let legacy = ChatPolicy::new("https://legacy.example.com/v1", "custom", "none");
    let mut legacy_attempt = legacy.connection_test();
    let unknown_param = ApiFailure::from_http(
        400,
        r#"{"error":{"message":"Unknown parameter: 'reasoning_effort'.","param":"reasoning_effort","code":"unknown_parameter"}}"#,
    );
    assert!(legacy.retry(&mut legacy_attempt, &unknown_param));
    assert!(legacy_attempt.body().get("reasoning_effort").is_none());
    assert_eq!(legacy_attempt.body()["max_tokens"], 32);
}

/// 回归 #287 Bug 2：始终思考模型拒绝关思考时，两类关思考参数都摘掉，之后的请求也不再带。
#[test]
fn thinking_rejection_strips_both_switches_and_is_remembered() {
    let policy = ChatPolicy::new("https://open.bigmodel.cn/api/paas/v4", "glm-5.3", "none");
    let mut attempt = policy.connection_test();
    let failure = ApiFailure::from_http(
        400,
        r#"{"error":{"message":"该模型始终思考，不支持关闭思考；请使用 low、high 或 max。","code":"1210"}}"#,
    );
    assert!(policy.retry(&mut attempt, &failure));
    assert!(attempt.body().get("thinking").is_none());
    assert!(attempt.body().get("reasoning_effort").is_none());
    assert_eq!(attempt.body()["temperature"], 0.3);
    assert!(policy.connection_test().body().get("thinking").is_none());
}

#[test]
fn format_rejections_step_down_and_stop_at_unconstrained() {
    let policy = ChatPolicy::new("http://localhost:1234/v1", "local", "");
    let mut attempt = policy.prediction(&request());
    let failure = ApiFailure::from_http(
        400,
        r#"{"error":"'response_format.type' must be 'json_schema' or 'text'"}"#,
    );
    assert!(policy.retry(&mut attempt, &failure));
    assert_eq!(attempt.body()["response_format"]["type"], "json_schema");
    assert!(policy.retry(&mut attempt, &failure));
    assert!(attempt.body().get("response_format").is_none());
    assert!(!policy.retry(&mut attempt, &failure));
    assert!(
        policy
            .prediction(&request())
            .body()
            .get("response_format")
            .is_none()
    );
}

#[test]
fn account_and_server_failures_are_not_retried() {
    let policy = ChatPolicy::new(DEEPSEEK, "m", "none");
    let mut attempt = policy.connection_test();
    for (status, body) in [
        (401, "bad key"),
        (402, "Insufficient Balance"),
        (429, "slow down"),
        (500, "oops"),
    ] {
        assert!(!policy.retry(&mut attempt, &ApiFailure::from_http(status, body)));
    }
}

#[test]
fn content_tolerates_odd_gateways_and_tells_empty_from_cut_off() {
    let policy = ChatPolicy::new(DEEPSEEK, "m", "none");
    // role 在 choice 上、service_tier 取值不标准都不影响取正文
    let odd = json!({
        "service_tier": "asap",
        "choices": [{ "message": { "content": "```json\n{\"sentence\":\"hi\"}\n```" }, "role": "assistant" }]
    });
    assert_eq!(policy.content(&odd).unwrap(), r#"{"sentence":"hi"}"#);
    let thinking =
        json!({ "choices": [{ "message": { "content": "" }, "finish_reason": "length" }] });
    assert_eq!(policy.content(&thinking), Err(ReplyError::BudgetExhausted));
    assert_eq!(
        policy.content(&json!({ "choices": [] })),
        Err(ReplyError::Empty)
    );
}
