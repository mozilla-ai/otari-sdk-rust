use futures::StreamExt;
use otari::types::RerankParams;
use otari::{
    rerank, Batch, BatchRequestItem, BatchResult, BatchStatus, CompletionOptions, Config,
    CreateBatchParams, ListBatchesOptions, Message, Otari, OtariError, RerankOptions,
};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

mod common;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn platform_config(base: &str) -> Config {
    Config {
        api_key: None,
        api_base: Some(base.to_string()),
        extra: [
            ("platform_mode".to_string(), "true".to_string()),
            ("platform_token".to_string(), "tk_test_token".to_string()),
        ]
        .into(),
    }
}

fn non_platform_config(base: &str, key: &str) -> Config {
    Config {
        api_key: Some(key.to_string()),
        api_base: Some(base.to_string()),
        extra: Default::default(),
    }
}

fn chat_completion_json() -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-abc123",
        "object": "chat.completion",
        "created": 1_700_000_000_i64,
        "model": "openai:gpt-4o-mini",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "Hello! How can I help you?"
            },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 8,
            "total_tokens": 18
        }
    })
}

fn streaming_sse_body() -> String {
    [
        r#"data: {"id":"chatcmpl-1","object":"chat.completion.chunk","created":1700000000,"model":"openai:gpt-4o-mini","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]}"#,
        r#"data: {"id":"chatcmpl-1","object":"chat.completion.chunk","created":1700000000,"model":"openai:gpt-4o-mini","choices":[{"index":0,"delta":{"content":"Hello"},"finish_reason":null}]}"#,
        r#"data: {"id":"chatcmpl-1","object":"chat.completion.chunk","created":1700000000,"model":"openai:gpt-4o-mini","choices":[{"index":0,"delta":{"content":"!"},"finish_reason":null}]}"#,
        r#"data: {"id":"chatcmpl-1","object":"chat.completion.chunk","created":1700000000,"model":"openai:gpt-4o-mini","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
        "data: [DONE]",
        "",
    ]
    .join("\n\n")
}

fn simple_params() -> otari::CompletionParams {
    otari::CompletionParams::new("openai:gpt-4o-mini", vec![Message::user("hello")])
}

// ---------------------------------------------------------------------------
// Configuration / auth mode tests
// ---------------------------------------------------------------------------

#[test]
fn gateway_requires_api_base() {
    let config = Config::default();
    let result = Otari::from_config(config);
    assert!(result.is_err());
}

#[test]
fn gateway_platform_mode_explicit() {
    let config = Config {
        api_key: None,
        api_base: Some("http://example.com".to_string()),
        extra: [
            ("platform_mode".to_string(), "true".to_string()),
            ("platform_token".to_string(), "tk_abc".to_string()),
        ]
        .into(),
    };
    let gw = Otari::from_config(config).unwrap();
    assert!(gw.is_platform_mode());
}

#[test]
fn gateway_platform_mode_requires_token() {
    let config = Config {
        api_key: None,
        api_base: Some("http://example.com".to_string()),
        extra: [("platform_mode".to_string(), "true".to_string())].into(),
    };
    let result = Otari::from_config(config);
    assert!(result.is_err());
}

#[test]
fn gateway_non_platform_mode_with_api_key() {
    let config = non_platform_config("http://example.com", "my-key");
    let gw = Otari::from_config(config).unwrap();
    assert!(!gw.is_platform_mode());
}

#[test]
fn gateway_non_platform_mode_no_key_is_ok() {
    let config = Config {
        api_key: None,
        api_base: Some("http://example.com".to_string()),
        extra: [("platform_mode".to_string(), "false".to_string())].into(),
    };
    let gw = Otari::from_config(config).unwrap();
    assert!(!gw.is_platform_mode());
}

#[test]
fn gateway_strips_trailing_slash_from_api_base() {
    let config = Config {
        api_key: None,
        api_base: Some("http://example.com/".to_string()),
        extra: [("platform_mode".to_string(), "false".to_string())].into(),
    };
    let _gw = Otari::from_config(config).unwrap();
    // If this doesn't panic, the trailing slash was handled.
}

// ---------------------------------------------------------------------------
// Header verification tests (wiremock)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn platform_mode_sends_authorization_header() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .and(header("Authorization", "Bearer tk_test_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(chat_completion_json()))
        .expect(1)
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let result = gw.completion(simple_params()).await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn sends_user_agent_header() {
    // The hosted gateway's edge rejects requests with no User-Agent (403),
    // so every request must carry one. The mock only matches when the
    // expected User-Agent is present, so a missing/empty UA fails the call.
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .and(header(
            "user-agent",
            concat!("otari-rust/", env!("CARGO_PKG_VERSION")),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(chat_completion_json()))
        .expect(1)
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let result = gw.completion(simple_params()).await;
    assert!(result.is_ok(), "expected success, got: {result:?}");
}

#[tokio::test]
async fn non_platform_mode_sends_otari_key_header() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .and(header("Otari-Key", "Bearer my-api-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(chat_completion_json()))
        .expect(1)
        .mount(&server)
        .await;

    let gw = Otari::from_config(non_platform_config(&server.uri(), "my-api-key")).unwrap();
    let result = gw.completion(simple_params()).await;
    assert!(result.is_ok());
}

// ---------------------------------------------------------------------------
// Completion tests (wiremock)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn completion_parses_response() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(chat_completion_json()))
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let completion = gw.completion(simple_params()).await.unwrap();

    assert_eq!(completion.id, "chatcmpl-abc123");
    assert_eq!(completion.content(), Some("Hello! How can I help you?"));
    assert_eq!(completion.finish_reason(), Some("stop"));
    assert_eq!(completion.usage.unwrap().total_tokens, 18);
}

#[tokio::test]
async fn completion_with_reasoning() {
    let server = MockServer::start().await;

    let body = serde_json::json!({
        "id": "id",
        "object": "chat.completion",
        "created": 0_i64,
        "model": "model",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "42",
                "reasoning_content": "Let me think about this..."
            },
            "finish_reason": "stop"
        }]
    });

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let completion = gw.completion(simple_params()).await.unwrap();
    assert_eq!(completion.reasoning(), Some("Let me think about this..."));
}

#[tokio::test]
async fn completion_with_tool_calls() {
    let server = MockServer::start().await;

    let body = serde_json::json!({
        "id": "id",
        "object": "chat.completion",
        "created": 0_i64,
        "model": "model",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {
                        "name": "get_weather",
                        "arguments": "{\"city\":\"Paris\"}"
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let completion = gw.completion(simple_params()).await.unwrap();
    let tc = completion.tool_calls().unwrap();
    assert_eq!(tc.len(), 1);
    assert_eq!(tc[0].function.name, "get_weather");
    assert_eq!(completion.finish_reason(), Some("tool_calls"));
}

// ---------------------------------------------------------------------------
// Streaming tests (wiremock)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn streaming_returns_all_chunks() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(streaming_sse_body(), "text/event-stream"),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let stream = gw.completion_stream(simple_params()).await.unwrap();
    let chunks: Vec<_> = stream.collect().await;

    assert_eq!(chunks.len(), 4);

    // Accumulate content
    let content: String = chunks
        .iter()
        .filter_map(|c| c.as_ref().ok())
        .filter_map(|c| c.content())
        .collect();
    assert_eq!(content, "Hello!");

    // Last chunk has finish_reason
    let last = chunks.last().unwrap().as_ref().unwrap();
    assert_eq!(last.finish_reason(), Some("stop"));
}

async fn collect_chat_stream(body: String) -> Vec<Result<otari::ChatCompletionChunk, OtariError>> {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let stream = gw.completion_stream(simple_params()).await.unwrap();
    stream.collect().await
}

#[tokio::test]
async fn streaming_clean_close_before_done_is_truncation_error() {
    // The connection closes cleanly after the content chunks, before any
    // finish_reason and before [DONE].
    let body = [
        r#"data: {"id":"c1","choices":[{"index":0,"delta":{"content":"Hel"},"finish_reason":null}]}"#,
        r#"data: {"id":"c1","choices":[{"index":0,"delta":{"content":"lo"},"finish_reason":null}]}"#,
        "",
    ]
    .join("\n\n");

    let items = collect_chat_stream(body).await;

    assert_eq!(items.len(), 3, "expected both chunks and a terminal error");
    assert!(items[0].is_ok() && items[1].is_ok());
    match &items[2] {
        Err(OtariError::Streaming { message, .. }) => {
            assert!(
                message.contains("truncated"),
                "unexpected message: {message}"
            );
        }
        other => panic!("expected a truncation error, got {other:?}"),
    }
}

#[tokio::test]
async fn streaming_finish_reason_without_done_ends_cleanly() {
    // Some OpenAI-compatible servers omit [DONE]; a finish_reason already
    // marks the completion as complete.
    let body = [
        r#"data: {"id":"c1","choices":[{"index":0,"delta":{"content":"Hi"},"finish_reason":null}]}"#,
        r#"data: {"id":"c1","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
        "",
    ]
    .join("\n\n");

    let items = collect_chat_stream(body).await;

    assert_eq!(items.len(), 2);
    assert!(
        items.iter().all(Result::is_ok),
        "unexpected error: {items:?}"
    );
}

#[tokio::test]
async fn streaming_gateway_error_event_is_surfaced() {
    // The gateway reports a mid-stream failure as an error event, then [DONE].
    let body = [
        r#"data: {"id":"c1","choices":[{"index":0,"delta":{"content":"Hel"},"finish_reason":null}]}"#,
        r#"data: {"error":{"message":"An error occurred during streaming","type":"server_error"}}"#,
        "data: [DONE]",
        "",
    ]
    .join("\n\n");

    let items = collect_chat_stream(body).await;

    assert_eq!(
        items.len(),
        2,
        "expected the chunk and the error: {items:?}"
    );
    assert!(items[0].is_ok());
    match &items[1] {
        Err(OtariError::Streaming { message, .. }) => {
            assert_eq!(&**message, "An error occurred during streaming");
        }
        other => panic!("expected a streaming error, got {other:?}"),
    }
}

#[tokio::test]
async fn streaming_gateway_error_event_without_message_ends_stream() {
    let body = [
        r#"data: {"error":{"message":null,"debug":"internal metadata"}}"#,
        r#"data: {"id":"c1","choices":[{"index":0,"delta":{"content":"late chunk"},"finish_reason":null}]}"#,
        "",
    ]
    .join("\n\n");

    let items = collect_chat_stream(body).await;

    assert_eq!(items.len(), 1, "expected a terminal error: {items:?}");
    match &items[0] {
        Err(OtariError::Streaming { message, .. }) => {
            assert_eq!(&**message, "An error occurred during streaming");
        }
        other => panic!("expected a streaming error, got {other:?}"),
    }
}

/// Serve one chunked SSE frame, then close without the terminating chunk.
///
/// The truncated chunked body is what makes the client report a transport
/// error rather than a clean end of stream.
async fn sse_then_abort(events: &'static str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = socket.read(&mut buf).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                    Transfer-Encoding: chunked\r\n\r\n";
        let _ = socket.write_all(head.as_bytes()).await;
        let _ = socket
            .write_all(format!("{:x}\r\n{events}\r\n", events.len()).as_bytes())
            .await;
        let _ = socket.flush().await;
    });

    format!("http://{addr}")
}

#[tokio::test]
async fn streaming_connect_failure_does_not_retry() {
    // A port nothing listens on, so the connection is refused rather than answered.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    drop(listener);

    let gw = Otari::from_config(platform_config(&dead)).unwrap();

    // Bounded, so an unlimited reconnect loop fails the test instead of hanging it.
    let opened = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        gw.completion_stream(simple_params()),
    )
    .await;

    let Ok(Err(_)) = opened else {
        panic!("expected a refused connection to fail once, not reconnect");
    };
}

#[tokio::test]
async fn streaming_mid_stream_drop_ends_the_stream() {
    let base = sse_then_abort(concat!(
        r#"data: {"id":"c1","choices":[{"index":0,"delta":{"content":"Hi"},"#,
        r#""finish_reason":null}]}"#,
        "\n\n"
    ))
    .await;

    let gw = Otari::from_config(platform_config(&base)).unwrap();

    // Bounded, so an unlimited reconnect loop fails the test instead of hanging it.
    let items = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut stream = gw.completion_stream(simple_params()).await.unwrap();
        let mut seen = Vec::new();
        while let Some(item) = stream.next().await {
            seen.push(item);
        }
        seen
    })
    .await
    .expect("stream never terminated; it is still reconnecting");

    assert_eq!(
        items.len(),
        2,
        "expected the frame and the drop, nothing else"
    );
    assert!(
        items[0].is_ok(),
        "expected the frame delivered before the drop"
    );
    assert!(
        items[1].is_err(),
        "expected the drop to surface as an error"
    );
}

#[tokio::test]
async fn streaming_rejects_a_non_sse_body() {
    let server = MockServer::start().await;
    // A 200 that is not an event stream: a proxy or a misrouted gateway can
    // answer a streaming request with an ordinary JSON completion.
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"id": "chatcmpl-1", "choices": []})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let Err(err) = gw.completion_stream(simple_params()).await else {
        panic!("expected an error, got a stream that would silently yield nothing");
    };
    assert!(matches!(err, OtariError::Streaming { .. }));
}

#[tokio::test]
async fn streaming_non_2xx_maps_to_typed_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(serde_json::json!({"error": {"message": "Unauthorized"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let Err(err) = gw.completion_stream(simple_params()).await else {
        panic!("expected a typed error, got a stream");
    };
    assert!(matches!(err, OtariError::Authentication { .. }));
}

#[tokio::test]
async fn streaming_accumulator_works() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(streaming_sse_body(), "text/event-stream"),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let mut stream = gw.completion_stream(simple_params()).await.unwrap();

    let mut acc = otari::ChunkAccumulator::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.unwrap();
        acc.add(&chunk);
    }

    assert_eq!(acc.content, "Hello!");
    assert_eq!(acc.finish_reason.as_deref(), Some("stop"));
}

// ---------------------------------------------------------------------------
// Error mapping tests (wiremock)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn error_401_maps_to_authentication() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(serde_json::json!({"error": {"message": "Invalid token"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(matches!(err, OtariError::Authentication { .. }));
    assert!(err.to_string().contains("Invalid token"));
}

#[tokio::test]
async fn error_403_maps_to_authentication() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(serde_json::json!({"error": {"message": "Forbidden"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(matches!(err, OtariError::Authentication { .. }));
}

#[tokio::test]
async fn error_402_maps_to_provider_error_with_insufficient_funds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(402)
                .set_body_json(serde_json::json!({"error": {"message": "Budget exceeded"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(matches!(err, OtariError::Provider { .. }));
    assert!(err.to_string().contains("Insufficient funds"));
}

#[tokio::test]
async fn error_404_maps_to_model_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(serde_json::json!({"error": {"message": "Model not found"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(matches!(err, OtariError::ModelNotFound { .. }));
}

#[tokio::test]
async fn error_429_maps_to_rate_limit() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "30")
                .set_body_json(serde_json::json!({"error": {"message": "Too many requests"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(matches!(err, OtariError::RateLimit { .. }));
    assert!(err.to_string().contains("retry_after=30"));
}

#[tokio::test]
async fn error_502_maps_to_provider_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(502)
                .set_body_json(serde_json::json!({"error": {"message": "Upstream error"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(matches!(err, OtariError::Provider { .. }));
    assert!(err.to_string().contains("Upstream provider error"));
}

#[tokio::test]
async fn error_504_maps_to_provider_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(504)
                .set_body_json(serde_json::json!({"error": {"message": "Timed out"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(matches!(err, OtariError::Provider { .. }));
    assert!(err.to_string().contains("Gateway timeout"));
}

#[tokio::test]
async fn error_includes_attempt_id() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("Otari-Attempt-ID", "attempt-abc-123")
                .set_body_json(serde_json::json!({"error": {"message": "Unauthorized"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(err.to_string().contains("attempt_id=attempt-abc-123"));
}

#[tokio::test]
async fn unknown_error_status_maps_to_provider_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.completion(simple_params()).await.unwrap_err();
    assert!(matches!(err, OtariError::Provider { .. }));
    assert!(err.to_string().contains("HTTP 500"));
}

// ---------------------------------------------------------------------------
// High-level API tests (via completion())
// ---------------------------------------------------------------------------

#[tokio::test]
async fn completion_api_function_works() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(chat_completion_json()))
        .mount(&server)
        .await;

    let options = CompletionOptions::default().api_base(server.uri());

    // Force non-platform mode via the Config path
    let mut config: Config = options.into();
    config
        .extra
        .insert("platform_mode".to_string(), "false".to_string());

    let gw = Otari::from_config(config).unwrap();
    let result = gw.completion(simple_params()).await.unwrap();
    assert_eq!(result.content(), Some("Hello! How can I help you?"));
}

// ---------------------------------------------------------------------------
// Live integration tests (require a running gateway)
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running gateway server"]
async fn live_gateway_completion() {
    let Some(gw) = common::live_client() else {
        return;
    };

    let params = otari::CompletionParams::new(
        "openai:gpt-4o-mini",
        vec![Message::user("Say just the word 'hello'")],
    );

    let completion = gw.completion(params).await.unwrap();
    assert_ne!(completion.choices.len(), 0);
    let content = completion.content().unwrap_or("");
    assert_ne!(content, "");
    println!("Live response: {content}");
}

// ---------------------------------------------------------------------------
// Rerank tests (wiremock)
// ---------------------------------------------------------------------------

fn rerank_response_json() -> String {
    r#"{
        "id": "rerank-test-123",
        "results": [
            {"index": 0, "relevance_score": 0.95},
            {"index": 2, "relevance_score": 0.80},
            {"index": 1, "relevance_score": 0.30}
        ],
        "meta": {
            "billed_units": {"search_units": 1.0},
            "tokens": {"input_tokens": 100}
        },
        "usage": {"total_tokens": 100}
    }"#
    .to_string()
}

#[tokio::test]
async fn test_gateway_rerank() {
    let mock_server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/rerank"))
        .respond_with(ResponseTemplate::new(200).set_body_string(rerank_response_json()))
        .mount(&mock_server)
        .await;

    let gateway = Otari::from_config(Config {
        api_base: Some(mock_server.uri()),
        api_key: Some("test-key".to_string()),
        ..Default::default()
    })
    .unwrap();

    let result = gateway
        .rerank(RerankParams {
            model_id: "cohere:rerank-v3.5".to_string(),
            query: "test query".to_string(),
            documents: vec!["doc1".to_string(), "doc2".to_string(), "doc3".to_string()],
            top_n: Some(3),
            max_tokens_per_doc: None,
            user: None,
        })
        .await
        .unwrap();

    assert_eq!(result.id, "rerank-test-123");
    assert_eq!(result.results.len(), 3);
    assert!((result.results[0].relevance_score - 0.95).abs() < f64::EPSILON);
    assert_eq!(result.usage.unwrap().total_tokens, Some(100));
}

#[tokio::test]
async fn test_gateway_rerank_401_error() {
    let mock_server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/rerank"))
        .respond_with(
            ResponseTemplate::new(401).set_body_string(r#"{"error": {"message": "Unauthorized"}}"#),
        )
        .mount(&mock_server)
        .await;

    let gateway = Otari::from_config(Config {
        api_base: Some(mock_server.uri()),
        api_key: Some("bad-key".to_string()),
        ..Default::default()
    })
    .unwrap();

    let err = gateway
        .rerank(RerankParams {
            model_id: "cohere:rerank-v3.5".to_string(),
            query: "test".to_string(),
            documents: vec!["doc".to_string()],
            top_n: None,
            max_tokens_per_doc: None,
            user: None,
        })
        .await
        .unwrap_err();

    assert!(matches!(err, OtariError::Authentication { .. }));
}

#[tokio::test]
async fn test_gateway_rerank_429_error() {
    let mock_server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/rerank"))
        .respond_with(
            ResponseTemplate::new(429)
                .set_body_string(r#"{"error": {"message": "Rate limited"}}"#)
                .append_header("retry-after", "60"),
        )
        .mount(&mock_server)
        .await;

    let gateway = Otari::from_config(Config {
        api_base: Some(mock_server.uri()),
        api_key: Some("key".to_string()),
        ..Default::default()
    })
    .unwrap();

    let err = gateway
        .rerank(RerankParams {
            model_id: "cohere:rerank-v3.5".to_string(),
            query: "test".to_string(),
            documents: vec!["doc".to_string()],
            top_n: None,
            max_tokens_per_doc: None,
            user: None,
        })
        .await
        .unwrap_err();

    assert!(matches!(err, OtariError::RateLimit { .. }));
}

#[tokio::test]
async fn test_rerank_api_function() {
    let mock_server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/rerank"))
        .respond_with(ResponseTemplate::new(200).set_body_string(rerank_response_json()))
        .mount(&mock_server)
        .await;

    let result = rerank(
        "cohere:rerank-v3.5",
        "test query",
        vec!["doc1".to_string(), "doc2".to_string()],
        RerankOptions {
            api_base: Some(mock_server.uri()),
            api_key: Some("test-key".to_string()),
            top_n: Some(2),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    assert_eq!(result.id, "rerank-test-123");
}

// ---------------------------------------------------------------------------
// Live integration tests (require a running gateway)
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires a running gateway server"]
async fn live_gateway_streaming() {
    let Some(gw) = common::live_client() else {
        return;
    };

    let params = otari::CompletionParams::new(
        "openai:gpt-4o-mini",
        vec![Message::user("Say just the word 'hello'")],
    );

    let mut stream = gw.completion_stream(params).await.unwrap();
    let mut acc = otari::ChunkAccumulator::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.unwrap();
        acc.add(&chunk);
    }

    assert_ne!(acc.content, "");
    println!("Live streamed: {}", acc.content);
}

// ===========================================================================
// Batch type tests (serialization / deserialization)
// ===========================================================================

fn batch_json() -> serde_json::Value {
    serde_json::json!({
        "id": "batch_abc123",
        "object": "batch",
        "endpoint": "/v1/chat/completions",
        "status": "validating",
        "created_at": 1_714_502_400_i64,
        "completion_window": "24h",
        "request_counts": {"total": 2, "completed": 0, "failed": 0},
        "metadata": {"key": "value"},
        "provider": "openai"
    })
}

fn batch_result_json() -> serde_json::Value {
    serde_json::json!({
        "results": [
            {
                "custom_id": "req-1",
                "result": {
                    "id": "chatcmpl-1",
                    "object": "chat.completion",
                    "created": 1_700_000_000_i64,
                    "model": "gpt-4o-mini",
                    "choices": [{
                        "index": 0,
                        "message": {"role": "assistant", "content": "Hello!"},
                        "finish_reason": "stop"
                    }]
                },
                "error": null
            },
            {
                "custom_id": "req-2",
                "result": null,
                "error": {"code": "rate_limit", "message": "Rate limit exceeded"}
            }
        ]
    })
}

#[test]
fn batch_deserializes_from_json() {
    let batch: Batch = serde_json::from_value(batch_json()).unwrap();
    assert_eq!(batch.id, "batch_abc123");
    assert_eq!(batch.object, "batch");
    assert_eq!(batch.endpoint, "/v1/chat/completions");
    assert_eq!(batch.status, BatchStatus::Validating);
    assert_eq!(batch.created_at, 1_714_502_400);
    assert_eq!(batch.completion_window, "24h");
    assert_eq!(batch.provider.as_deref(), Some("openai"));

    let counts = batch.request_counts.unwrap();
    assert_eq!(counts.total, 2);
    assert_eq!(counts.completed, 0);
    assert_eq!(counts.failed, 0);

    let meta = batch.metadata.unwrap();
    assert_eq!(meta.get("key").unwrap(), "value");
}

#[test]
fn batch_result_deserializes_from_json() {
    let result: BatchResult = serde_json::from_value(batch_result_json()).unwrap();
    assert_eq!(result.results.len(), 2);

    // First item: successful
    let item1 = &result.results[0];
    assert_eq!(item1.custom_id, "req-1");
    assert!(item1.result.is_some());
    assert!(item1.error.is_none());
    let completion = item1.result.as_ref().unwrap();
    assert_eq!(completion.content(), Some("Hello!"));

    // Second item: error
    let item2 = &result.results[1];
    assert_eq!(item2.custom_id, "req-2");
    assert!(item2.result.is_none());
    let err = item2.error.as_ref().unwrap();
    assert_eq!(err.code, "rate_limit");
    assert_eq!(err.message, "Rate limit exceeded");
}

#[test]
fn create_batch_params_serializes_correctly() {
    let params = CreateBatchParams::new(
        "openai:gpt-4o-mini",
        vec![BatchRequestItem {
            custom_id: "req-1".to_string(),
            body: serde_json::json!({"messages": [{"role": "user", "content": "Hi"}], "max_tokens": 100}),
        }],
    )
    .completion_window("24h")
    .metadata([("key".to_string(), "value".to_string())].into());

    let json = serde_json::to_value(&params).unwrap();
    assert_eq!(json["model"], "openai:gpt-4o-mini");
    assert_eq!(json["completion_window"], "24h");
    assert_eq!(json["metadata"]["key"], "value");
    assert_eq!(json["requests"][0]["custom_id"], "req-1");
    assert_eq!(json["requests"][0]["body"]["max_tokens"], 100);
}

#[test]
fn batch_status_enum_values() {
    let statuses = [
        ("\"validating\"", BatchStatus::Validating),
        ("\"failed\"", BatchStatus::Failed),
        ("\"in_progress\"", BatchStatus::InProgress),
        ("\"finalizing\"", BatchStatus::Finalizing),
        ("\"completed\"", BatchStatus::Completed),
        ("\"expired\"", BatchStatus::Expired),
        ("\"cancelling\"", BatchStatus::Cancelling),
        ("\"cancelled\"", BatchStatus::Cancelled),
    ];

    for (json_str, expected) in &statuses {
        let deserialized: BatchStatus = serde_json::from_str(json_str).unwrap();
        assert_eq!(&deserialized, expected);

        let serialized = serde_json::to_string(expected).unwrap();
        assert_eq!(&serialized, json_str);
    }
}

// ===========================================================================
// Batch HTTP method tests (wiremock)
// ===========================================================================

#[tokio::test]
async fn create_batch_sends_correct_request() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/batches"))
        .and(header("Authorization", "Bearer tk_test_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(batch_json()))
        .expect(1)
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let params = CreateBatchParams::new(
        "openai:gpt-4o-mini",
        vec![BatchRequestItem {
            custom_id: "req-1".to_string(),
            body: serde_json::json!({"messages": [{"role": "user", "content": "Hi"}]}),
        }],
    )
    .completion_window("24h");

    let batch = gw.create_batch(params).await.unwrap();
    assert_eq!(batch.id, "batch_abc123");
    assert_eq!(batch.status, BatchStatus::Validating);
    assert_eq!(batch.provider.as_deref(), Some("openai"));
}

#[tokio::test]
async fn retrieve_batch_sends_provider_query_param() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/batches/batch_abc123"))
        .and(query_param("provider", "openai"))
        .respond_with(ResponseTemplate::new(200).set_body_json(batch_json()))
        .expect(1)
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let batch = gw.retrieve_batch("batch_abc123", "openai").await.unwrap();
    assert_eq!(batch.id, "batch_abc123");
}

#[tokio::test]
async fn cancel_batch_sends_correct_request() {
    let server = MockServer::start().await;

    let cancelled_json = serde_json::json!({
        "id": "batch_abc123",
        "object": "batch",
        "endpoint": "/v1/chat/completions",
        "status": "cancelling",
        "created_at": 1_714_502_400_i64,
        "completion_window": "24h"
    });

    Mock::given(method("POST"))
        .and(path("/api/v1/batches/batch_abc123/cancel"))
        .and(query_param("provider", "openai"))
        .respond_with(ResponseTemplate::new(200).set_body_json(cancelled_json))
        .expect(1)
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let batch = gw.cancel_batch("batch_abc123", "openai").await.unwrap();
    assert_eq!(batch.id, "batch_abc123");
    assert_eq!(batch.status, BatchStatus::Cancelling);
}

#[tokio::test]
async fn list_batches_sends_pagination_params() {
    let server = MockServer::start().await;

    let list_json = serde_json::json!({
        "data": [batch_json()]
    });

    Mock::given(method("GET"))
        .and(path("/api/v1/batches"))
        .and(query_param("provider", "openai"))
        .and(query_param("after", "cursor_abc"))
        .and(query_param("limit", "10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list_json))
        .expect(1)
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let options = ListBatchesOptions {
        after: Some("cursor_abc".to_string()),
        limit: Some(10),
    };
    let batches = gw.list_batches("openai", options).await.unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].id, "batch_abc123");
}

#[tokio::test]
async fn retrieve_batch_results_returns_batch_result() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/batches/batch_abc123/results"))
        .and(query_param("provider", "openai"))
        .respond_with(ResponseTemplate::new(200).set_body_json(batch_result_json()))
        .expect(1)
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let result = gw
        .retrieve_batch_results("batch_abc123", "openai")
        .await
        .unwrap();
    assert_eq!(result.results.len(), 2);
    assert_eq!(result.results[0].custom_id, "req-1");
    assert!(result.results[0].result.is_some());
    assert!(result.results[1].error.is_some());
}

// ===========================================================================
// Batch error tests (wiremock)
// ===========================================================================

#[tokio::test]
async fn batch_409_returns_batch_not_complete() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/batches/batch_abc123/results"))
        .respond_with(ResponseTemplate::new(409).set_body_json(serde_json::json!({
            "error": {
                "message": "Batch 'batch_abc123' is not yet complete (status: in_progress). Call GET /api/v1/batches/batch_abc123?provider=openai to check the current status."
            }
        })))
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw
        .retrieve_batch_results("batch_abc123", "openai")
        .await
        .unwrap_err();
    match &err {
        OtariError::BatchNotComplete {
            batch_id, status, ..
        } => {
            assert_eq!(batch_id.as_ref(), "batch_abc123");
            assert_eq!(status.as_ref(), "in_progress");
        }
        other => panic!("expected BatchNotComplete, got: {other:?}"),
    }
    assert!(err.to_string().contains("not yet complete"));
}

#[tokio::test]
async fn batch_404_returns_upgrade_gateway_hint() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/batches/batch_xyz"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(serde_json::json!({"error": {"message": "Not found"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw.retrieve_batch("batch_xyz", "openai").await.unwrap_err();
    assert!(matches!(err, OtariError::Provider { .. }));
    let msg = err.to_string();
    assert!(msg.contains("does not support batch operations"));
    assert!(msg.contains("Upgrade your gateway"));
}

#[tokio::test]
async fn batch_401_returns_authentication_error() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/batches"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(serde_json::json!({"error": {"message": "Invalid token"}})),
        )
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let params = CreateBatchParams::new("openai:gpt-4o-mini", vec![]);
    let err = gw.create_batch(params).await.unwrap_err();
    assert!(matches!(err, OtariError::Authentication { .. }));
    assert!(err.to_string().contains("Invalid token"));
}

#[tokio::test]
async fn batch_422_returns_invalid_request() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/api/v1/batches"))
        .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
            "error": {"message": "Unsupported provider: xyz"}
        })))
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let params = CreateBatchParams::new("xyz:model", vec![]);
    let err = gw.create_batch(params).await.unwrap_err();
    assert!(matches!(err, OtariError::InvalidRequest { .. }));
    assert!(err.to_string().contains("Unsupported provider"));
}

#[tokio::test]
async fn batch_502_returns_provider_error() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/batches/batch_abc123"))
        .respond_with(ResponseTemplate::new(502).set_body_json(serde_json::json!({
            "error": {"message": "Upstream error"}
        })))
        .mount(&server)
        .await;

    let gw = Otari::from_config(platform_config(&server.uri())).unwrap();
    let err = gw
        .retrieve_batch("batch_abc123", "openai")
        .await
        .unwrap_err();
    assert!(matches!(err, OtariError::Provider { .. }));
    assert!(err.to_string().contains("Upstream provider error"));
}
