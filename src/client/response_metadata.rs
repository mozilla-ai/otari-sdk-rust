use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{
    decode_completion, decode_events, decode_typed, gen_models, models, GatewayStream, Otari,
    RawStreamKind,
};
use crate::error::Result;
use crate::types::{ChatCompletion, CompletionParams, CompletionStream, RawValueStream};

const REQUEST_ID_HEADER: &str = "Otari-Request-ID";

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
        let response = self.client.post_completion(params).await?;
        let request_id = request_id(&response);
        let data = decode_completion(response).await?;
        Ok(OtariResponse { data, request_id })
    }

    /// Call [`Otari::completion_stream`] with response metadata.
    pub async fn completion_stream(
        &self,
        params: CompletionParams,
    ) -> Result<OtariResponse<CompletionStream>> {
        let (response, model) = self.client.open_completion_stream(params).await?;
        let request_id = request_id(&response);
        let data = GatewayStream::new(decode_events(response), model).try_into()?;
        Ok(OtariResponse { data, request_id })
    }

    /// Call [`Otari::chat`] with response metadata.
    pub async fn chat(&self, body: Value) -> Result<OtariResponse<gen_models::ChatCompletion>> {
        self.post_typed("/chat/completions", &body).await
    }

    /// Call [`Otari::response`] with response metadata.
    pub async fn response(&self, body: Value) -> Result<OtariResponse<Value>> {
        self.post_typed("/responses", &body).await
    }

    /// Call [`Otari::message`] with response metadata.
    pub async fn message(&self, body: Value) -> Result<OtariResponse<Value>> {
        self.post_typed("/messages", &body).await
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
    ) -> Result<OtariResponse<R>> {
        let response = self.client.post_json(route, body).await?;
        let request_id = request_id(&response);
        let data = decode_typed(response).await?;
        Ok(OtariResponse { data, request_id })
    }

    async fn raw_stream(
        &self,
        route: &str,
        body: Value,
        kind: RawStreamKind,
    ) -> Result<OtariResponse<RawValueStream>> {
        let response = self.client.open_raw_stream(route, body).await?;
        let request_id = request_id(&response);
        let data = models::stream::raw_value_stream_for(decode_events(response), kind);
        Ok(OtariResponse { data, request_id })
    }
}

fn request_id(response: &reqwest::Response) -> Option<String> {
    response
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(String::from)
}
