//! Opt-in `Idempotency-Key` on the buffered inference calls, against a mocked
//! gateway (`wiremock`): where the header goes, local key checks, the keyed 409
//! and 422 mapping, the replay flag, and that the SDK never retries.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use otari::{CompletionParams, Config, Message, Otari, OtariError, RequestOptions, Timeouts};
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const CHAT: &str = "/api/v1/chat/completions";
const RESPONSES: &str = "/api/v1/responses";
const MESSAGES: &str = "/api/v1/messages";
const KEY: &str = "6f1c9a52-6a8e-4c39-9a57-0d1f0b0f1f4e";

const IN_FLIGHT: &str = "A request with this Idempotency-Key is still in progress. \
                         Retry with the same key to get its result.";
const REUSED: &str = "This Idempotency-Key was already used for a different request. \
                      Use a new key for a new request.";

fn client(base: &str) -> Otari {
    Otari::from_config(Config {
        api_key: Some("vk".to_string()),
        api_base: Some(base.to_string()),
        extra: Default::default(),
    })
    .unwrap()
}

fn keyed() -> RequestOptions {
    RequestOptions::new().idempotency_key(KEY)
}

fn chat_body() -> Value {
    json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "fake-model",
        "choices": [
            {"index": 0, "finish_reason": "stop",
             "message": {"role": "assistant", "content": "Hi"}}
        ]
    })
}

fn params() -> CompletionParams {
    CompletionParams::new("fake:fake-model", vec![Message::user("say hi")])
}

fn chat_request() -> Value {
    json!({"model": "fake:fake-model", "messages": [{"role": "user", "content": "say hi"}]})
}

fn message_request() -> Value {
    json!({
        "model": "fake:fake-model",
        "max_tokens": 50,
        "messages": [{"role": "user", "content": "say hi"}]
    })
}

fn response_request() -> Value {
    json!({"model": "fake:fake-model", "input": "say hi"})
}

async fn mount_ok(server: &MockServer, route: &str, body: Value, replayed: Option<&str>) {
    let mut response = ResponseTemplate::new(200)
        .insert_header("Otari-Request-ID", "req-original")
        .set_body_json(body);
    if let Some(value) = replayed {
        response = response.insert_header("Otari-Idempotent-Replayed", value);
    }
    Mock::given(method("POST"))
        .and(path(route))
        .respond_with(response)
        .mount(server)
        .await;
}

async fn mount_status(server: &MockServer, route: &str, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path(route))
        .respond_with(response)
        .mount(server)
        .await;
}

fn in_flight(envelope: bool) -> ResponseTemplate {
    ResponseTemplate::new(409)
        .insert_header("Retry-After", "5")
        .insert_header("Otari-Request-ID", "req-409")
        .set_body_json(error_body(IN_FLIGHT, envelope))
}

fn error_body(message: &str, envelope: bool) -> Value {
    if envelope {
        json!({"type": "error", "error": {"type": "invalid_request_error", "message": message}})
    } else {
        json!({"detail": message})
    }
}

fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request.headers.get(name).and_then(|v| v.to_str().ok())
}

async fn requests(server: &MockServer) -> Vec<Request> {
    server.received_requests().await.unwrap()
}

/// Every keyed entry point, as `(route, call)`, so the tests cover each one.
type Call = Box<
    dyn for<'a> Fn(
        &'a Otari,
        RequestOptions,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Value, OtariError>> + Send + 'a>,
    >,
>;

fn keyed_calls() -> Vec<(&'static str, &'static str, Call)> {
    fn erase<T: serde::Serialize>(r: Result<T, OtariError>) -> Result<Value, OtariError> {
        r.map(|v| serde_json::to_value(v).unwrap())
    }
    vec![
        (
            "completion",
            CHAT,
            Box::new(|c, o| {
                Box::pin(async move {
                    c.completion_with_options(params(), o)
                        .await
                        .map(|r| json!({ "id": r.id }))
                })
            }),
        ),
        (
            "chat",
            CHAT,
            Box::new(|c, o| {
                Box::pin(async move { erase(c.chat_with_options(chat_request(), o).await) })
            }),
        ),
        (
            "message",
            MESSAGES,
            Box::new(|c, o| Box::pin(c.message_with_options(message_request(), o))),
        ),
        (
            "response",
            RESPONSES,
            Box::new(|c, o| Box::pin(c.response_with_options(response_request(), o))),
        ),
        (
            "diagnostics.completion",
            CHAT,
            Box::new(|c, o| {
                Box::pin(async move {
                    c.with_diagnostics()
                        .completion_with_options(params(), o)
                        .await
                        .map(|(r, _)| json!({ "id": r.id }))
                })
            }),
        ),
        (
            "diagnostics.chat",
            CHAT,
            Box::new(|c, o| {
                Box::pin(async move {
                    erase(
                        c.with_diagnostics()
                            .chat_with_options(chat_request(), o)
                            .await
                            .map(|(r, _)| r),
                    )
                })
            }),
        ),
        (
            "diagnostics.message",
            MESSAGES,
            Box::new(|c, o| {
                Box::pin(async move {
                    c.with_diagnostics()
                        .message_with_options(message_request(), o)
                        .await
                        .map(|(r, _)| r)
                })
            }),
        ),
        (
            "diagnostics.response",
            RESPONSES,
            Box::new(|c, o| {
                Box::pin(async move {
                    c.with_diagnostics()
                        .response_with_options(response_request(), o)
                        .await
                        .map(|(r, _)| r)
                })
            }),
        ),
        (
            "metadata.completion",
            CHAT,
            Box::new(|c, o| {
                Box::pin(async move {
                    c.with_response_metadata()
                        .completion_with_options(params(), o)
                        .await
                        .map(|r| json!({ "id": r.data.id }))
                })
            }),
        ),
        (
            "metadata.chat",
            CHAT,
            Box::new(|c, o| {
                Box::pin(async move {
                    erase(
                        c.with_response_metadata()
                            .chat_with_options(chat_request(), o)
                            .await
                            .map(|r| r.data),
                    )
                })
            }),
        ),
        (
            "metadata.message",
            MESSAGES,
            Box::new(|c, o| {
                Box::pin(async move {
                    c.with_response_metadata()
                        .message_with_options(message_request(), o)
                        .await
                        .map(|r| r.data)
                })
            }),
        ),
        (
            "metadata.response",
            RESPONSES,
            Box::new(|c, o| {
                Box::pin(async move {
                    c.with_response_metadata()
                        .response_with_options(response_request(), o)
                        .await
                        .map(|r| r.data)
                })
            }),
        ),
    ]
}

async fn ok_server() -> MockServer {
    let server = MockServer::start().await;
    for route in [CHAT, MESSAGES, RESPONSES] {
        mount_ok(&server, route, chat_body(), None).await;
    }
    server
}

#[tokio::test]
async fn key_goes_only_in_the_header() {
    for (name, route, call) in keyed_calls() {
        let server = ok_server().await;
        let gw = client(&server.uri());
        call(&gw, keyed()).await.unwrap();
        call(&gw, RequestOptions::new()).await.unwrap();

        let received = requests(&server).await;
        assert_eq!(received.len(), 2, "{name}");
        for request in &received {
            assert_eq!(request.url.path(), route, "{name}");
            let body = String::from_utf8(request.body.clone()).unwrap();
            assert!(!body.contains(KEY), "{name}: key leaked into the body");
            assert!(!body.contains("idempotency"), "{name}: {body}");
        }
        let keys: Vec<_> = received
            .iter()
            .map(|r| {
                r.headers
                    .get_all("Idempotency-Key")
                    .iter()
                    .map(|v| v.to_str().unwrap().to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(keys, vec![vec![KEY.to_string()], vec![]], "{name}");
    }
}

#[tokio::test]
async fn methods_without_options_send_no_key() {
    let server = ok_server().await;
    let gw = client(&server.uri());
    gw.completion(params()).await.unwrap();
    gw.chat(chat_request()).await.unwrap();
    gw.message(message_request()).await.unwrap();
    gw.response(response_request()).await.unwrap();
    let received = requests(&server).await;
    assert_eq!(received.len(), 4);
    for request in &received {
        assert_eq!(header(request, "Idempotency-Key"), None);
    }
}

#[tokio::test]
async fn bad_keys_fail_before_any_request() {
    let bad = [
        String::new(),
        "a".repeat(256),
        " leading".to_string(),
        "trailing ".to_string(),
        "caf\u{e9}".to_string(),
        "ctrl\u{1}".to_string(),
        "new\nline".to_string(),
    ];
    for (name, _, call) in keyed_calls() {
        let server = ok_server().await;
        let gw = client(&server.uri());
        for key in &bad {
            let err = call(&gw, RequestOptions::new().idempotency_key(key.clone()))
                .await
                .unwrap_err();
            assert!(
                matches!(err, OtariError::InvalidRequest { .. }),
                "{name} {key:?}: {err:?}"
            );
        }
        assert_eq!(requests(&server).await.len(), 0, "{name}");

        call(&gw, RequestOptions::new().idempotency_key("a".repeat(255)))
            .await
            .unwrap();
        assert_eq!(requests(&server).await.len(), 1, "{name}");
    }
}

#[tokio::test]
async fn keyed_409_is_idempotency_in_flight() {
    for (name, route, call) in keyed_calls() {
        let server = MockServer::start().await;
        mount_status(&server, route, in_flight(route == MESSAGES)).await;
        let gw = client(&server.uri());

        let err = call(&gw, keyed()).await.unwrap_err();
        let OtariError::IdempotencyInFlight(details) = &err else {
            panic!("{name}: expected IdempotencyInFlight, got {err:?}");
        };
        assert_eq!(details.status, 409, "{name}");
        assert_eq!(details.retry_after.as_deref(), Some("5"), "{name}");
        assert_eq!(details.retry_after_secs(), Some(5), "{name}");
        assert_eq!(details.message, IN_FLIGHT, "{name}");
        assert_eq!(err.status(), Some(409), "{name}");
        assert_eq!(err.request_id(), Some("req-409"), "{name}");
        assert_eq!(err.gateway_code(), None, "{name}");
        assert!(err.gateway_details().is_some(), "{name}");
        assert_eq!(requests(&server).await.len(), 1, "{name}: the SDK retried");
    }
}

#[tokio::test]
async fn unkeyed_409_keeps_its_mapping() {
    let server = MockServer::start().await;
    for route in [CHAT, MESSAGES, RESPONSES] {
        mount_status(&server, route, in_flight(false)).await;
    }
    let gw = client(&server.uri());

    for err in [
        gw.chat(chat_request()).await.unwrap_err(),
        gw.message(message_request()).await.unwrap_err(),
        gw.response(response_request()).await.unwrap_err(),
        gw.chat_with_options(chat_request(), RequestOptions::new())
            .await
            .unwrap_err(),
    ] {
        assert!(
            matches!(err, OtariError::BatchNotComplete { .. }),
            "{err:?}"
        );
    }
    let err = gw.completion(params()).await.unwrap_err();
    let OtariError::Provider { message, .. } = &err else {
        panic!("expected Provider, got {err:?}");
    };
    assert!(message.starts_with("HTTP 409"), "{message}");
}

#[tokio::test]
async fn retry_after_secs_needs_an_integer() {
    let server = MockServer::start().await;
    mount_status(
        &server,
        CHAT,
        ResponseTemplate::new(409)
            .insert_header("Retry-After", "Wed, 21 Oct 2026 07:28:00 GMT")
            .set_body_json(json!({ "detail": IN_FLIGHT })),
    )
    .await;
    let err = client(&server.uri())
        .chat_with_options(chat_request(), keyed())
        .await
        .unwrap_err();
    let details = err.gateway_details().unwrap();
    assert_eq!(
        details.retry_after.as_deref(),
        Some("Wed, 21 Oct 2026 07:28:00 GMT")
    );
    assert_eq!(details.retry_after_secs(), None);
}

/// The gateway's reuse 422 carries no error code, and plain validation errors
/// are 422 too, so a keyed 422 stays an invalid request.
#[tokio::test]
async fn keyed_422_stays_invalid_request() {
    for (name, route, call) in keyed_calls() {
        let server = MockServer::start().await;
        mount_status(
            &server,
            route,
            ResponseTemplate::new(422)
                .insert_header("Otari-Request-ID", "req-422")
                .set_body_json(error_body(REUSED, route == MESSAGES)),
        )
        .await;
        let gw = client(&server.uri());

        let err = call(&gw, keyed()).await.unwrap_err();
        let OtariError::InvalidRequest { message, .. } = &err else {
            panic!("{name}: expected InvalidRequest, got {err:?}");
        };
        assert!(message.contains("already used"), "{name}: {message}");
        assert_eq!(requests(&server).await.len(), 1, "{name}");
    }
}

#[tokio::test]
async fn keyed_gateway_400_maps_normally() {
    let server = MockServer::start().await;
    mount_status(
        &server,
        CHAT,
        ResponseTemplate::new(400).set_body_json(json!({
            "detail": "Idempotency-Key must be 1 to 255 printable ASCII characters."
        })),
    )
    .await;
    let err = client(&server.uri())
        .chat_with_options(chat_request(), keyed())
        .await
        .unwrap_err();
    assert!(matches!(err, OtariError::InvalidRequest { .. }), "{err:?}");
}

#[tokio::test]
async fn replay_flag_reads_the_header() {
    for (value, expected) in [
        (Some("true"), true),
        (Some("True"), true),
        (None, false),
        (Some("false"), false),
        (Some("garbage"), false),
    ] {
        let server = MockServer::start().await;
        for route in [CHAT, MESSAGES, RESPONSES] {
            mount_ok(&server, route, chat_body(), value).await;
        }
        let gw = client(&server.uri());
        let view = gw.with_diagnostics();
        let flags = [
            view.completion_with_options(params(), keyed())
                .await
                .unwrap()
                .1,
            view.chat_with_options(chat_request(), keyed())
                .await
                .unwrap()
                .1,
            view.message_with_options(message_request(), keyed())
                .await
                .unwrap()
                .1,
            view.response_with_options(response_request(), keyed())
                .await
                .unwrap()
                .1,
        ];
        for metadata in flags {
            assert_eq!(metadata.idempotent_replayed(), expected, "{value:?}");
            assert_eq!(metadata.request_id(), Some("req-original"));
        }

        // The plain methods return the body unchanged.
        let body = gw
            .message_with_options(message_request(), keyed())
            .await
            .unwrap();
        assert_eq!(body, chat_body());
    }
}

#[tokio::test]
async fn same_params_give_identical_requests() {
    let server = ok_server().await;
    let gw = client(&server.uri());
    let mut tagged = params();
    tagged.temperature = Some(0.5);
    tagged.logit_bias = Some([("50256".to_string(), -100.0), ("1".to_string(), 2.0)].into());
    let mut again = params();
    again.temperature = Some(0.5);
    again.logit_bias = Some([("1".to_string(), 2.0), ("50256".to_string(), -100.0)].into());

    gw.completion_with_options(tagged, keyed()).await.unwrap();
    gw.completion_with_options(again, keyed()).await.unwrap();
    gw.message_with_options(message_request(), keyed())
        .await
        .unwrap();
    gw.message_with_options(message_request(), keyed())
        .await
        .unwrap();

    let received = requests(&server).await;
    assert_eq!(received.len(), 4);
    for pair in received.chunks(2) {
        assert_eq!(pair[0].body, pair[1].body);
        assert_eq!(pair[0].headers, pair[1].headers);
    }
}

#[tokio::test]
async fn keyed_503_is_sent_once() {
    let server = MockServer::start().await;
    mount_status(
        &server,
        CHAT,
        ResponseTemplate::new(503).set_body_json(json!({"detail": "down"})),
    )
    .await;
    let err = client(&server.uri())
        .completion_with_options(params(), keyed())
        .await
        .unwrap_err();
    assert!(matches!(err, OtariError::Provider { .. }), "{err:?}");
    assert_eq!(requests(&server).await.len(), 1);
}

#[tokio::test]
async fn keyed_sdk_timeout_is_sent_once() {
    let server = MockServer::start().await;
    mount_status(
        &server,
        CHAT,
        ResponseTemplate::new(200)
            .set_body_json(chat_body())
            .set_delay(Duration::from_millis(600)),
    )
    .await;
    let gw = client(&server.uri())
        .with_timeouts(Timeouts::new().total(Duration::from_millis(100)))
        .unwrap();
    let err = gw
        .chat_with_options(chat_request(), keyed())
        .await
        .unwrap_err();
    assert!(matches!(err, OtariError::Timeout { .. }), "{err:?}");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(requests(&server).await.len(), 1);
}

/// A server that reads one whole request per connection and closes it without
/// answering, the way a lost response looks to the client.
async fn resetting_server() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&accepted);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while let Ok(n) = socket.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if request_complete(&buf) {
                        break;
                    }
                }
                drop(socket);
            });
        }
    });
    (format!("http://{addr}"), accepted)
}

fn request_complete(buf: &[u8]) -> bool {
    let text = String::from_utf8_lossy(buf);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    body.len() >= length
}

#[tokio::test]
async fn keyed_transport_reset_is_sent_once() {
    let (base, accepted) = resetting_server().await;
    let gw = client(&base);
    for (name, _, call) in keyed_calls() {
        let before = accepted.load(Ordering::SeqCst);
        let err = call(&gw, keyed()).await.unwrap_err();
        assert!(matches!(err, OtariError::Http(_)), "{name}: {err:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(accepted.load(Ordering::SeqCst) - before, 1, "{name}");
    }
}
