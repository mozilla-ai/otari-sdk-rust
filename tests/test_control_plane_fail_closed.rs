//! `Otari::control_plane` fails closed: an admin key it cannot send is an
//! error before any request, never a management client that goes out
//! without `Authorization`. The success path, its headers, deadlines and
//! redirect refusal are covered in `tests/test_auth_origin_matrix.rs`
//! (`admin_precedence`, `wrong_origin_redirect_refused`),
//! `tests/test_generated_core.rs` and `tests/test_deadlines.rs`.

use otari::{Config, Otari, OtariError};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

const MARKER: &str = "marker-admin-key";

async fn gateway_and_client() -> (MockServer, Otari) {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let client = Otari::from_config(Config::new("marker-key").with_api_base(server.uri()))
        .expect("client builds");
    (server, client)
}

fn assert_rejected(result: otari::Result<otari::control_plane::ControlPlane>, message: &str) {
    let Err(error) = result else {
        panic!("the admin key was accepted");
    };
    assert!(
        matches!(&error, OtariError::InvalidRequest { message: m, .. } if m.as_ref() == message),
        "unexpected error: {error}"
    );
    assert!(
        !error.to_string().contains(MARKER),
        "Display echoed the key"
    );
    assert!(
        !format!("{error:?}").contains(MARKER),
        "Debug echoed the key"
    );
}

#[tokio::test]
async fn malformed_admin_key_is_rejected_before_any_request() {
    let (server, client) = gateway_and_client().await;
    for bad in [
        format!("{MARKER}\nx"),
        format!("{MARKER}\r\nInjected: 1"),
        format!("{MARKER}\u{7f}"),
        format!("{MARKER}\u{0}"),
    ] {
        assert_rejected(
            client.control_plane(bad),
            "the control-plane admin key is not a valid HTTP header value",
        );
    }
    let sent = server.received_requests().await.expect("recording is on");
    assert_eq!(sent.len(), 0, "a management request went out");
}

#[tokio::test]
async fn empty_admin_key_is_rejected() {
    let (server, client) = gateway_and_client().await;
    for empty in ["", " ", "\t \t"] {
        assert_rejected(
            client.control_plane(empty),
            "the control-plane admin key is empty",
        );
    }
    let sent = server.received_requests().await.expect("recording is on");
    assert_eq!(sent.len(), 0, "a management request went out");
}

#[tokio::test]
async fn valid_admin_key_sends_the_management_headers() {
    let (server, client) = gateway_and_client().await;
    let cp = client.control_plane(MARKER).expect("valid admin key");
    cp.keys().list(None, None).await.expect("list keys");

    let sent = server.received_requests().await.expect("recording is on");
    assert_eq!(sent.len(), 1);
    let headers = &sent[0].headers;
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    assert_eq!(
        get("authorization"),
        Some(format!("Bearer {MARKER}").as_str())
    );
    assert_eq!(get("content-type"), Some("application/json"));
    assert!(get("user-agent").is_some_and(|ua| ua.starts_with("otari-rust/")));
}

#[tokio::test]
async fn base_url_with_userinfo_is_rejected_for_management() {
    // reqwest would send the userinfo as Basic auth in place of the admin
    // bearer header, so the management client refuses such a base URL.
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(&server)
        .await;
    let origin = server.uri();
    let host = origin.trim_start_matches("http://");
    let client = Otari::from_config(
        Config::new("marker-key").with_api_base(format!("http://proxy-user:{MARKER}@{host}")),
    )
    .expect("client builds");
    let Err(error) = client.control_plane("marker-admin") else {
        panic!("a base URL with userinfo was accepted");
    };
    assert!(
        matches!(&error, OtariError::InvalidRequest { message, .. }
            if message.as_ref() == "the control-plane base URL must not contain userinfo"),
        "unexpected error: {error}"
    );
    assert!(
        !error.to_string().contains(MARKER),
        "Display echoed the URL"
    );
    assert!(
        !format!("{error:?}").contains(MARKER),
        "Debug echoed the URL"
    );
    let sent = server.received_requests().await.expect("recording is on");
    assert_eq!(sent.len(), 0, "a management request went out");
}
