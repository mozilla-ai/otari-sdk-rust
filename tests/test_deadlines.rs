//! SDK-enforced timeouts, against raw socket fixtures that can stall at any
//! point of a response.
//!
//! Durations are short and bounds loose: a limit `t` must not fire before
//! `0.8 * t` and must fire before `t + 1.5 s`.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use futures::StreamExt;
use otari::control_plane::apis::keys_api;
use otari::{
    CompletionParams, Config, InlineCost, Message, Otari, OtariError, Timeout, TimeoutPhase,
    Timeouts,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const T: Duration = Duration::from_millis(200);
const SLACK: Duration = Duration::from_millis(1500);
/// Long enough that only a limit can end the wait.
const STALL: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(50);

const CHAT_CHUNK: &str = "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":0,\
    \"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n";
const CHAT_LAST: &str = "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"created\":0,\
    \"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
const RESPONSES_EVENT: &str = "data: {\"type\":\"response.created\"}\n\n";
const MESSAGES_EVENT: &str = "event: message_start\ndata: {\"type\":\"message_start\"}\n\n";
const MESSAGES_LAST: &str = "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
const PING: &str = "event: ping\ndata: {\"type\":\"ping\"}\n\n";
const KEEPALIVE: &str = ": keepalive\n\n";
const COMPLETION_JSON: &str = r#"{"id":"c","object":"chat.completion","created":0,"model":"m","choices":[{"index":0,"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}]}"#;
const SSE_HEAD: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";

type Handler = fn(TcpStream, Events) -> Pin<Box<dyn Future<Output = ()> + Send>>;

/// What a fixture observed: the request head, and when the client closed.
#[derive(Clone)]
struct Events(mpsc::UnboundedSender<Event>);

#[derive(Debug)]
enum Event {
    Request(String),
    Closed(Instant),
}

struct Fixture {
    base: String,
    events: mpsc::UnboundedReceiver<Event>,
}

impl Fixture {
    async fn start(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, events) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let events = Events(tx.clone());
                tokio::spawn(async move {
                    let head = read_request(&mut socket).await;
                    let _ = events.0.send(Event::Request(head));
                    handler(socket, events).await;
                });
            }
        });
        Self { base, events }
    }

    fn client(&self) -> Otari {
        Otari::from_config(Config {
            api_key: None,
            api_base: Some(self.base.clone()),
            extra: [
                ("platform_mode".to_string(), "true".to_string()),
                ("platform_token".to_string(), "tk".to_string()),
            ]
            .into(),
        })
        .unwrap()
    }

    fn timed(&self, timeouts: Timeouts) -> Otari {
        self.client().with_timeouts(timeouts).unwrap()
    }

    /// The request head of the next connection.
    async fn request(&mut self) -> String {
        loop {
            match self.events.recv().await.unwrap() {
                Event::Request(head) => return head,
                Event::Closed(_) => {}
            }
        }
    }

    /// When the client next closed a connection.
    async fn closed(&mut self) -> Instant {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Event::Closed(at) = self.events.recv().await.unwrap() {
                    return at;
                }
            }
        })
        .await
        .expect("the client never closed the connection")
    }
}

/// Read the request head and any `Content-Length` body.
async fn read_request(socket: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = socket.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf);
        if let Some(end) = text.find("\r\n\r\n") {
            let head = text[..end].to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if buf.len() >= end + 4 + length {
                return head;
            }
        }
    }
    String::from_utf8_lossy(&buf).to_ascii_lowercase()
}

/// Wait for the client to close the socket, then report it.
async fn await_close(mut socket: TcpStream, events: Events) {
    let mut buf = [0u8; 1024];
    let deadline = tokio::time::sleep(STALL);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            read = socket.read(&mut buf) => match read {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            },
            () = &mut deadline => return,
        }
    }
    let _ = events.0.send(Event::Closed(Instant::now()));
}

async fn chunk(socket: &mut TcpStream, data: &str) {
    let _ = socket
        .write_all(format!("{:x}\r\n{data}\r\n", data.len()).as_bytes())
        .await;
}

async fn end_chunks(socket: &mut TcpStream) {
    let _ = socket.write_all(b"0\r\n\r\n").await;
}

fn json_response(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

// ----- Fixtures -----

/// F2: headers arrive after `STALL`.
fn slow_headers(socket: TcpStream, events: Events) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(await_close(socket, events))
}

/// F2 with a short delay: headers and a JSON body arrive after 3 * T.
fn late_json(mut socket: TcpStream, events: Events) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        tokio::time::sleep(3 * T).await;
        let _ = socket
            .write_all(json_response(COMPLETION_JSON).as_bytes())
            .await;
        await_close(socket, events).await;
    })
}

/// F3: a `Content-Length` body cut in half, then a stall.
fn stalled_body(mut socket: TcpStream, events: Events) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let response = json_response(COMPLETION_JSON);
        let half = response.len() - COMPLETION_JSON.len() / 2;
        let _ = socket.write_all(&response.as_bytes()[..half]).await;
        await_close(socket, events).await;
    })
}

/// F4: SSE headers and one event per kind, then a stall.
fn stream_stall(mut socket: TcpStream, events: Events) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let _ = socket.write_all(SSE_HEAD.as_bytes()).await;
        chunk(&mut socket, CHAT_CHUNK).await;
        await_close(socket, events).await;
    })
}

fn raw_stream_stall(
    mut socket: TcpStream,
    events: Events,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let _ = socket.write_all(SSE_HEAD.as_bytes()).await;
        // Both raw kinds accept this event, so one fixture serves both.
        chunk(&mut socket, RESPONSES_EVENT).await;
        await_close(socket, events).await;
    })
}

/// F5: keepalive comments every TICK for 3 * T, then a complete chat stream.
fn keepalive_chat(
    mut socket: TcpStream,
    events: Events,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let _ = socket.write_all(SSE_HEAD.as_bytes()).await;
        ticks(&mut socket, KEEPALIVE).await;
        chunk(&mut socket, CHAT_CHUNK).await;
        ticks(&mut socket, KEEPALIVE).await;
        chunk(&mut socket, CHAT_LAST).await;
        end_chunks(&mut socket).await;
        await_close(socket, events).await;
    })
}

/// F5, `/messages` form: `event: ping` every TICK for 3 * T.
fn keepalive_messages(
    mut socket: TcpStream,
    events: Events,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let _ = socket.write_all(SSE_HEAD.as_bytes()).await;
        ticks(&mut socket, PING).await;
        chunk(&mut socket, MESSAGES_EVENT).await;
        ticks(&mut socket, PING).await;
        chunk(&mut socket, MESSAGES_LAST).await;
        end_chunks(&mut socket).await;
        await_close(socket, events).await;
    })
}

async fn ticks(socket: &mut TcpStream, frame: &str) {
    let until = Instant::now() + 3 * T;
    while Instant::now() < until {
        chunk(socket, frame).await;
        tokio::time::sleep(TICK).await;
    }
}

/// F6: a chat event every TICK for 3 * T, then `[DONE]`.
fn long_stream(mut socket: TcpStream, events: Events) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let _ = socket.write_all(SSE_HEAD.as_bytes()).await;
        ticks(&mut socket, CHAT_CHUNK).await;
        chunk(&mut socket, CHAT_LAST).await;
        end_chunks(&mut socket).await;
        await_close(socket, events).await;
    })
}

/// A JSON response right away.
fn quick_json(mut socket: TcpStream, events: Events) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        let _ = socket
            .write_all(json_response(COMPLETION_JSON).as_bytes())
            .await;
        await_close(socket, events).await;
    })
}

// ----- Helpers -----

fn params() -> CompletionParams {
    CompletionParams::new("openai:gpt-4o", vec![Message::user("Hi")])
}

fn assert_timeout(err: &OtariError, phase: TimeoutPhase, after: Duration) {
    match err {
        OtariError::Timeout {
            phase: got,
            after: got_after,
        } => {
            assert_eq!(*got, phase, "{err}");
            assert_eq!(*got_after, Some(after), "{err}");
        }
        other => panic!("expected a {phase} timeout, got {other:?}"),
    }
}

fn assert_elapsed_within(start: Instant, limit: Duration) {
    let elapsed = start.elapsed();
    assert!(
        elapsed >= limit.mul_f32(0.8),
        "fired early after {elapsed:?}"
    );
    assert!(elapsed < limit + SLACK, "fired late after {elapsed:?}");
}

// ----- B1: total, buffered -----

#[tokio::test]
async fn b1_total_bounds_waiting_for_headers() {
    let fx = Fixture::start(slow_headers).await;
    let client = fx.timed(Timeouts::new().total(T));
    let start = Instant::now();
    let err = client.completion(params()).await.unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);
    assert_elapsed_within(start, T);
}

#[tokio::test]
async fn b1_total_bounds_a_stalled_body() {
    let fx = Fixture::start(stalled_body).await;
    let client = fx.timed(Timeouts::new().total(T));
    let start = Instant::now();
    let err = client.completion(params()).await.unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);
    assert_elapsed_within(start, T);
}

#[tokio::test]
async fn b1_total_bounds_typed_and_diagnostics_calls() {
    let fx = Fixture::start(slow_headers).await;
    let client = fx.timed(Timeouts::new().total(T));
    let err = client.chat(json!({"model": "m"})).await.unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);
    let err = client
        .with_diagnostics()
        .completion(params())
        .await
        .unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);
    let err = client
        .with_response_metadata()
        .message(json!({"model": "m"}))
        .await
        .unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);
}

// ----- B2: a gateway 504 is not an SDK timeout -----

#[tokio::test]
async fn b2_gateway_504_keeps_its_mapping() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(504).set_body_json(json!({"detail": "upstream timed out"})),
        )
        .mount(&server)
        .await;
    let client = Otari::from_config(Config::new("k").with_api_base(server.uri()))
        .unwrap()
        .with_timeouts(Timeouts::new().total(Duration::from_secs(5)))
        .unwrap();
    let err = client.completion(params()).await.unwrap_err();
    match err {
        OtariError::Provider { message, .. } => assert!(message.contains("Gateway timeout")),
        other => panic!("expected the 504 mapping, got {other:?}"),
    }
}

// ----- B4 / B5: caller deadline against SDK limit -----

#[tokio::test]
async fn b4_caller_deadline_yields_elapsed_and_closes() {
    let mut fx = Fixture::start(slow_headers).await;
    let client = fx.timed(Timeouts::new().total(Duration::from_secs(5)));
    let result = tokio::time::timeout(T, client.completion(params())).await;
    let dropped = Instant::now();
    assert!(result.is_err(), "the caller's Elapsed must win");
    let closed = fx.closed().await;
    assert!(closed.duration_since(dropped) < Duration::from_secs(1));
}

#[tokio::test]
async fn b5_sdk_limit_shorter_than_caller_deadline() {
    let fx = Fixture::start(slow_headers).await;
    let client = fx.timed(Timeouts::new().total(T));
    let result = tokio::time::timeout(Duration::from_secs(5), client.completion(params()))
        .await
        .expect("the SDK limit fires first");
    assert_timeout(&result.unwrap_err(), TimeoutPhase::Total, T);
}

// ----- B6: headers, streaming -----

#[tokio::test]
async fn b6_headers_bounds_opening_a_stream() {
    let fx = Fixture::start(slow_headers).await;
    let client = fx.timed(Timeouts::new().headers(T));
    let start = Instant::now();
    let Err(err) = client.completion_stream(params()).await else {
        panic!("the stream opened");
    };
    assert_timeout(&err, TimeoutPhase::Headers, T);
    assert_elapsed_within(start, T);
}

#[tokio::test]
async fn b6_headers_defaults_to_total() {
    let fx = Fixture::start(slow_headers).await;
    let client = fx.timed(Timeouts::new().total(T));
    let Err(err) = client.response_stream(json!({"model": "m"})).await else {
        panic!("the stream opened");
    };
    assert_timeout(&err, TimeoutPhase::Headers, T);
}

// ----- B7: idle, streaming -----

#[tokio::test]
async fn b7_idle_fails_a_stalled_chat_stream() {
    let mut fx = Fixture::start(stream_stall).await;
    let client = fx.timed(Timeouts::new().idle(T));
    let mut stream = client.completion_stream(params()).await.unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    let start = Instant::now();
    let err = stream.next().await.unwrap().unwrap_err();
    assert_timeout(&err, TimeoutPhase::Idle, T);
    assert_elapsed_within(start, T);
    assert!(stream.next().await.is_none());
    // Cutting the body off closes the connection.
    let closed = fx.closed().await;
    assert!(closed.duration_since(start) < T + SLACK);
}

#[tokio::test]
async fn b7_idle_fails_stalled_raw_streams() {
    let fx = Fixture::start(raw_stream_stall).await;
    let client = fx.timed(Timeouts::new().idle(T));
    for kind in ["responses", "messages"] {
        let mut stream = if kind == "responses" {
            client.response_stream(json!({"model": "m"})).await.unwrap()
        } else {
            client.message_stream(json!({"model": "m"})).await.unwrap()
        };
        assert!(stream.next().await.unwrap().is_ok(), "{kind}");
        let err = stream.next().await.unwrap().unwrap_err();
        assert_timeout(&err, TimeoutPhase::Idle, T);
        assert!(stream.next().await.is_none(), "{kind}");
    }
}

#[tokio::test]
async fn b7_idle_applies_to_diagnostics_streams() {
    let fx = Fixture::start(stream_stall).await;
    let client = fx.timed(Timeouts::new().idle(T));
    let mut stream = client
        .with_diagnostics()
        .completion_stream(params())
        .await
        .unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    let err = stream.next().await.unwrap().unwrap_err();
    assert_timeout(&err, TimeoutPhase::Idle, T);
    assert_eq!(stream.cost(), InlineCost::NotReported);

    let mut stream = client
        .with_response_metadata()
        .completion_stream(params())
        .await
        .unwrap()
        .data;
    assert!(stream.next().await.unwrap().is_ok());
    let err = stream.next().await.unwrap().unwrap_err();
    assert_timeout(&err, TimeoutPhase::Idle, T);
}

// ----- B8: keepalives reset idle -----

#[tokio::test]
async fn b8_keepalive_comments_reset_idle() {
    let fx = Fixture::start(keepalive_chat).await;
    let client = fx.timed(Timeouts::new().idle(T));
    let items: Vec<_> = client
        .completion_stream(params())
        .await
        .unwrap()
        .collect()
        .await;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(Result::is_ok), "{items:?}");
}

#[tokio::test]
async fn b8_ping_events_reset_idle() {
    let fx = Fixture::start(keepalive_messages).await;
    let client = fx.timed(Timeouts::new().idle(T));
    let items: Vec<_> = client
        .message_stream(json!({"model": "m"}))
        .await
        .unwrap()
        .collect()
        .await;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(Result::is_ok), "{items:?}");
}

// ----- B9: total never bounds a stream body -----

#[tokio::test]
async fn b9_total_does_not_bound_a_stream_body() {
    let fx = Fixture::start(long_stream).await;
    let client = fx.timed(Timeouts::new().total(T));
    let start = Instant::now();
    let items: Vec<_> = client
        .completion_stream(params())
        .await
        .unwrap()
        .collect()
        .await;
    assert!(start.elapsed() > T * 2);
    assert!(items.len() > 3);
    assert!(items.iter().all(Result::is_ok), "{items:?}");
}

// ----- B10: dropping a stream is silent and closes the socket -----

#[tokio::test]
async fn b10_drop_mid_stream_closes_the_connection() {
    let mut fx = Fixture::start(stream_stall).await;
    let client = fx.timed(Timeouts::new().idle(Duration::from_secs(5)));
    let mut stream = client.completion_stream(params()).await.unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    drop(stream);
    let dropped = Instant::now();
    let closed = fx.closed().await;
    assert!(closed.duration_since(dropped) < Duration::from_secs(1));
}

#[tokio::test]
async fn caller_timeout_on_a_stream_yields_elapsed() {
    let mut fx = Fixture::start(stream_stall).await;
    let client = fx.timed(Timeouts::new().idle(Duration::from_secs(5)));
    let mut stream = client.completion_stream(params()).await.unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    assert!(tokio::time::timeout(T, stream.next()).await.is_err());
    drop(stream);
    let dropped = Instant::now();
    assert!(fx.closed().await.duration_since(dropped) < Duration::from_secs(1));
}

// ----- B12: layering -----

#[tokio::test]
async fn b12_override_inherit_and_disable() {
    let fx = Fixture::start(late_json).await;
    let base = fx.timed(Timeouts::new().total(Duration::from_secs(5)));

    // A per-call clone overrides the client's limit.
    let tight = base
        .clone()
        .with_timeouts(Timeouts::new().total(T))
        .unwrap();
    let err = tight.completion(params()).await.unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);

    // An unset knob inherits.
    let inherited = tight
        .clone()
        .with_timeouts(Timeouts::new().idle(Duration::from_secs(1)))
        .unwrap();
    let err = inherited.completion(params()).await.unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);

    // Disabled turns the knob off for that clone only.
    let open = tight
        .clone()
        .with_timeouts(Timeouts::new().total(Timeout::Disabled))
        .unwrap();
    assert!(open.completion(params()).await.is_ok());
    assert_eq!(open.timeouts().total_timeout(), Some(Timeout::Disabled));
    assert_eq!(tight.timeouts().total_timeout(), Some(Timeout::After(T)));

    // The original client is unchanged.
    assert!(base.completion(params()).await.is_ok());
}

#[test]
fn b12_zero_duration_is_rejected() {
    let client = Otari::from_config(Config::new("k").with_api_base("http://localhost:1")).unwrap();
    for timeouts in [
        Timeouts::new().connect(Duration::ZERO),
        Timeouts::new().total(Duration::ZERO),
        Timeouts::new().headers(Duration::ZERO),
        Timeouts::new().idle(Duration::ZERO),
    ] {
        let Err(err) = client.clone().with_timeouts(timeouts) else {
            panic!("a zero duration was accepted");
        };
        assert!(matches!(err, OtariError::InvalidRequest { .. }), "{err:?}");
    }
}

#[tokio::test]
async fn connect_rebuild_keeps_auth_headers() {
    let mut fx = Fixture::start(quick_json).await;
    let client = fx.timed(Timeouts::new().connect(Duration::from_secs(5)));
    client.completion(params()).await.unwrap();
    let head = fx.request().await;
    assert!(head.contains("authorization: bearer tk"), "{head}");
    assert!(head.contains("user-agent: otari-rust/"), "{head}");
}

// ----- B13: generated-core paths -----

#[tokio::test]
async fn b13_list_models_is_bounded_by_total() {
    let fx = Fixture::start(slow_headers).await;
    let client = fx.timed(Timeouts::new().total(T));
    let start = Instant::now();
    let err = client.list_models(None).await.unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);
    assert_elapsed_within(start, T);
}

#[tokio::test]
async fn b13_control_plane_is_bounded_by_total() {
    let fx = Fixture::start(slow_headers).await;
    let client = fx.timed(Timeouts::new().total(T));
    let cp = client.control_plane("master").unwrap();

    let start = Instant::now();
    let err = cp.keys().get("k").await.unwrap_err();
    assert_timeout(&err, TimeoutPhase::Total, T);
    assert_elapsed_within(start, T);

    // Raw generated calls through the escape hatch are bounded too, and see
    // the HTTP client's own timeout error.
    let start = Instant::now();
    let err = keys_api::keys_get_key(cp.config(), "k").await.unwrap_err();
    match err {
        otari::control_plane::apis::Error::Reqwest(e) => assert!(e.is_timeout()),
        other => panic!("expected a reqwest timeout, got {other:?}"),
    }
    assert_elapsed_within(start, T);
}

// ----- B14: defaults are unchanged -----

#[tokio::test]
async fn b14_no_limits_by_default() {
    let fx = Fixture::start(late_json).await;
    let client = fx.client();
    assert_eq!(client.timeouts(), &Timeouts::new());
    assert!(client.completion(params()).await.is_ok());
}

#[tokio::test]
async fn b14_a_disabled_idle_never_ends_a_stream() {
    let fx = Fixture::start(stream_stall).await;
    let client = fx.timed(Timeouts::new().idle(Timeout::Disabled).total(T));
    let mut stream = client.completion_stream(params()).await.unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    assert!(tokio::time::timeout(3 * T, stream.next()).await.is_err());
}
