//! A base URL may carry userinfo (`https://user:pass@proxy.example`). The
//! password must never appear in `Debug` output or in error messages.

use otari::{CompletionOptions, Config, Otari, RerankOptions};

const SECRET: &str = "dummy-userinfo-marker-5e1b";

fn base() -> String {
    format!("http://proxy-user:{SECRET}@127.0.0.1:9")
}

fn assert_hidden(rendered: &str, what: &str) {
    assert!(
        !rendered.contains(SECRET),
        "{what} contains the base URL's userinfo ({} bytes of output)",
        rendered.len()
    );
}

#[test]
fn config_debug_redacts_base_url_userinfo() {
    let rendered = format!("{:?}", Config::new("k").with_api_base(base()));
    assert_hidden(&rendered, "Config Debug");
    assert!(
        rendered.contains("127.0.0.1:9"),
        "Config Debug lost the host"
    );

    let rendered = format!("{:?}", CompletionOptions::default().api_base(base()));
    assert_hidden(&rendered, "CompletionOptions Debug");
    assert!(
        rendered.contains("127.0.0.1:9"),
        "CompletionOptions Debug lost the host"
    );

    let options = RerankOptions {
        api_base: Some(base()),
        ..Default::default()
    };
    let rendered = format!("{options:?}");
    assert_hidden(&rendered, "RerankOptions Debug");
    assert!(
        rendered.contains("127.0.0.1:9"),
        "RerankOptions Debug lost the host"
    );
}

#[test]
fn plain_base_url_stays_visible() {
    let rendered = format!(
        "{:?}",
        Config::new("k").with_api_base("https://api.otari.ai")
    );
    assert!(rendered.contains("Some(\"https://api.otari.ai\")"));
}

#[test]
fn unparsable_base_url_with_at_sign_is_redacted() {
    let rendered = format!(
        "{:?}",
        Config::new("k").with_api_base(format!("not a url {SECRET}@x"))
    );
    assert_hidden(&rendered, "Config Debug");
}

#[tokio::test]
async fn transport_errors_redact_base_url_userinfo() {
    // Port 9 (discard) on loopback refuses the connection.
    let client = Otari::from_config(Config::new("k").with_api_base(base())).expect("client");
    let error = client
        .list_models(None)
        .await
        .expect_err("connection refused");
    assert_hidden(&error.to_string(), "list_models error Display");
    assert_hidden(&format!("{error:?}"), "list_models error Debug");

    let error = client
        .response(serde_json::json!({"model": "m", "input": "hi"}))
        .await
        .expect_err("connection refused");
    assert_hidden(&error.to_string(), "response error Display");
    assert_hidden(&format!("{error:?}"), "response error Debug");

    let params = otari::CompletionParams::new("m", vec![otari::Message::user("hi")]);
    let error = client
        .completion(params)
        .await
        .expect_err("connection refused");
    assert_hidden(&error.to_string(), "completion error Display");
    assert_hidden(&format!("{error:?}"), "completion error Debug");
}
