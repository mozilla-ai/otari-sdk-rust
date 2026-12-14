//! Gateway SSE stream handling.
//!
//! The gateway emits Server-Sent Events whose terminal rules depend on the
//! endpoint:
//!
//! - Chat completions end with `data: [DONE]`. A stream that closes before
//!   `[DONE]` without any `finish_reason` yields a terminal truncation error.
//! - Responses end with `response.completed`, `response.incomplete` or
//!   `response.failed`, normally followed by `data: [DONE]`.
//! - Messages end with `message_stop`; `ping` keepalives are skipped.
//!
//! An error event (a top-level `error` object, or `"type": "error"`) ends any
//! stream with a single [`OtariError::Streaming`] carrying only the gateway's
//! message. Every terminal path (sentinel, terminal event, error, truncation)
//! drops the response body, and so does dropping the stream early. Error
//! messages never include the raw event payload.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventsource_stream::{Event, EventStreamError};
use futures::{Stream, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use tokio::time::{Instant, Sleep};

use crate::timeout::{timeout, TimeoutPhase};
use crate::types::{
    ChatCompletionChunk, ChoiceDelta, ChunkChoice, CompletionStream, CompletionUsage,
    FunctionDelta, Reasoning, ToolCallDelta,
};
use crate::OtariError;

/// A stream of raw SSE event payloads parsed as JSON `Value`s.
///
/// Used for the responses (`/responses`) and messages (`/messages`) event
/// streams, which (mirroring the Python reference) have no single typed chunk
/// model: callers get the raw parsed event. The stream ends after the
/// endpoint's terminal event or `[DONE]`, and fails with
/// [`OtariError::Streaming`] on an error event or a truncated body.
pub type RawValueStream =
    std::pin::Pin<Box<dyn futures::Stream<Item = Result<Value, OtariError>> + Send + 'static>>;

/// An SSE event stream decoded from a gateway response body.
///
/// Gotcha: the item type names `eventsource-stream` and `reqwest` types, so a
/// major bump of either is a breaking change for anything using this alias.
pub type EventStream = std::pin::Pin<
    Box<
        dyn futures::Stream<Item = Result<Event, EventStreamError<reqwest::Error>>>
            + Send
            + 'static,
    >,
>;

const PROVIDER: &str = "otari";
const SENTINEL: &str = "[DONE]";
const DEFAULT_ERROR_MESSAGE: &str = "An error occurred during streaming";

/// Which gateway endpoint a raw event stream comes from, which decides its
/// terminal events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RawStreamKind {
    /// No known terminal event: ends on `[DONE]` or end of body.
    Generic,
    /// `/responses`: ends on `response.completed`, `response.incomplete` or
    /// `response.failed` (or `[DONE]`).
    Responses,
    /// `/messages`: ends on `message_stop` (or `[DONE]`).
    Messages,
}

impl RawStreamKind {
    /// Whether `value` is this endpoint's terminal event.
    fn is_terminal(self, value: &Value) -> bool {
        let event_type = value.get("type").and_then(Value::as_str);
        match self {
            Self::Generic => false,
            Self::Responses => matches!(
                event_type,
                Some("response.completed" | "response.incomplete" | "response.failed")
            ),
            Self::Messages => event_type == Some("message_stop"),
        }
    }

    /// Whether the body may end without a terminal event or `[DONE]`.
    fn accepts_bare_eof(self) -> bool {
        self == Self::Generic
    }

    /// Whether `msg` is a keepalive that callers never see.
    fn is_keepalive(self, msg: &Event, value: &Value) -> bool {
        self == Self::Messages
            && (msg.event == "ping" || value.get("type").and_then(Value::as_str) == Some("ping"))
    }
}

/// Wrap an SSE event stream into a stream of raw JSON values.
///
/// The stream ends on the `[DONE]` sentinel or at end of body, and fails with
/// a single [`OtariError::Streaming`] on an error event. The client's
/// `response_stream` and `message_stream` additionally enforce their
/// endpoint's terminal event.
pub fn raw_value_stream(source: EventStream) -> RawValueStream {
    raw_value_stream_for(source, RawStreamKind::Generic)
}

/// Wrap an SSE event stream into a stream of raw JSON values, enforcing the
/// terminal rules of the endpoint `kind`.
pub(crate) fn raw_value_stream_for(source: EventStream, kind: RawStreamKind) -> RawValueStream {
    // The state owns the body; returning `None` as the next state drops it,
    // so no terminal path keeps the connection open.
    let stream = futures::stream::unfold(Some(source), move |source| async move {
        let mut source = source?;
        loop {
            let Some(event) = source.next().await else {
                if kind.accepts_bare_eof() {
                    return None;
                }
                return Some((Err(truncated("stream ended before completion")), None));
            };
            let msg = match event {
                Ok(msg) => msg,
                Err(e) => return Some((Err(transport_error(e)), None)),
            };
            let data = msg.data.trim();
            if data == SENTINEL {
                return None;
            }
            if data.is_empty() {
                // A data-less event (such as a bare `event: ping`) carries
                // nothing to yield unless it names an error.
                if msg.event == "error" {
                    return Some((Err(streaming(DEFAULT_ERROR_MESSAGE)), None));
                }
                continue;
            }
            let value = match serde_json::from_str::<Value>(data) {
                Ok(value) => value,
                Err(e) => return Some((Err(parse_error("event", &e)), None)),
            };
            if let Some(message) = stream_error_message(&msg.event, &value) {
                return Some((Err(streaming(message)), None));
            }
            if kind.is_keepalive(&msg, &value) {
                continue;
            }
            // Nothing after the terminal event is read.
            let next = if kind.is_terminal(&value) {
                None
            } else {
                Some(source)
            };
            return Some((Ok(value), next));
        }
    });

    Box::pin(stream)
}

/// The caller-facing message of an error event, or `None` when `value` is not
/// one. Only the gateway's `message` string is kept, never the rest of the
/// payload.
fn stream_error_message(event_name: &str, value: &Value) -> Option<String> {
    let nested = value.get("error").filter(|e| !e.is_null());
    let is_error_type = value.get("type").and_then(Value::as_str) == Some("error");
    if nested.is_none() && !is_error_type && event_name != "error" {
        return None;
    }
    let message = nested
        .and_then(|e| e.get("message"))
        .or_else(|| is_error_type.then(|| value.get("message")).flatten())
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_ERROR_MESSAGE);
    Some(message.to_owned())
}

fn streaming(message: impl Into<String>) -> OtariError {
    OtariError::Streaming {
        provider: PROVIDER.into(),
        message: message.into().into(),
    }
}

fn truncated(what: &str) -> OtariError {
    streaming(format!("{what}; the response was truncated"))
}

/// A decode failure, reported by position and category only: serde's own
/// message can quote values from the payload.
fn parse_error(what: &str, e: &serde_json::Error) -> OtariError {
    streaming(format!(
        "Failed to parse {what}: {:?} error at line {} column {}",
        e.classify(),
        e.line(),
        e.column()
    ))
}

/// A failure reading the body. A timeout keeps its `reqwest::Error` so the
/// caller can tell it from a truncated stream; the SSE decoder's errors are
/// replaced by fixed messages because its parser error quotes the input.
fn transport_error(e: EventStreamError<reqwest::Error>) -> OtariError {
    match e {
        EventStreamError::Transport(e) if e.is_timeout() => OtariError::Http(e.without_url()),
        EventStreamError::Transport(e) => streaming(e.without_url().to_string()),
        EventStreamError::Utf8(_) => streaming("stream body is not valid UTF-8"),
        EventStreamError::Parser(_) => streaming("stream body is not a valid event stream"),
    }
}

/// Ends a body stream once no item has arrived for `after`, and records that
/// it did so in `fired`. Every item resets the timer, so keepalive bytes count
/// as activity even though the SSE decoder drops them. Ending the stream drops
/// the body, which closes the connection.
pub(crate) struct IdleBody<S> {
    inner: Option<S>,
    sleep: Pin<Box<Sleep>>,
    after: Duration,
    fired: Arc<AtomicBool>,
}

impl<S> IdleBody<S> {
    pub(crate) fn new(inner: S, after: Duration, fired: Arc<AtomicBool>) -> Self {
        Self {
            inner: Some(inner),
            sleep: Box::pin(tokio::time::sleep(after)),
            after,
            fired,
        }
    }
}

impl<S: Stream + Unpin> Stream for IdleBody<S> {
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = &mut *self;
        let Some(inner) = this.inner.as_mut() else {
            return Poll::Ready(None);
        };
        match inner.poll_next_unpin(cx) {
            Poll::Ready(Some(item)) => {
                let deadline = Instant::now() + this.after;
                this.sleep.as_mut().reset(deadline);
                Poll::Ready(Some(item))
            }
            Poll::Ready(None) => {
                this.inner = None;
                Poll::Ready(None)
            }
            Poll::Pending => {
                if this.sleep.as_mut().poll(cx).is_ready() {
                    this.fired.store(true, Ordering::Release);
                    this.inner = None;
                    return Poll::Ready(None);
                }
                Poll::Pending
            }
        }
    }
}

/// The idle limit of one stream: whether its [`IdleBody`] cut the body off.
#[derive(Clone, Default)]
pub(crate) struct IdleWatch {
    state: Option<(Duration, Arc<AtomicBool>)>,
}

impl IdleWatch {
    /// A watch for an idle limit of `after`, or a no-op watch for `None`.
    pub(crate) fn new(after: Option<Duration>) -> Self {
        Self {
            state: after.map(|after| (after, Arc::new(AtomicBool::new(false)))),
        }
    }

    /// Bound `body` by the idle limit, if any.
    pub(crate) fn body<S>(&self, body: S) -> Pin<Box<dyn Stream<Item = S::Item> + Send>>
    where
        S: Stream + Send + 'static,
    {
        let body = Box::pin(body);
        match &self.state {
            Some((after, fired)) => Box::pin(IdleBody::new(body, *after, Arc::clone(fired))),
            None => body,
        }
    }

    /// Report the end of `stream` as [`OtariError::Timeout`] when the idle
    /// limit caused it. Whatever the decoder made of the cut-off body (a
    /// clean end or a truncation error) is replaced by one timeout error.
    pub(crate) fn wrap<T: Send + 'static>(
        &self,
        stream: Pin<Box<dyn Stream<Item = Result<T, OtariError>> + Send>>,
    ) -> Pin<Box<dyn Stream<Item = Result<T, OtariError>> + Send>> {
        let Some((after, fired)) = self.state.clone() else {
            return stream;
        };
        let wrapped = futures::stream::unfold(Some(stream), move |stream| {
            let fired = Arc::clone(&fired);
            async move {
                let mut stream = stream?;
                let item = stream.next().await;
                let cut_off = fired.load(Ordering::Acquire);
                match item {
                    Some(Ok(value)) => Some((Ok(value), Some(stream))),
                    None | Some(Err(_)) if cut_off => {
                        Some((Err(timeout(TimeoutPhase::Idle, after)), None))
                    }
                    Some(Err(e)) => Some((Err(e), None)),
                    None => None,
                }
            }
        });
        Box::pin(wrapped)
    }
}

/// Field names that providers use for reasoning/thinking content in deltas.
const REASONING_FIELD_NAMES: &[&str] = &["reasoning", "reasoning_content", "thinking", "think"];

pub struct GatewayStream {
    source: EventStream,
    model: String,
}

impl GatewayStream {
    pub fn new(source: EventStream, model: String) -> Self {
        Self { source, model }
    }
}

impl TryInto<CompletionStream> for GatewayStream {
    type Error = OtariError;

    fn try_into(self) -> Result<CompletionStream, Self::Error> {
        let GatewayStream { source, model } = self;

        let state = ChatStreamState {
            source,
            model,
            finished: false,
        };

        // The state owns the body; every terminal path returns `None` as the
        // next state, which drops it and stops further reads.
        let stream = futures::stream::unfold(Some(state), |state| async move {
            let mut state = state?;
            loop {
                let Some(event) = state.source.next().await else {
                    // A clean end of stream without the [DONE] sentinel means the
                    // completion was cut off, unless a choice already reported a
                    // finish_reason (some OpenAI-compatible servers omit [DONE]).
                    if state.finished {
                        return None;
                    }
                    let err = truncated("stream ended before the [DONE] sentinel");
                    return Some((Err(err), None));
                };

                let msg = match event {
                    Ok(msg) => msg,
                    Err(e) => return Some((Err(transport_error(e)), None)),
                };
                let data = msg.data.trim();
                if data == SENTINEL {
                    return None;
                }
                if data.is_empty() {
                    continue;
                }

                let raw = match serde_json::from_str::<GatewayChunkRaw>(data) {
                    Ok(raw) => raw,
                    Err(e) => return Some((Err(parse_error("chunk", &e)), None)),
                };
                // A failure after the response started arrives as an error
                // event, which has no choices. The trailing [DONE] is never read.
                if let Some(error) = &raw.error {
                    let err = streaming(error_event_message(error));
                    return Some((Err(err), None));
                }
                let chunk = raw.into_chunk(&state.model);
                if chunk.choices.iter().any(|c| c.finish_reason.is_some()) {
                    state.finished = true;
                }
                // With `include_usage`, the final chunk has no choices and
                // carries the token usage; only fully empty chunks are skipped.
                if chunk.choices.is_empty() && chunk.usage.is_none() {
                    continue;
                }
                return Some((Ok(chunk), Some(state)));
            }
        });

        Ok(Box::pin(stream))
    }
}

/// Progress of a chat completion stream, used to tell a complete stream from
/// a truncated one when the connection closes.
struct ChatStreamState {
    source: EventStream,
    model: String,
    /// A choice reported a `finish_reason`.
    finished: bool,
}

/// Raw streaming chunk from the gateway (OpenAI format with extra fields).
#[derive(Debug, Deserialize)]
struct GatewayChunkRaw {
    id: Option<String>,
    object: Option<String>,
    created: Option<i64>,
    model: Option<String>,
    choices: Option<Vec<RawChunkChoice>>,
    usage: Option<RawUsage>,
    system_fingerprint: Option<String>,
    error: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RawChunkChoice {
    index: Option<u32>,
    delta: Option<RawDelta>,
    finish_reason: Option<String>,
    logprobs: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RawDelta {
    role: Option<String>,
    content: Option<String>,
    tool_calls: Option<Vec<RawToolCallDelta>>,
    refusal: Option<String>,
    /// Catch reasoning fields.
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Deserialize)]
struct RawToolCallDelta {
    index: Option<u32>,
    id: Option<String>,
    #[serde(rename = "type")]
    tool_type: Option<String>,
    function: Option<RawFunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct RawFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[allow(clippy::struct_field_names)]
#[derive(Debug, Deserialize)]
struct RawUsage {
    prompt_tokens: Option<u32>,
    completion_tokens: Option<u32>,
    total_tokens: Option<u32>,
}

impl GatewayChunkRaw {
    fn into_chunk(self, fallback_model: &str) -> ChatCompletionChunk {
        let choices = self
            .choices
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                let delta = c.delta.map(|d| {
                    let reasoning = extract_delta_reasoning(&d.extra);
                    let tool_calls = d.tool_calls.map(|tcs| {
                        tcs.into_iter()
                            .map(|tc| ToolCallDelta {
                                index: tc.index,
                                id: tc.id,
                                tool_type: tc.tool_type,
                                function: tc.function.map(|f| FunctionDelta {
                                    name: f.name,
                                    arguments: f.arguments,
                                }),
                            })
                            .collect()
                    });

                    let role = d.role.and_then(|r| match r.as_str() {
                        "assistant" => Some(crate::types::Role::Assistant),
                        "system" => Some(crate::types::Role::System),
                        "user" => Some(crate::types::Role::User),
                        "tool" => Some(crate::types::Role::Tool),
                        _ => None,
                    });

                    ChoiceDelta {
                        role,
                        content: d.content,
                        tool_calls,
                        reasoning,
                        refusal: d.refusal,
                    }
                });

                ChunkChoice {
                    index: c.index.unwrap_or(0),
                    delta: delta.unwrap_or_default(),
                    finish_reason: c.finish_reason,
                    logprobs: c.logprobs,
                }
            })
            .collect();

        let usage = self.usage.map(|u| {
            let prompt = u.prompt_tokens.unwrap_or(0);
            let completion = u.completion_tokens.unwrap_or(0);
            let total = u.total_tokens.unwrap_or(prompt + completion);
            CompletionUsage {
                prompt_tokens: prompt,
                completion_tokens: completion,
                total_tokens: total,
            }
        });

        ChatCompletionChunk {
            id: self.id.unwrap_or_default(),
            object: self
                .object
                .unwrap_or_else(|| "chat.completion.chunk".to_string()),
            created: self.created.unwrap_or(0),
            model: self.model.unwrap_or_else(|| fallback_model.to_string()),
            choices,
            usage,
            system_fingerprint: self.system_fingerprint,
        }
    }
}

/// Extract the gateway's caller-facing message without exposing other fields.
fn error_event_message(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_ERROR_MESSAGE)
        .to_owned()
}

/// Extract reasoning content from a delta's extra fields.
fn extract_delta_reasoning(extra: &serde_json::Map<String, Value>) -> Option<Reasoning> {
    for field in REASONING_FIELD_NAMES {
        if let Some(val) = extra.get(*field) {
            if let Some(text) = val.as_str() {
                if !text.is_empty() {
                    return Some(Reasoning::new(text));
                }
            } else if let Some(content) = val.get("content").and_then(|c| c.as_str()) {
                if !content.is_empty() {
                    return Some(Reasoning::new(content));
                }
            }
        }
    }
    None
}
