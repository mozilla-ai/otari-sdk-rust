//! Terminal rules of the SSE streaming shim, per endpoint.
//!
//! Chat, Responses and Messages streams each have their own legitimate
//! endings; an error event, a truncated body and a transport failure must end
//! the stream with exactly one error, and every ending (including the caller
//! dropping the stream) must release the response body.

use std::time::Duration;

use eventsource_stream::Eventsource;
use futures::StreamExt;
use otari::client::models::stream::{raw_value_stream, EventStream, GatewayStream};
use otari::{CompletionParams, CompletionStream, Config, Message, Otari, OtariError};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SECRET: &str = "SECRET-PROMPT-TEXT";
const BOUND: Duration = Duration::from_secs(5);

fn client(base: &str) -> Otari {
    Otari::from_config(Config {
        api_key: None,
        api_base: Some(base.to_string()),
        extra: [
            ("platform_mode".to_string(), "true".to_string()),
            ("platform_token".to_string(), "tk".to_string()),
        ]
        .into(),
    })
    .unwrap()
}

fn params() -> CompletionParams {
    CompletionParams::new("openai:gpt-4o", vec![Message::user("Hi")])
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Chat,
    Responses,
    Messages,
}

impl Kind {
    const fn route(self) -> &'static str {
        match self {
            Self::Chat => "/api/v1/chat/completions",
            Self::Responses => "/api/v1/responses",
            Self::Messages => "/api/v1/messages",
        }
    }
}

/// Open a stream of `kind` against `base` and collect it as JSON values (chat
/// chunks are re-serialized), bounded so a stream that never ends fails the
/// test instead of hanging it.
async fn collect(kind: Kind, base: &str) -> Vec<Result<Value, OtariError>> {
    tokio::time::timeout(BOUND, async {
        let gw = client(base);
        match kind {
            Kind::Chat => {
                let stream = gw.completion_stream(params()).await.unwrap();
                stream
                    .map(|item| item.map(|chunk| serde_json::to_value(chunk).unwrap()))
                    .collect()
                    .await
            }
            Kind::Responses => {
                let stream = gw
                    .response_stream(json!({"model": "m", "input": "Hi"}))
                    .await
                    .unwrap();
                stream.collect().await
            }
            Kind::Messages => {
                let stream = gw
                    .message_stream(json!({"model": "m", "messages": [], "max_tokens": 8}))
                    .await
                    .unwrap();
                stream.collect().await
            }
        }
    })
    .await
    .expect("stream did not end")
}

/// Serve `body` as a complete SSE response from a mock gateway.
async fn collect_body(kind: Kind, body: &str) -> Vec<Result<Value, OtariError>> {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(kind.route()))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body.to_owned(), "text/event-stream"))
        .mount(&server)
        .await;
    collect(kind, &server.uri()).await
}

/// Serve `frames` as one chunk of an SSE response, then keep the connection
/// open without ending the body. The receiver fires once the client closes
/// the connection.
async fn open_ended_server(frames: &'static str) -> (String, oneshot::Receiver<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (closed_tx, closed_rx) = oneshot::channel();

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
            .write_all(format!("{:x}\r\n{frames}\r\n", frames.len()).as_bytes())
            .await;
        let _ = socket.flush().await;
        // Hold the connection until the client closes it.
        loop {
            match socket.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let _ = closed_tx.send(());
    });

    (format!("http://{addr}"), closed_rx)
}

async fn assert_closed(closed: oneshot::Receiver<()>) {
    tokio::time::timeout(BOUND, closed)
        .await
        .expect("the response body was not released")
        .unwrap();
}

fn streaming_message(item: &Result<Value, OtariError>) -> String {
    match item {
        Err(OtariError::Streaming { message, .. }) => message.to_string(),
        other => panic!("expected a streaming error, got {other:?}"),
    }
}

fn assert_single_trailing_error(items: &[Result<Value, OtariError>], oks: usize) -> String {
    assert_eq!(items.len(), oks + 1, "unexpected items: {items:?}");
    assert!(items[..oks].iter().all(Result::is_ok), "{items:?}");
    streaming_message(&items[oks])
}

// ---------------------------------------------------------------------------
// Chat completions
// ---------------------------------------------------------------------------

const CHAT_DELTA: &str =
    r#"{"id":"c1","choices":[{"index":0,"delta":{"content":"Hi"},"finish_reason":null}]}"#;
const CHAT_STOP: &str = r#"{"id":"c1","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#;

fn frames(events: &[&str]) -> String {
    events.iter().flat_map(|e| ["data: ", e, "\n\n"]).collect()
}

#[tokio::test]
async fn chat_done_ends_cleanly() {
    let items = collect_body(Kind::Chat, &frames(&[CHAT_DELTA, CHAT_STOP, "[DONE]"])).await;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(Result::is_ok), "{items:?}");
}

#[tokio::test]
async fn chat_usage_only_final_chunk_is_yielded() {
    let usage = r#"{"id":"c1","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;
    let items = collect_body(
        Kind::Chat,
        &frames(&[CHAT_DELTA, CHAT_STOP, usage, "[DONE]"]),
    )
    .await;

    assert_eq!(items.len(), 3, "{items:?}");
    let last = items[2].as_ref().unwrap();
    assert_eq!(last["choices"], json!([]));
    assert_eq!(last["usage"]["total_tokens"], 5);
}

#[tokio::test]
async fn chat_usage_only_final_chunk_without_done_is_yielded() {
    let usage = r#"{"id":"c1","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;
    let items = collect_body(Kind::Chat, &frames(&[CHAT_STOP, usage])).await;

    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(items[1].as_ref().unwrap()["usage"]["prompt_tokens"], 3);
}

#[tokio::test]
async fn chat_error_then_done_is_exactly_one_error() {
    let error = format!(
        r#"{{"error":{{"message":"upstream failed","type":"server_error","provider_failure":{{"detail":"{SECRET}"}}}}}}"#
    );
    let items = collect_body(
        Kind::Chat,
        &frames(&[CHAT_DELTA, &error, CHAT_DELTA, "[DONE]"]),
    )
    .await;

    assert_eq!(assert_single_trailing_error(&items, 1), "upstream failed");
}

#[tokio::test]
async fn chat_error_frame_stops_reading_and_releases_the_body() {
    let (base, closed) = open_ended_server(concat!(
        r#"data: {"error":{"message":"boom","type":"server_error"}}"#,
        "\n\n"
    ))
    .await;

    let items = collect(Kind::Chat, &base).await;

    assert_eq!(assert_single_trailing_error(&items, 0), "boom");
    assert_closed(closed).await;
}

#[tokio::test]
async fn chat_finish_reason_then_eof_ends_cleanly() {
    let items = collect_body(Kind::Chat, &frames(&[CHAT_DELTA, CHAT_STOP])).await;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(Result::is_ok), "{items:?}");
}

#[tokio::test]
async fn chat_early_eof_is_truncation_error() {
    let items = collect_body(Kind::Chat, &frames(&[CHAT_DELTA])).await;
    assert!(assert_single_trailing_error(&items, 1).contains("truncated"));
}

#[tokio::test]
async fn chat_parse_error_omits_the_payload() {
    let bad = format!(r#"{{"choices":"{SECRET}"}}"#);
    let items = collect_body(Kind::Chat, &frames(&[CHAT_DELTA, &bad, CHAT_STOP])).await;

    let message = assert_single_trailing_error(&items, 1);
    assert!(message.starts_with("Failed to parse chunk"), "{message}");
    assert!(message.contains("line 1"), "{message}");
    assert!(!message.contains(SECRET), "payload leaked: {message}");
}

#[tokio::test]
async fn chat_comment_lines_are_ignored() {
    let body = format!(
        ": keepalive\n\n{}: keepalive\n\n{}",
        frames(&[CHAT_DELTA]),
        frames(&[CHAT_STOP, "[DONE]"])
    );
    let items = collect_body(Kind::Chat, &body).await;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(Result::is_ok), "{items:?}");
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

fn named(event: &str, data: &str) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

#[tokio::test]
async fn responses_done_ends_cleanly() {
    let body = [
        named("response.created", r#"{"type":"response.created"}"#),
        named("response.completed", r#"{"type":"response.completed"}"#),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    let items = collect_body(Kind::Responses, &body).await;
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].as_ref().unwrap()["type"], "response.completed");
}

#[tokio::test]
async fn responses_eof_after_completed_ends_cleanly() {
    for terminal in [
        "response.completed",
        "response.incomplete",
        "response.failed",
    ] {
        let body = [
            named("response.created", r#"{"type":"response.created"}"#),
            named(terminal, &format!(r#"{{"type":"{terminal}"}}"#)),
        ]
        .concat();
        let items = collect_body(Kind::Responses, &body).await;
        assert_eq!(items.len(), 2, "{terminal}: {items:?}");
        assert!(items.iter().all(Result::is_ok), "{terminal}: {items:?}");
    }
}

#[tokio::test]
async fn responses_failed_is_yielded_not_raised() {
    let failed = r#"{"type":"response.failed","response":{"status":"failed","error":{"code":"server_error","message":"model failed"}}}"#;
    let body = [
        named("response.created", r#"{"type":"response.created"}"#),
        named("response.failed", failed),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    let items = collect_body(Kind::Responses, &body).await;

    assert_eq!(items.len(), 2, "{items:?}");
    let event = items[1].as_ref().unwrap();
    assert_eq!(event["type"], "response.failed");
    assert_eq!(event["response"]["error"]["message"], "model failed");
}

#[tokio::test]
async fn responses_terminal_event_stops_reading() {
    // Nothing after the terminal event is read, so neither a malformed frame
    // nor a connection that stays open affects the stream.
    let (base, closed) = open_ended_server(concat!(
        "event: response.completed\ndata: {\"type\":\"response.completed\"}\n\n",
        "data: not json\n\n"
    ))
    .await;

    let items = collect(Kind::Responses, &base).await;

    assert_eq!(items.len(), 1, "{items:?}");
    assert!(items[0].is_ok());
    assert_closed(closed).await;
}

#[tokio::test]
async fn responses_error_event_raises() {
    let error = format!(
        r#"{{"error":{{"message":"upstream failed","type":"server_error","provider_failure":{{"detail":"{SECRET}"}}}}}}"#
    );
    let body = [
        named("response.created", r#"{"type":"response.created"}"#),
        named("error", &error),
    ]
    .concat();
    let items = collect_body(Kind::Responses, &body).await;

    let message = assert_single_trailing_error(&items, 1);
    assert_eq!(message, "upstream failed");
}

#[tokio::test]
async fn responses_passthrough_error_event_raises() {
    let body = [
        named("response.created", r#"{"type":"response.created"}"#),
        named(
            "error",
            r#"{"type":"error","code":"rate_limit","message":"slow down"}"#,
        ),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    let items = collect_body(Kind::Responses, &body).await;

    assert_eq!(assert_single_trailing_error(&items, 1), "slow down");
}

#[tokio::test]
async fn responses_early_eof_is_truncation_error() {
    let body = named("response.created", r#"{"type":"response.created"}"#);
    let items = collect_body(Kind::Responses, &body).await;
    assert!(assert_single_trailing_error(&items, 1).contains("truncated"));
}

#[tokio::test]
async fn responses_parse_error_omits_the_payload() {
    let body = format!("data: {{\"type\": {SECRET}}}\n\n");
    let items = collect_body(Kind::Responses, &body).await;

    let message = assert_single_trailing_error(&items, 0);
    assert!(message.starts_with("Failed to parse event"), "{message}");
    assert!(!message.contains(SECRET), "payload leaked: {message}");
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[tokio::test]
async fn messages_eof_after_message_stop_ends_cleanly() {
    let body = [
        named("message_start", r#"{"type":"message_start"}"#),
        named("content_block_delta", r#"{"type":"content_block_delta"}"#),
        named("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    let items = collect_body(Kind::Messages, &body).await;

    assert_eq!(items.len(), 3, "{items:?}");
    assert_eq!(items[2].as_ref().unwrap()["type"], "message_stop");
}

#[tokio::test]
async fn messages_done_is_accepted() {
    let body = [
        named("message_start", r#"{"type":"message_start"}"#),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    let items = collect_body(Kind::Messages, &body).await;
    assert_eq!(items.len(), 1);
    assert!(items[0].is_ok());
}

#[tokio::test]
async fn messages_ping_and_comments_are_ignored() {
    let body = [
        ": keepalive\n\n".to_owned(),
        named("message_start", r#"{"type":"message_start"}"#),
        named("ping", r#"{"type": "ping"}"#),
        "event: ping\n\n".to_owned(),
        ": keepalive\n\n".to_owned(),
        named("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    let items = collect_body(Kind::Messages, &body).await;

    let types: Vec<_> = items
        .iter()
        .map(|item| item.as_ref().unwrap()["type"].clone())
        .collect();
    assert_eq!(types, vec![json!("message_start"), json!("message_stop")]);
}

#[tokio::test]
async fn messages_error_event_raises() {
    let error = format!(
        r#"{{"type":"error","error":{{"type":"api_error","message":"overloaded","detail":"{SECRET}"}}}}"#
    );
    let body = [
        named("message_start", r#"{"type":"message_start"}"#),
        named("error", &error),
        named("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    let items = collect_body(Kind::Messages, &body).await;

    assert_eq!(assert_single_trailing_error(&items, 1), "overloaded");
}

#[tokio::test]
async fn messages_early_eof_is_truncation_error() {
    let body = named("message_start", r#"{"type":"message_start"}"#);
    let items = collect_body(Kind::Messages, &body).await;
    assert!(assert_single_trailing_error(&items, 1).contains("truncated"));
}

#[tokio::test]
async fn messages_message_stop_releases_an_open_body() {
    let (base, closed) = open_ended_server(concat!(
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        "event: ping\ndata: {\"type\":\"ping\"}\n\n"
    ))
    .await;

    let items = collect(Kind::Messages, &base).await;

    assert_eq!(items.len(), 1, "{items:?}");
    assert_closed(closed).await;
}

// ---------------------------------------------------------------------------
// Cancellation, transport errors and timeouts
// ---------------------------------------------------------------------------

#[tokio::test]
async fn dropping_the_stream_early_releases_the_body() {
    for kind in [Kind::Chat, Kind::Responses, Kind::Messages] {
        let (base, closed) = open_ended_server(concat!(
            r#"data: {"type":"response.created","choices":[{"index":0,"delta":{"content":"Hi"}}]}"#,
            "\n\n"
        ))
        .await;
        let gw = client(&base);

        match kind {
            Kind::Chat => {
                let mut stream = gw.completion_stream(params()).await.unwrap();
                assert!(stream.next().await.unwrap().is_ok());
                drop(stream);
            }
            Kind::Responses => {
                let mut stream = gw.response_stream(json!({"model": "m"})).await.unwrap();
                assert!(stream.next().await.unwrap().is_ok());
                drop(stream);
            }
            Kind::Messages => {
                let mut stream = gw.message_stream(json!({"model": "m"})).await.unwrap();
                assert!(stream.next().await.unwrap().is_ok());
                drop(stream);
            }
        }

        assert_closed(closed).await;
    }
}

/// Decode an SSE body through a client whose total timeout expires while the
/// server holds the connection open.
async fn timed_out_events() -> EventStream {
    let (base, _closed) = open_ended_server(concat!(
        r#"data: {"id":"c1","type":"message_start","choices":[{"index":0,"delta":{"content":"Hi"}}]}"#,
        "\n\n"
    ))
    .await;
    let response = reqwest::Client::builder()
        .timeout(Duration::from_millis(300))
        .build()
        .unwrap()
        .get(base)
        .send()
        .await
        .unwrap();
    Box::pin(response.bytes_stream().eventsource())
}

fn assert_timeout(item: Option<&Result<impl std::fmt::Debug, OtariError>>) {
    match item {
        Some(Err(OtariError::Http(e))) => assert!(e.is_timeout(), "{e:?}"),
        other => panic!("expected a timeout error, got {other:?}"),
    }
}

#[tokio::test]
async fn chat_timeout_surfaces_as_timeout_error() {
    let stream: CompletionStream = GatewayStream::new(timed_out_events().await, "m".into())
        .try_into()
        .unwrap();
    let items: Vec<_> = tokio::time::timeout(BOUND, stream.collect()).await.unwrap();

    assert_eq!(items.len(), 2, "{items:?}");
    assert!(items[0].is_ok());
    assert_timeout(items.get(1));
}

#[tokio::test]
async fn raw_timeout_surfaces_as_timeout_error() {
    let stream = raw_value_stream(timed_out_events().await);
    let items: Vec<_> = tokio::time::timeout(BOUND, stream.collect()).await.unwrap();

    assert_eq!(items.len(), 2, "{items:?}");
    assert!(items[0].is_ok());
    assert_timeout(items.get(1));
}

#[tokio::test]
async fn raw_value_stream_detects_error_events() {
    let body = frames(&[
        r#"{"type":"a"}"#,
        r#"{"error":{"message":"boom"}}"#,
        "[DONE]",
    ]);
    let events: EventStream = Box::pin(
        futures::stream::iter([Ok::<_, reqwest::Error>(bytes::Bytes::from(body))]).eventsource(),
    );
    let items: Vec<_> = raw_value_stream(events).collect().await;

    assert_eq!(assert_single_trailing_error(&items, 1), "boom");
}
