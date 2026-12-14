use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use futures::{Stream, StreamExt};
use reqwest::header::HeaderMap;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::models::response::GatewayResponse;
use super::models::stream::{EventStream, IdleWatch};
use super::{
    decode_completion, decode_events, decode_typed, gen_models, models, GatewayStream, Otari,
    RawStreamKind, RequestOptions,
};
use crate::error::{OtariError, Result};
use crate::types::{ChatCompletion, CompletionParams, CompletionStream, RawValueStream};

const REQUEST_ID_HEADER: &str = "Otari-Request-ID";
const PROVIDER_HEADER: &str = "Otari-Provider";
const MODEL_HEADER: &str = "Otari-Model";
const ATTEMPT_COUNT_HEADER: &str = "Otari-Attempt-Count";
const FALLBACK_HEADER: &str = "Otari-Fallback";
const DEPLOYMENT_PAID_HEADER: &str = "Otari-Deployment-Paid";
const DURATION_MS_HEADER: &str = "Otari-Response-Duration-Ms";
const IDEMPOTENT_REPLAYED_HEADER: &str = "Otari-Idempotent-Replayed";

/// An inference payload or stream paired with metadata from its HTTP response.
#[derive(Debug)]
pub struct OtariResponse<T> {
    /// The same payload or stream returned by the corresponding method on [`Otari`].
    pub data: T,
    /// The gateway's request ID, when present in the response headers.
    pub request_id: Option<String>,
}

/// Inference methods that include the gateway's request ID in successful responses.
///
/// For the served-by headers and inline cost, use [`Otari::with_diagnostics`].
///
/// Obtain this view with [`Otari::with_response_metadata`]. When a streaming method
/// returns, the HTTP response is open and the request ID can be read before polling
/// the stream in [`OtariResponse::data`].
pub struct WithResponseMetadata<'a> {
    client: &'a Otari,
}

impl<'a> WithResponseMetadata<'a> {
    pub(super) fn new(client: &'a Otari) -> Self {
        Self { client }
    }

    /// Call [`Otari::completion`] with response metadata.
    pub async fn completion(
        &self,
        params: CompletionParams,
    ) -> Result<OtariResponse<ChatCompletion>> {
        self.completion_with_options(params, RequestOptions::new())
            .await
    }

    /// Call [`Otari::completion_with_options`] with response metadata.
    ///
    /// [`OtariResponse`] has no replay flag; use
    /// [`WithDiagnostics::completion_with_options`] to see whether the gateway
    /// replayed a stored answer.
    pub async fn completion_with_options(
        &self,
        params: CompletionParams,
        options: RequestOptions,
    ) -> Result<OtariResponse<ChatCompletion>> {
        self.client
            .bounded(async {
                let response = self.client.post_completion(params, &options).await?;
                let request_id = request_id(&response);
                let data = decode_completion(response).await?;
                Ok(OtariResponse { data, request_id })
            })
            .await
    }

    /// Call [`Otari::completion_stream`] with response metadata.
    pub async fn completion_stream(
        &self,
        params: CompletionParams,
    ) -> Result<OtariResponse<CompletionStream>> {
        let (response, model) = self.client.open_completion_stream(params).await?;
        let request_id = request_id(&response);
        let idle = self.client.idle_watch();
        let data = GatewayStream::new(decode_events(response, &idle), model).try_into()?;
        Ok(OtariResponse {
            data: idle.wrap(data),
            request_id,
        })
    }

    /// Call [`Otari::chat`] with response metadata.
    pub async fn chat(&self, body: Value) -> Result<OtariResponse<gen_models::ChatCompletion>> {
        self.chat_with_options(body, RequestOptions::new()).await
    }

    /// Call [`Otari::chat_with_options`] with response metadata.
    pub async fn chat_with_options(
        &self,
        body: Value,
        options: RequestOptions,
    ) -> Result<OtariResponse<gen_models::ChatCompletion>> {
        self.post_typed("/chat/completions", &body, &options).await
    }

    /// Call [`Otari::response`] with response metadata.
    pub async fn response(&self, body: Value) -> Result<OtariResponse<Value>> {
        self.response_with_options(body, RequestOptions::new())
            .await
    }

    /// Call [`Otari::response_with_options`] with response metadata.
    pub async fn response_with_options(
        &self,
        body: Value,
        options: RequestOptions,
    ) -> Result<OtariResponse<Value>> {
        self.post_typed("/responses", &body, &options).await
    }

    /// Call [`Otari::message`] with response metadata.
    pub async fn message(&self, body: Value) -> Result<OtariResponse<Value>> {
        self.message_with_options(body, RequestOptions::new()).await
    }

    /// Call [`Otari::message_with_options`] with response metadata.
    pub async fn message_with_options(
        &self,
        body: Value,
        options: RequestOptions,
    ) -> Result<OtariResponse<Value>> {
        self.post_typed("/messages", &body, &options).await
    }

    /// Call [`Otari::response_stream`] with response metadata.
    pub async fn response_stream(&self, body: Value) -> Result<OtariResponse<RawValueStream>> {
        self.raw_stream("/responses", body, RawStreamKind::Responses)
            .await
    }

    /// Call [`Otari::message_stream`] with response metadata.
    pub async fn message_stream(&self, body: Value) -> Result<OtariResponse<RawValueStream>> {
        self.raw_stream("/messages", body, RawStreamKind::Messages)
            .await
    }

    async fn post_typed<R: DeserializeOwned>(
        &self,
        route: &str,
        body: &Value,
        options: &RequestOptions,
    ) -> Result<OtariResponse<R>> {
        self.client
            .bounded(async {
                let response = self.client.post_json(route, body, options).await?;
                let request_id = request_id(&response);
                let data = decode_typed(response).await?;
                Ok(OtariResponse { data, request_id })
            })
            .await
    }

    async fn raw_stream(
        &self,
        route: &str,
        body: Value,
        kind: RawStreamKind,
    ) -> Result<OtariResponse<RawValueStream>> {
        let response = self.client.open_raw_stream(route, body).await?;
        let request_id = request_id(&response);
        let idle = self.client.idle_watch();
        let data = models::stream::raw_value_stream_for(decode_events(response, &idle), kind);
        Ok(OtariResponse {
            data: idle.wrap(data),
            request_id,
        })
    }
}

fn request_id(response: &reqwest::Response) -> Option<String> {
    header_str(response.headers(), REQUEST_ID_HEADER)
}

/// A successful inference call's per-call diagnostics, read from its own HTTP
/// response.
///
/// Every field is optional: a header that is missing or malformed leaves only
/// that field absent, and absent is not zero. The values never come from the
/// response body, so [`Self::model`] is not inferred from the payload's model.
///
/// Obtain this from the methods on [`Otari::with_diagnostics`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResponseMetadata {
    request_id: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    attempt_count: Option<u32>,
    fallback: Option<bool>,
    deployment_paid: Option<bool>,
    duration_ms: Option<u64>,
    idempotent_replayed: bool,
    cost: InlineCost,
}

impl ResponseMetadata {
    fn from_headers(headers: &HeaderMap) -> Self {
        Self {
            request_id: header_str(headers, REQUEST_ID_HEADER),
            provider: header_str(headers, PROVIDER_HEADER),
            model: header_str(headers, MODEL_HEADER),
            attempt_count: header_str(headers, ATTEMPT_COUNT_HEADER).and_then(|v| v.parse().ok()),
            fallback: header_str(headers, FALLBACK_HEADER).and_then(|v| parse_bool(&v)),
            deployment_paid: header_str(headers, DEPLOYMENT_PAID_HEADER)
                .and_then(|v| parse_bool(&v)),
            duration_ms: header_str(headers, DURATION_MS_HEADER).and_then(|v| v.parse().ok()),
            idempotent_replayed: header_str(headers, IDEMPOTENT_REPLAYED_HEADER)
                .is_some_and(|v| v.eq_ignore_ascii_case("true")),
            cost: InlineCost::NotReported,
        }
    }

    /// The gateway's request ID (`Otari-Request-ID`).
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }

    /// The configured provider instance that served the call (`Otari-Provider`),
    /// such as `openai` or `azure-eu`. It is an instance name, not necessarily
    /// the provider type.
    pub fn provider(&self) -> Option<&str> {
        self.provider.as_deref()
    }

    /// The model the provider was sent, without the instance prefix
    /// (`Otari-Model`). The gateway omits it for model names that are not
    /// printable ASCII.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// How many candidates the gateway sent the request to
    /// (`Otari-Attempt-Count`).
    pub const fn attempt_count(&self) -> Option<u32> {
        self.attempt_count
    }

    /// Whether a fallback candidate served the call (`Otari-Fallback`).
    pub const fn fallback(&self) -> Option<bool> {
        self.fallback
    }

    /// Whether the serving deployment is paid (`Otari-Deployment-Paid`).
    pub const fn deployment_paid(&self) -> Option<bool> {
        self.deployment_paid
    }

    /// Gateway time in milliseconds (`Otari-Response-Duration-Ms`). For a
    /// stream, this is the time until the stream opened.
    pub const fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    /// Whether the gateway answered with a stored response for this call's
    /// idempotency key (`Otari-Idempotent-Replayed: true`) instead of running
    /// it again. A replay calls no provider and bills nothing; its
    /// [`Self::request_id`] and body are the original call's.
    ///
    /// `false` when the header is absent or holds anything but `true` (in any
    /// case). A keyed retry that comes back `false` ran again, which happens
    /// when the gateway has idempotency turned off.
    pub const fn idempotent_replayed(&self) -> bool {
        self.idempotent_replayed
    }

    /// The cost the gateway reported inline for this call.
    pub const fn cost(&self) -> &InlineCost {
        &self.cost
    }
}

/// The cost the gateway attached to a response body or terminal stream event.
///
/// [`InlineCost::NotReported`] is a single state covering every case the SDK
/// cannot tell apart: an unpriced model, a fixed-amount estimate, missing
/// provider usage, a stream that errored or was closed early, or a gateway
/// that does not report cost inline. It does not mean the call was free or
/// unpriced; look the request up with `GET /api/v1/usage/requests/{id}` to
/// recover its settled cost.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum InlineCost {
    /// The response carried no valid inline cost.
    #[default]
    NotReported,
    /// The gateway reported the cost inline. Amounts are the gateway's
    /// six-decimal USD strings, kept verbatim; `"0.000000"` is a reported zero.
    #[non_exhaustive]
    Reported {
        /// Total cost in USD, such as `"0.012400"`.
        cost_usd: String,
        /// Where the price came from (`organization`, `deployment`,
        /// `defaults`, `reported`, or a value added later).
        pricing_source: String,
        /// Tool cost in USD, when the gateway priced the call's tools.
        tool_cost_usd: Option<String>,
    },
}

impl InlineCost {
    /// Read the inline cost from a JSON `usage` object.
    ///
    /// The cost is reported only when `cost_usd` is a six-decimal string and
    /// `pricing_source` is a string.
    fn from_usage(usage: Option<&Value>) -> Self {
        let Some(usage) = usage else {
            return Self::NotReported;
        };
        let cost_usd = usage.get("cost_usd").and_then(Value::as_str);
        let pricing_source = usage.get("pricing_source").and_then(Value::as_str);
        match (cost_usd, pricing_source) {
            (Some(cost_usd), Some(pricing_source)) if is_usd_amount(cost_usd) => Self::Reported {
                cost_usd: cost_usd.to_owned(),
                pricing_source: pricing_source.to_owned(),
                tool_cost_usd: usage
                    .get("tool_cost_usd")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            },
            _ => Self::NotReported,
        }
    }

    /// Whether the gateway reported a cost inline.
    pub const fn is_reported(&self) -> bool {
        matches!(self, Self::Reported { .. })
    }

    /// The reported total cost in USD.
    pub fn cost_usd(&self) -> Option<&str> {
        match self {
            Self::Reported { cost_usd, .. } => Some(cost_usd),
            Self::NotReported => None,
        }
    }

    /// The reported pricing source.
    pub fn pricing_source(&self) -> Option<&str> {
        match self {
            Self::Reported { pricing_source, .. } => Some(pricing_source),
            Self::NotReported => None,
        }
    }

    /// The reported tool cost in USD.
    pub fn tool_cost_usd(&self) -> Option<&str> {
        match self {
            Self::Reported { tool_cost_usd, .. } => tool_cost_usd.as_deref(),
            Self::NotReported => None,
        }
    }
}

/// Inference methods that return [`ResponseMetadata`] next to the payload.
///
/// Obtain this view with [`Otari::with_diagnostics`]. Buffered methods return
/// `(payload, metadata)`; streaming methods return a [`StreamWithMetadata`]
/// whose header fields are available as soon as the method returns and whose
/// cost is filled in when the terminal usage event is polled.
///
/// This is a separate view from [`WithResponseMetadata`] so that
/// [`OtariResponse`] keeps its existing fields and stays constructible.
pub struct WithDiagnostics<'a> {
    client: &'a Otari,
}

impl<'a> WithDiagnostics<'a> {
    pub(super) const fn new(client: &'a Otari) -> Self {
        Self { client }
    }

    /// Call [`Otari::completion`] with response metadata.
    pub async fn completion(
        &self,
        params: CompletionParams,
    ) -> Result<(ChatCompletion, ResponseMetadata)> {
        self.completion_with_options(params, RequestOptions::new())
            .await
    }

    /// Call [`Otari::completion_with_options`] with response metadata.
    ///
    /// [`ResponseMetadata::idempotent_replayed`] tells whether the gateway
    /// replayed a stored answer for the key.
    pub async fn completion_with_options(
        &self,
        params: CompletionParams,
        options: RequestOptions,
    ) -> Result<(ChatCompletion, ResponseMetadata)> {
        self.client
            .bounded(async {
                let response = self.client.post_completion(params, &options).await?;
                let (gateway, metadata) = decode_with_metadata::<GatewayResponse>(response).await?;
                Ok((gateway.into(), metadata))
            })
            .await
    }

    /// Call [`Otari::chat`] with response metadata.
    pub async fn chat(
        &self,
        body: Value,
    ) -> Result<(gen_models::ChatCompletion, ResponseMetadata)> {
        self.chat_with_options(body, RequestOptions::new()).await
    }

    /// Call [`Otari::chat_with_options`] with response metadata.
    pub async fn chat_with_options(
        &self,
        body: Value,
        options: RequestOptions,
    ) -> Result<(gen_models::ChatCompletion, ResponseMetadata)> {
        self.post_typed("/chat/completions", &body, &options).await
    }

    /// Call [`Otari::response`] with response metadata.
    pub async fn response(&self, body: Value) -> Result<(Value, ResponseMetadata)> {
        self.response_with_options(body, RequestOptions::new())
            .await
    }

    /// Call [`Otari::response_with_options`] with response metadata.
    pub async fn response_with_options(
        &self,
        body: Value,
        options: RequestOptions,
    ) -> Result<(Value, ResponseMetadata)> {
        self.post_typed("/responses", &body, &options).await
    }

    /// Call [`Otari::message`] with response metadata.
    pub async fn message(&self, body: Value) -> Result<(Value, ResponseMetadata)> {
        self.message_with_options(body, RequestOptions::new()).await
    }

    /// Call [`Otari::message_with_options`] with response metadata.
    pub async fn message_with_options(
        &self,
        body: Value,
        options: RequestOptions,
    ) -> Result<(Value, ResponseMetadata)> {
        self.post_typed("/messages", &body, &options).await
    }

    /// Call [`Otari::completion_stream`] with response metadata.
    ///
    /// The cost comes from the chunk that carries `usage`.
    pub async fn completion_stream(
        &self,
        params: CompletionParams,
    ) -> Result<StreamWithMetadata<CompletionStream>> {
        let (response, model) = self.client.open_completion_stream(params).await?;
        let idle = self.client.idle_watch();
        let (events, metadata, cost) = metered_events(response, CostEvent::ChatChunk, &idle);
        let stream = GatewayStream::new(events, model).try_into()?;
        Ok(StreamWithMetadata::new(idle.wrap(stream), metadata, cost))
    }

    /// Call [`Otari::response_stream`] with response metadata.
    ///
    /// The cost comes from `response.completed`.
    pub async fn response_stream(&self, body: Value) -> Result<StreamWithMetadata<RawValueStream>> {
        self.raw_stream("/responses", body, CostEvent::ResponseCompleted)
            .await
    }

    /// Call [`Otari::message_stream`] with response metadata.
    ///
    /// The cost comes from `message_delta`.
    pub async fn message_stream(&self, body: Value) -> Result<StreamWithMetadata<RawValueStream>> {
        self.raw_stream("/messages", body, CostEvent::MessageDelta)
            .await
    }

    async fn post_typed<R: DeserializeOwned>(
        &self,
        route: &str,
        body: &Value,
        options: &RequestOptions,
    ) -> Result<(R, ResponseMetadata)> {
        self.client
            .bounded(async {
                let response = self.client.post_json(route, body, options).await?;
                decode_with_metadata(response).await
            })
            .await
    }

    async fn raw_stream(
        &self,
        route: &str,
        body: Value,
        kind: CostEvent,
    ) -> Result<StreamWithMetadata<RawValueStream>> {
        let response = self.client.open_raw_stream(route, body).await?;
        let idle = self.client.idle_watch();
        let (events, metadata, cost) = metered_events(response, kind, &idle);
        let stream = models::stream::raw_value_stream_for(events, kind.stream_kind());
        Ok(StreamWithMetadata::new(idle.wrap(stream), metadata, cost))
    }
}

/// A stream paired with the [`ResponseMetadata`] of the response it reads.
///
/// It yields the same items as the wrapped stream. The header fields are set
/// when the stream opens. The cost is [`InlineCost::NotReported`] until the
/// terminal usage event has been polled, and is reset to it when the stream
/// yields an error (an error event, a transport failure or a truncated body).
/// A stream dropped early also stays [`InlineCost::NotReported`]. The cost
/// belongs to this stream only.
pub struct StreamWithMetadata<S> {
    stream: S,
    metadata: ResponseMetadata,
    cost: Arc<Mutex<InlineCost>>,
}

impl<S> StreamWithMetadata<S> {
    fn new(stream: S, metadata: ResponseMetadata, cost: Arc<Mutex<InlineCost>>) -> Self {
        Self {
            stream,
            metadata,
            cost,
        }
    }

    /// The response metadata, with the cost seen so far.
    pub fn metadata(&self) -> ResponseMetadata {
        ResponseMetadata {
            cost: self.cost(),
            ..self.metadata.clone()
        }
    }

    /// The cost seen so far. Read it after draining the stream.
    pub fn cost(&self) -> InlineCost {
        lock(&self.cost).clone()
    }

    /// Unwrap the inner stream, giving up the cost accessor.
    pub fn into_inner(self) -> S {
        self.stream
    }
}

impl<S: std::fmt::Debug> std::fmt::Debug for StreamWithMetadata<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamWithMetadata")
            .field("stream", &self.stream)
            .field("metadata", &self.metadata())
            .finish_non_exhaustive()
    }
}

impl<S, T> Stream for StreamWithMetadata<S>
where
    S: Stream<Item = Result<T>> + Unpin,
{
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let poll = Pin::new(&mut self.stream).poll_next(cx);
        // The event tap cannot see failures the stream itself detects, such as
        // a body that ends before the terminal event.
        if let Poll::Ready(Some(Err(_))) = &poll {
            *lock(&self.cost) = InlineCost::NotReported;
        }
        poll
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.stream.size_hint()
    }
}

/// Which stream event carries the terminal usage.
#[derive(Clone, Copy)]
enum CostEvent {
    /// A Chat chunk with `usage` and either no choices or a `finish_reason`.
    ChatChunk,
    /// A Messages `message_delta` event's `usage`.
    MessageDelta,
    /// A Responses `response.completed` event's `response.usage`.
    ResponseCompleted,
}

impl CostEvent {
    /// The terminal rules of the raw stream that carries this event.
    const fn stream_kind(self) -> RawStreamKind {
        match self {
            Self::ChatChunk => RawStreamKind::Generic,
            Self::MessageDelta => RawStreamKind::Messages,
            Self::ResponseCompleted => RawStreamKind::Responses,
        }
    }

    /// The cost an event sets, or `None` when the event leaves it unchanged.
    fn observe(self, event: &Value) -> Option<InlineCost> {
        if event.get("error").is_some_and(|e| !e.is_null())
            || event.get("type").and_then(Value::as_str) == Some("error")
        {
            return Some(InlineCost::NotReported);
        }
        let usage = match self {
            Self::ChatChunk => {
                let choices = event.get("choices").and_then(Value::as_array);
                let terminal = choices.is_none_or(|choices| {
                    choices.is_empty()
                        || choices
                            .iter()
                            .any(|c| c.get("finish_reason").is_some_and(|r| !r.is_null()))
                });
                if !terminal {
                    return None;
                }
                event.get("usage")
            }
            Self::MessageDelta => {
                if event.get("type").and_then(Value::as_str) != Some("message_delta") {
                    return None;
                }
                event.get("usage")
            }
            Self::ResponseCompleted => {
                if event.get("type").and_then(Value::as_str) != Some("response.completed") {
                    return None;
                }
                event.get("response").and_then(|r| r.get("usage"))
            }
        };
        usage.map(|usage| InlineCost::from_usage(Some(usage)))
    }
}

/// Read the response headers and tap its event stream for the terminal cost.
fn metered_events(
    response: reqwest::Response,
    kind: CostEvent,
    idle: &IdleWatch,
) -> (EventStream, ResponseMetadata, Arc<Mutex<InlineCost>>) {
    let metadata = ResponseMetadata::from_headers(response.headers());
    let cost = Arc::new(Mutex::new(InlineCost::NotReported));
    let sink = Arc::clone(&cost);
    let events = decode_events(response, idle).inspect(move |event| {
        let Ok(event) = event else {
            *lock(&sink) = InlineCost::NotReported;
            return;
        };
        let data = event.data.trim();
        if data == "[DONE]" {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            return;
        };
        if let Some(observed) = kind.observe(&value) {
            *lock(&sink) = observed;
        }
    });
    (Box::pin(events), metadata, cost)
}

/// Read a buffered body once: the inline cost from its raw JSON `usage`, then
/// the typed payload from the same bytes.
async fn decode_with_metadata<R: DeserializeOwned>(
    response: reqwest::Response,
) -> Result<(R, ResponseMetadata)> {
    let mut metadata = ResponseMetadata::from_headers(response.headers());
    let bytes = response.bytes().await?;
    if let Ok(raw) = serde_json::from_slice::<Value>(&bytes) {
        metadata.cost = InlineCost::from_usage(raw.get("usage"));
    }
    let data = serde_json::from_slice(&bytes).map_err(OtariError::from)?;
    Ok((data, metadata))
}

fn lock(cost: &Mutex<InlineCost>) -> MutexGuard<'_, InlineCost> {
    cost.lock().unwrap_or_else(PoisonError::into_inner)
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(String::from)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Whether `value` matches `^\d+\.\d{6}$`.
fn is_usd_amount(value: &str) -> bool {
    value.split_once('.').is_some_and(|(whole, fraction)| {
        !whole.is_empty()
            && whole.bytes().all(|b| b.is_ascii_digit())
            && fraction.len() == 6
            && fraction.bytes().all(|b| b.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replay_header_parsing() {
        let replayed = |value: Option<&str>| {
            let mut headers = HeaderMap::new();
            if let Some(value) = value {
                headers.insert(IDEMPOTENT_REPLAYED_HEADER, value.parse().unwrap());
            }
            ResponseMetadata::from_headers(&headers).idempotent_replayed()
        };
        assert!(replayed(Some("true")));
        assert!(replayed(Some("True")));
        assert!(replayed(Some("TRUE")));
        assert!(!replayed(None));
        assert!(!replayed(Some("false")));
        assert!(!replayed(Some("1")));
        assert!(!replayed(Some("yes")));
        assert!(!replayed(Some("")));
    }

    #[test]
    fn usd_amount_shape() {
        for ok in ["0.000000", "12.012400", "1000000.000001"] {
            assert!(is_usd_amount(ok), "{ok}");
        }
        for bad in [
            "",
            "0",
            "0.00",
            ".000000",
            "1.0000000",
            "-1.000000",
            "1.00000a",
            "1e3.000000",
        ] {
            assert!(!is_usd_amount(bad), "{bad}");
        }
    }

    #[test]
    fn cost_requires_both_strings() {
        let reported = InlineCost::from_usage(Some(
            &json!({"cost_usd": "0.000000", "pricing_source": "defaults"}),
        ));
        assert_eq!(reported.cost_usd(), Some("0.000000"));
        assert_eq!(reported.tool_cost_usd(), None);
        for usage in [
            json!({"cost_usd": "0.010000"}),
            json!({"pricing_source": "defaults"}),
            json!({"cost_usd": 0.01, "pricing_source": "defaults"}),
            json!({"cost_usd": "0.01", "pricing_source": "defaults"}),
            json!({"cost_usd": "0.010000", "pricing_source": null}),
        ] {
            assert_eq!(
                InlineCost::from_usage(Some(&usage)),
                InlineCost::NotReported
            );
        }
        assert_eq!(InlineCost::from_usage(None), InlineCost::NotReported);
    }

    #[test]
    fn chat_cost_waits_for_terminal_chunk() {
        let usage = json!({"cost_usd": "0.000100", "pricing_source": "defaults"});
        let mid = json!({"choices": [{"delta": {}, "finish_reason": null}], "usage": usage});
        assert_eq!(CostEvent::ChatChunk.observe(&mid), None);
        let last = json!({"choices": [], "usage": usage});
        assert!(CostEvent::ChatChunk.observe(&last).unwrap().is_reported());
        let error = json!({"error": {"message": "boom"}});
        assert_eq!(
            CostEvent::ChatChunk.observe(&error),
            Some(InlineCost::NotReported)
        );
    }
}
