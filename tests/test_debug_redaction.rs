//! Credentials must never appear in `Debug` or `Display` output.
//!
//! Every assertion checks for a dummy marker without printing the formatted
//! text, so a failure never echoes the value it found.

use otari::{CompletionOptions, Config, Otari, RerankOptions};

const KEY: &str = "dummy-api-key-marker-7f3a";
const TOKEN: &str = "dummy-platform-token-marker-91c2";

fn assert_hidden(rendered: &str, secret: &str, what: &str) {
    assert!(
        !rendered.contains(secret),
        "{what} contains a credential ({} bytes of output)",
        rendered.len()
    );
}

#[test]
fn config_debug_hides_api_key_and_extra_values() {
    let config = Config::new(KEY)
        .with_api_base("http://localhost:8000")
        .with_extra("platform_token", TOKEN);
    let rendered = format!("{config:?}");
    assert_hidden(&rendered, KEY, "Config Debug");
    assert_hidden(&rendered, TOKEN, "Config Debug");
    let pretty = format!("{config:#?}");
    assert_hidden(&pretty, KEY, "Config pretty Debug");
    assert_hidden(&pretty, TOKEN, "Config pretty Debug");

    for kept in [
        "Config",
        "api_key",
        "[REDACTED]",
        "http://localhost:8000",
        "platform_token",
    ] {
        assert!(rendered.contains(kept), "Config Debug lost {kept}");
    }
}

#[test]
fn config_debug_shows_absent_api_key_as_none() {
    let rendered = format!("{:?}", Config::default());
    assert!(rendered.contains("api_key: None"));
}

#[test]
fn completion_options_debug_hides_api_key() {
    let options = CompletionOptions::with_api_key(KEY)
        .api_base("http://localhost:8000")
        .max_tokens(12);
    let rendered = format!("{options:?}");
    assert_hidden(&rendered, KEY, "CompletionOptions Debug");
    for kept in [
        "CompletionOptions",
        "api_key: Some(\"[REDACTED]\")",
        "http://localhost:8000",
        "max_tokens: Some(12)",
    ] {
        assert!(
            rendered.contains(kept),
            "CompletionOptions Debug lost {kept}"
        );
    }
}

#[test]
fn rerank_options_debug_hides_api_key() {
    let options = RerankOptions {
        api_key: Some(KEY.to_string()),
        top_n: Some(3),
        ..Default::default()
    };
    let rendered = format!("{options:?}");
    assert_hidden(&rendered, KEY, "RerankOptions Debug");
    for kept in [
        "RerankOptions",
        "api_key: Some(\"[REDACTED]\")",
        "top_n: Some(3)",
    ] {
        assert!(rendered.contains(kept), "RerankOptions Debug lost {kept}");
    }
}

#[test]
fn control_plane_configuration_debug_hides_admin_key() {
    let client = Otari::from_config(Config::new(KEY).with_api_base("http://localhost:8000"))
        .expect("client builds");
    let control_plane = client.control_plane(TOKEN).expect("valid admin key");
    let rendered = format!("{:?}", control_plane.config());
    assert_hidden(&rendered, TOKEN, "control-plane Configuration Debug");
}

#[test]
fn invalid_credential_error_does_not_echo_it() {
    // A newline makes the header value invalid, so construction fails.
    let bad_key = format!("{KEY}\n");
    let error = Otari::from_config(Config::new(bad_key).with_api_base("http://localhost:8000"))
        .err()
        .expect("an invalid header value is rejected");
    assert_hidden(&error.to_string(), KEY, "error Display");
    assert_hidden(&format!("{error:?}"), KEY, "error Debug");

    let bad_token = format!("{TOKEN}\n");
    let error = Otari::from_config(
        Config::default()
            .with_api_base("http://localhost:8000")
            .with_extra("platform_token", bad_token),
    )
    .err()
    .expect("an invalid header value is rejected");
    assert_hidden(&error.to_string(), TOKEN, "error Display");
    assert_hidden(&format!("{error:?}"), TOKEN, "error Debug");
}
