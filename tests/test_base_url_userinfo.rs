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

#[test]
fn extra_slash_after_scheme_is_redacted() {
    // reqwest parses `http:///user:pass@host` as user `user` on host `host`.
    let base = format!("http:///proxy-user:{SECRET}@127.0.0.1:9");
    let rendered = format!("{:?}", Config::new("k").with_api_base(base));
    assert_hidden(&rendered, "Config Debug");
}

#[test]
fn userinfo_redaction_keeps_the_host() {
    let rendered = format!("{:?}", Config::new("k").with_api_base(base()));
    assert!(
        rendered.contains("[REDACTED]@127.0.0.1:9"),
        "the host was lost"
    );
}

/// A username that is not valid UTF-8 once percent-decoded, which reqwest
/// cannot move into a Basic auth header, so it may keep it in the URL.
fn undecodable_base() -> String {
    format!("http://u%ff:{SECRET}@127.0.0.1:9")
}

#[tokio::test]
async fn transport_errors_redact_undecodable_userinfo() {
    let client =
        Otari::from_config(Config::new("k").with_api_base(undecodable_base())).expect("client");

    // Generated-core path.
    let error = client
        .list_models(None)
        .await
        .expect_err("connection refused");
    assert_hidden(&error.to_string(), "list_models error Display");
    assert_hidden(&format!("{error:?}"), "list_models error Debug");

    // Hand-written path.
    let params = otari::CompletionParams::new("m", vec![otari::Message::user("hi")]);
    let error = client
        .completion(params)
        .await
        .expect_err("connection refused");
    assert_hidden(&error.to_string(), "completion error Display");
    assert_hidden(&format!("{error:?}"), "completion error Debug");

    // Streaming path.
    let params = otari::CompletionParams::new("m", vec![otari::Message::user("hi")]);
    let error = client
        .completion_stream(params)
        .await
        .err()
        .expect("connection refused");
    assert_hidden(&error.to_string(), "completion_stream error Display");
    assert_hidden(&format!("{error:?}"), "completion_stream error Debug");
}

#[test]
fn undecodable_userinfo_is_redacted_in_debug() {
    let rendered = format!("{:?}", Config::new("k").with_api_base(undecodable_base()));
    assert_hidden(&rendered, "Config Debug");
}

/// A base URL with userinfo but no scheme. reqwest parses it as an opaque URL
/// with no host and empty username/password fields, so the credential stays in
/// the URL string and the request fails before any connection is made.
fn schemeless_base() -> String {
    format!("dummyuser:{SECRET}@127.0.0.1:9")
}

#[test]
fn schemeless_base_with_userinfo_is_rejected() {
    let error = Otari::from_config(Config::new("k").with_api_base(schemeless_base()))
        .err()
        .expect("rejected base URL");
    assert_hidden(&error.to_string(), "construction error Display");
    assert_hidden(&format!("{error:?}"), "construction error Debug");
}

#[test]
fn schemeless_userinfo_is_redacted_in_debug() {
    let rendered = format!("{:?}", Config::new("k").with_api_base(schemeless_base()));
    assert_hidden(&rendered, "Config Debug");
}

/// Schemeless bases whose password holds a literal `?` or `#`, so the parser
/// puts the `@` in the query or fragment of an opaque URL.
fn schemeless_bases_with_delimiters() -> [String; 2] {
    [
        format!("dummyuser:a?{SECRET}@127.0.0.1:9"),
        format!("dummyuser:a#{SECRET}@127.0.0.1:9"),
    ]
}

/// Bases whose query or fragment holds a credential-like value. reqwest can
/// rebuild such a URL without the fragment and keep the query in an error, so
/// the SDK rejects them before any request is made.
fn bases_with_query_or_fragment() -> [String; 3] {
    [
        format!("http://127.0.0.1:9?{SECRET}#@127.0.0.1:9"),
        format!("http://127.0.0.1:9/?token={SECRET}"),
        format!("http://127.0.0.1:9/#{SECRET}"),
    ]
}

#[test]
fn schemeless_bases_with_delimiters_are_rejected() {
    for base in schemeless_bases_with_delimiters()
        .into_iter()
        .chain(bases_with_query_or_fragment())
    {
        let error = Otari::from_config(Config::new("k").with_api_base(base))
            .err()
            .expect("rejected base URL");
        assert_hidden(&error.to_string(), "construction error Display");
        assert_hidden(&format!("{error:?}"), "construction error Debug");
    }
}

#[test]
fn base_url_with_userinfo_and_host_is_accepted() {
    assert!(Otari::from_config(Config::new("k").with_api_base(base())).is_ok());
    for ok in [
        "http://127.0.0.1:9/gateway",
        "https://proxy.example/otari/",
        "http://127.0.0.1:9/__case/chat.ok@run-1",
    ] {
        assert!(
            Otari::from_config(Config::new("k").with_api_base(ok)).is_ok(),
            "{ok} should be accepted"
        );
    }
}

#[test]
fn rejected_base_urls_get_a_fixed_message() {
    let schemeless = Otari::from_config(Config::new("k").with_api_base(schemeless_base()))
        .err()
        .expect("rejected base URL");
    assert_eq!(
        schemeless.to_string(),
        "Invalid request for otari: api_base contains an '@' but is not an absolute URL with a host"
    );
    for base in bases_with_query_or_fragment() {
        let error = Otari::from_config(Config::new("k").with_api_base(base))
            .err()
            .expect("rejected base URL");
        assert_eq!(
            error.to_string(),
            "Invalid request for otari: api_base must not contain a query string or fragment"
        );
    }
}

#[test]
fn schemeless_userinfo_with_delimiters_is_redacted_in_debug() {
    for base in schemeless_bases_with_delimiters() {
        let rendered = format!("{:?}", Config::new("k").with_api_base(base));
        assert_hidden(&rendered, "Config Debug");
    }
}

#[test]
fn query_or_fragment_bases_are_redacted_in_every_debug_wrapper() {
    let mut bases = bases_with_query_or_fragment().to_vec();
    bases.push(format!("http://proxy-user:pw@127.0.0.1:9/?token={SECRET}"));
    bases.push(format!("dummyuser:{SECRET}"));
    for base in bases {
        let rendered = format!("{:?}", Config::new("k").with_api_base(base.clone()));
        assert_hidden(&rendered, "Config Debug");

        let rendered = format!("{:?}", CompletionOptions::default().api_base(base.clone()));
        assert_hidden(&rendered, "CompletionOptions Debug");

        let options = RerankOptions {
            api_base: Some(base),
            ..Default::default()
        };
        assert_hidden(&format!("{options:?}"), "RerankOptions Debug");
    }
}
