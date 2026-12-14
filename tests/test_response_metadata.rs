//! Per-call diagnostics from `Otari::with_diagnostics`: served-by headers and
//! inline cost, against a mocked gateway (`wiremock`).

use futures::StreamExt;
use otari::{CompletionParams, Config, InlineCost, Message, Otari, ResponseMetadata};
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CHAT: &str = "/api/v1/chat/completions";
const RESPONSES: &str = "/api/v1/responses";
const MESSAGES: &str = "/api/v1/messages";

fn client(base: &str) -> Otari {
    Otari::from_config(Config {
        api_key: Some("vk".to_string()),
        api_base: Some(base.to_string()),
        extra: Default::default(),
    })
    .unwrap()
}

fn served_by_headers(response: ResponseTemplate) -> ResponseTemplate {
    response
        .insert_header("Otari-Request-ID", "req-1")
        .insert_header("Otari-Provider", "azure-eu")
        .insert_header("Otari-Model", "gpt-4o-mini")
        .insert_header("Otari-Attempt-Count", "2")
        .insert_header("Otari-Fallback", "true")
        .insert_header("Otari-Deployment-Paid", "false")
        .insert_header("Otari-Response-Duration-Ms", "153")
}

fn chat_body(usage: Option<Value>) -> Value {
    let mut body = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "openai:gpt-4o-mini",
        "choices": [
            {"index": 0, "finish_reason": "stop",
             "message": {"role": "assistant", "content": "Hi"}}
        ]
    });
    if let Some(usage) = usage {
        body["usage"] = usage;
    }
    body
}

fn tokens(cost: Value) -> Value {
    let mut usage = json!({"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5});
    usage
        .as_object_mut()
        .unwrap()
        .extend(cost.as_object().unwrap().clone());
    usage
}

fn sse_body(events: &[Value]) -> String {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    body
}

async fn mount(server: &MockServer, route: &str, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path(route))
        .respond_with(response)
        .mount(server)
        .await;
}

fn assert_all_headers(metadata: &ResponseMetadata) {
    assert_eq!(metadata.request_id(), Some("req-1"));
    assert_eq!(metadata.provider(), Some("azure-eu"));
    assert_eq!(metadata.model(), Some("gpt-4o-mini"));
    assert_eq!(metadata.attempt_count(), Some(2));
    assert_eq!(metadata.fallback(), Some(true));
    assert_eq!(metadata.deployment_paid(), Some(false));
    assert_eq!(metadata.duration_ms(), Some(153));
}

fn assert_cost(cost: &InlineCost, cost_usd: &str, source: &str, tool: Option<&str>) {
    assert!(cost.is_reported(), "{cost:?}");
    assert_eq!(cost.cost_usd(), Some(cost_usd));
    assert_eq!(cost.pricing_source(), Some(source));
    assert_eq!(cost.tool_cost_usd(), tool);
}

fn full_cost() -> Value {
    json!({"cost_usd": "0.012400", "pricing_source": "deployment", "tool_cost_usd": "0.000000"})
}

#[tokio::test]
async fn buffered_calls_parse_every_header_and_the_body_cost() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        served_by_headers(
            ResponseTemplate::new(200).set_body_json(chat_body(Some(tokens(full_cost())))),
        ),
    )
    .await;
    mount(
        &server,
        RESPONSES,
        served_by_headers(ResponseTemplate::new(200).set_body_json(
            json!({"id": "resp-1", "usage": {"cost_usd": "0.000000", "pricing_source": "defaults"}}),
        )),
    )
    .await;
    mount(
        &server,
        MESSAGES,
        served_by_headers(ResponseTemplate::new(200).set_body_json(
            json!({"id": "msg-1", "usage": {"cost_usd": "1.500000", "pricing_source": "organization"}}),
        )),
    )
    .await;

    let client = client(&server.uri());
    let diagnostics = client.with_diagnostics();

    let (completion, metadata) = diagnostics
        .completion(CompletionParams::new("m", vec![Message::user("Hi")]))
        .await
        .unwrap();
    assert_eq!(completion.content(), Some("Hi"));
    assert_eq!(completion.usage.unwrap().total_tokens, 5);
    assert_all_headers(&metadata);
    assert_cost(metadata.cost(), "0.012400", "deployment", Some("0.000000"));

    let (chat, metadata) = diagnostics
        .chat(json!({"model": "m", "messages": []}))
        .await
        .unwrap();
    assert_eq!(chat.id, "chatcmpl-1");
    assert_all_headers(&metadata);
    assert_cost(metadata.cost(), "0.012400", "deployment", Some("0.000000"));

    let (response, metadata) = diagnostics
        .response(json!({"model": "m", "input": "Hi"}))
        .await
        .unwrap();
    assert_eq!(response["id"], "resp-1");
    assert_all_headers(&metadata);
    // A reported zero is a known value, not an absent one.
    assert_cost(metadata.cost(), "0.000000", "defaults", None);

    let (message, metadata) = diagnostics
        .message(json!({"model": "m", "messages": [], "max_tokens": 8}))
        .await
        .unwrap();
    assert_eq!(message["id"], "msg-1");
    assert_all_headers(&metadata);
    assert_cost(metadata.cost(), "1.500000", "organization", None);
}

#[tokio::test]
async fn missing_headers_and_usage_leave_every_field_absent() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        ResponseTemplate::new(200).set_body_json(chat_body(None)),
    )
    .await;
    mount(
        &server,
        RESPONSES,
        ResponseTemplate::new(200).set_body_json(json!({"id": "resp-1"})),
    )
    .await;
    mount(
        &server,
        MESSAGES,
        ResponseTemplate::new(200)
            .set_body_json(json!({"id": "msg-1", "usage": {"input_tokens": 1}})),
    )
    .await;

    let client = client(&server.uri());
    let diagnostics = client.with_diagnostics();
    let (chat, chat_meta) = diagnostics
        .chat(json!({"model": "m", "messages": []}))
        .await
        .unwrap();
    assert_eq!(
        chat,
        client
            .chat(json!({"model": "m", "messages": []}))
            .await
            .unwrap()
    );
    let (response, response_meta) = diagnostics
        .response(json!({"model": "m", "input": "Hi"}))
        .await
        .unwrap();
    assert_eq!(response, json!({"id": "resp-1"}));
    let (_, message_meta) = diagnostics
        .message(json!({"model": "m", "messages": [], "max_tokens": 8}))
        .await
        .unwrap();

    for metadata in [chat_meta, response_meta, message_meta] {
        assert_eq!(metadata, ResponseMetadata::default());
        assert_eq!(metadata.cost(), &InlineCost::NotReported);
    }
}

#[tokio::test]
async fn malformed_headers_only_drop_their_own_field() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        served_by_headers(ResponseTemplate::new(200).set_body_json(chat_body(None)))
            .insert_header("Otari-Attempt-Count", "x")
            .insert_header("Otari-Fallback", "yes")
            .insert_header("Otari-Deployment-Paid", "TRUE")
            .insert_header("Otari-Response-Duration-Ms", "-5"),
    )
    .await;

    let client = client(&server.uri());
    let (_, metadata) = client
        .with_diagnostics()
        .chat(json!({"model": "m", "messages": []}))
        .await
        .unwrap();
    assert_eq!(metadata.request_id(), Some("req-1"));
    assert_eq!(metadata.provider(), Some("azure-eu"));
    assert_eq!(metadata.model(), Some("gpt-4o-mini"));
    assert_eq!(metadata.attempt_count(), None);
    assert_eq!(metadata.fallback(), None);
    assert_eq!(metadata.deployment_paid(), None);
    assert_eq!(metadata.duration_ms(), None);
}

#[tokio::test]
async fn model_is_never_inferred_from_the_body() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        ResponseTemplate::new(200)
            .set_body_json(chat_body(None))
            .insert_header("Otari-Provider", "openai"),
    )
    .await;

    let client = client(&server.uri());
    let (chat, metadata) = client
        .with_diagnostics()
        .chat(json!({"model": "m", "messages": []}))
        .await
        .unwrap();
    assert_eq!(chat.model, "openai:gpt-4o-mini");
    assert_eq!(metadata.provider(), Some("openai"));
    assert_eq!(metadata.model(), None);
}

#[tokio::test]
async fn partial_or_invalid_cost_is_not_reported() {
    for usage in [
        json!({"cost_usd": "0.010000"}),
        json!({"pricing_source": "deployment"}),
        json!({"cost_usd": "0.01", "pricing_source": "deployment"}),
        json!({"cost_usd": 0.01, "pricing_source": "deployment"}),
    ] {
        let server = MockServer::start().await;
        mount(
            &server,
            RESPONSES,
            ResponseTemplate::new(200).set_body_json(json!({"id": "resp-1", "usage": usage})),
        )
        .await;
        let client = client(&server.uri());
        let (response, metadata) = client
            .with_diagnostics()
            .response(json!({"model": "m", "input": "Hi"}))
            .await
            .unwrap();
        assert_eq!(response["id"], "resp-1");
        assert_eq!(metadata.cost(), &InlineCost::NotReported, "{usage}");
    }
}

#[tokio::test]
async fn parallel_calls_keep_their_own_metadata() {
    let server = MockServer::start().await;
    for (model, provider, cost) in [("a", "openai", "0.000001"), ("b", "azure-eu", "0.000002")] {
        Mock::given(method("POST"))
            .and(path(RESPONSES))
            .and(body_partial_json(json!({"model": model})))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({
                        "id": model,
                        "usage": {"cost_usd": cost, "pricing_source": "defaults"}
                    }))
                    .insert_header("Otari-Provider", provider)
                    .insert_header("Otari-Request-ID", model)
                    .set_delay(std::time::Duration::from_millis(if model == "a" {
                        50
                    } else {
                        0
                    })),
            )
            .mount(&server)
            .await;
    }

    let client = client(&server.uri());
    let diagnostics = client.with_diagnostics();
    let (a, b) = tokio::join!(
        diagnostics.response(json!({"model": "a", "input": "Hi"})),
        diagnostics.response(json!({"model": "b", "input": "Hi"})),
    );
    let ((a_body, a_meta), (b_body, b_meta)) = (a.unwrap(), b.unwrap());
    assert_eq!(a_body["id"], "a");
    assert_eq!(a_meta.request_id(), Some("a"));
    assert_eq!(a_meta.provider(), Some("openai"));
    assert_eq!(a_meta.cost().cost_usd(), Some("0.000001"));
    assert_eq!(b_body["id"], "b");
    assert_eq!(b_meta.request_id(), Some("b"));
    assert_eq!(b_meta.provider(), Some("azure-eu"));
    assert_eq!(b_meta.cost().cost_usd(), Some("0.000002"));
}

fn sse(events: &[Value]) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(sse_body(events), "text/event-stream")
}

#[tokio::test]
async fn chat_stream_reports_cost_from_the_usage_chunk() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        served_by_headers(sse(&[
            json!({"id": "c1", "choices": [{"index": 0, "delta": {"content": "Hi"}, "finish_reason": null}]}),
            json!({"id": "c1", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
            json!({"id": "c1", "choices": [], "usage": tokens(full_cost())}),
        ])),
    )
    .await;

    let client = client(&server.uri());
    let mut stream = client
        .with_diagnostics()
        .completion_stream(CompletionParams::new("m", vec![Message::user("Hi")]))
        .await
        .unwrap();
    // Header fields are readable before the first item.
    assert_all_headers(&stream.metadata());
    assert_eq!(stream.cost(), InlineCost::NotReported);

    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.content(), Some("Hi"));
    assert_eq!(stream.cost(), InlineCost::NotReported);

    while let Some(item) = stream.next().await {
        item.unwrap();
    }
    assert_cost(&stream.cost(), "0.012400", "deployment", Some("0.000000"));
    let metadata = stream.metadata();
    assert_all_headers(&metadata);
    assert_cost(metadata.cost(), "0.012400", "deployment", Some("0.000000"));
}

#[tokio::test]
async fn message_stream_reports_cost_from_message_delta() {
    let server = MockServer::start().await;
    mount(
        &server,
        MESSAGES,
        served_by_headers(sse(&[
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 3}}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"},
                   "usage": {"output_tokens": 2, "cost_usd": "0.000300", "pricing_source": "reported"}}),
            json!({"type": "message_stop"}),
        ])),
    )
    .await;

    let client = client(&server.uri());
    let mut stream = client
        .with_diagnostics()
        .message_stream(json!({"model": "m", "messages": [], "max_tokens": 8}))
        .await
        .unwrap();
    assert_all_headers(&stream.metadata());
    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first["type"], "message_start");
    assert_eq!(stream.cost(), InlineCost::NotReported);
    let events: Vec<_> = stream.by_ref().collect().await;
    assert_eq!(events.len(), 2);
    assert_cost(&stream.cost(), "0.000300", "reported", None);
}

#[tokio::test]
async fn response_stream_reports_cost_from_response_completed() {
    let server = MockServer::start().await;
    mount(
        &server,
        RESPONSES,
        sse(&[
            // Usage on a non-terminal event is ignored.
            json!({"type": "response.created", "response": {"usage": full_cost()}}),
            json!({"type": "response.completed",
                   "response": {"id": "resp-1", "usage": {"cost_usd": "0.000000", "pricing_source": "defaults"}}}),
        ]),
    )
    .await;

    let client = client(&server.uri());
    let mut stream = client
        .with_diagnostics()
        .response_stream(json!({"model": "m", "input": "Hi"}))
        .await
        .unwrap();
    assert_eq!(stream.metadata().request_id(), None);
    stream.next().await.unwrap().unwrap();
    assert_eq!(stream.cost(), InlineCost::NotReported);
    stream.next().await.unwrap().unwrap();
    assert!(stream.next().await.is_none());
    assert_cost(&stream.cost(), "0.000000", "defaults", None);
}

#[tokio::test]
async fn chat_stream_yields_the_usage_only_chunk_and_reports_its_cost() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        sse(&[
            json!({"id": "c1", "choices": [{"index": 0, "delta": {"content": "Hi"}, "finish_reason": "stop"}]}),
            json!({"id": "c1", "choices": [], "usage": tokens(full_cost())}),
        ]),
    )
    .await;

    let client = client(&server.uri());
    let mut stream = client
        .with_diagnostics()
        .completion_stream(CompletionParams::new("m", vec![Message::user("Hi")]))
        .await
        .unwrap();
    stream.next().await.unwrap().unwrap();
    assert_eq!(stream.cost(), InlineCost::NotReported);

    let usage_chunk = stream.next().await.unwrap().unwrap();
    assert_eq!(usage_chunk.choices.len(), 0);
    assert_eq!(usage_chunk.usage.as_ref().unwrap().total_tokens, 5);
    assert_cost(&stream.cost(), "0.012400", "deployment", Some("0.000000"));

    assert!(stream.next().await.is_none());
    assert_cost(&stream.cost(), "0.012400", "deployment", Some("0.000000"));
}

#[tokio::test]
async fn chat_stream_ending_in_an_error_frame_yields_one_error_and_no_cost() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        sse(&[
            json!({"id": "c1", "choices": [{"index": 0, "delta": {"content": "Hi"}, "finish_reason": null}]}),
            // A cost-bearing usage chunk before the error does not survive it.
            json!({"id": "c1", "choices": [], "usage": tokens(full_cost())}),
            json!({"error": {"message": "upstream failed"}}),
        ]),
    )
    .await;

    let client = client(&server.uri());
    let mut stream = client
        .with_diagnostics()
        .completion_stream(CompletionParams::new("m", vec![Message::user("Hi")]))
        .await
        .unwrap();
    let items: Vec<_> = stream.by_ref().collect().await;
    assert_eq!(items.len(), 3);
    assert_eq!(items.iter().filter(|item| item.is_err()).count(), 1);
    assert!(items.last().unwrap().is_err());
    assert_eq!(stream.cost(), InlineCost::NotReported);
    assert_eq!(stream.metadata().cost(), &InlineCost::NotReported);
}

#[tokio::test]
async fn response_stream_ending_in_an_error_frame_yields_one_error_and_no_cost() {
    let server = MockServer::start().await;
    mount(
        &server,
        RESPONSES,
        sse(&[
            json!({"type": "response.created", "response": {"id": "resp-1"}}),
            json!({"type": "error", "message": "upstream failed"}),
        ]),
    )
    .await;

    let client = client(&server.uri());
    let mut stream = client
        .with_diagnostics()
        .response_stream(json!({"model": "m", "input": "Hi"}))
        .await
        .unwrap();
    let items: Vec<_> = stream.by_ref().collect().await;
    assert_eq!(items.len(), 2);
    assert!(items[0].is_ok());
    assert!(items[1].is_err());
    assert_eq!(stream.cost(), InlineCost::NotReported);
}

#[tokio::test]
async fn truncated_message_stream_resets_the_cost() {
    let server = MockServer::start().await;
    // message_delta carries the cost, but the body ends before message_stop
    // and without [DONE], so the stream fails as truncated.
    let body = format!(
        "data: {}\n\n",
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"},
               "usage": {"output_tokens": 2, "cost_usd": "0.000300", "pricing_source": "reported"}})
    );
    mount(
        &server,
        MESSAGES,
        ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"),
    )
    .await;

    let client = client(&server.uri());
    let mut stream = client
        .with_diagnostics()
        .message_stream(json!({"model": "m", "messages": [], "max_tokens": 8}))
        .await
        .unwrap();
    stream.next().await.unwrap().unwrap();
    assert_cost(&stream.cost(), "0.000300", "reported", None);
    assert!(stream.next().await.unwrap().is_err());
    assert!(stream.next().await.is_none());
    assert_eq!(stream.cost(), InlineCost::NotReported);
}

#[tokio::test]
async fn chat_stream_closed_early_stays_not_reported() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        sse(&[
            json!({"id": "c1", "choices": [{"index": 0, "delta": {"content": "Hi"}, "finish_reason": null}]}),
            json!({"id": "c1", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                   "usage": tokens(full_cost())}),
        ]),
    )
    .await;

    let client = client(&server.uri());
    let mut stream = client
        .with_diagnostics()
        .completion_stream(CompletionParams::new("m", vec![Message::user("Hi")]))
        .await
        .unwrap();
    stream.next().await.unwrap().unwrap();
    let metadata = stream.metadata();
    drop(stream);
    assert_eq!(metadata.cost(), &InlineCost::NotReported);
}

#[tokio::test]
async fn existing_metadata_view_is_unchanged() {
    let server = MockServer::start().await;
    mount(
        &server,
        CHAT,
        served_by_headers(
            ResponseTemplate::new(200).set_body_json(chat_body(Some(tokens(full_cost())))),
        ),
    )
    .await;

    let client = client(&server.uri());
    let response = client
        .with_response_metadata()
        .chat(json!({"model": "m", "messages": []}))
        .await
        .unwrap();
    // `OtariResponse` keeps its public fields and struct-literal construction.
    let otari::OtariResponse { data, request_id } = response;
    assert_eq!(request_id.as_deref(), Some("req-1"));
    let rebuilt = otari::OtariResponse { data, request_id };
    assert_eq!(rebuilt.data.id, "chatcmpl-1");
}
