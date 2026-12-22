use std::error;
use std::fmt;

#[derive(Debug, Clone)]
pub struct ResponseContent<T> {
    pub status: reqwest::StatusCode,
    pub content: String,
    pub entity: Option<T>,
}

#[derive(Debug)]
pub enum Error<T> {
    Reqwest(reqwest::Error),
    Serde(serde_json::Error),
    Io(std::io::Error),
    ResponseError(ResponseContent<T>),
}

impl<T> fmt::Display for Error<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (module, e) = match self {
            Error::Reqwest(e) => ("reqwest", e.to_string()),
            Error::Serde(e) => ("serde", e.to_string()),
            Error::Io(e) => ("IO", e.to_string()),
            Error::ResponseError(e) => ("response", format!("status code {}", e.status)),
        };
        write!(f, "error in {}: {}", module, e)
    }
}

impl<T: fmt::Debug> error::Error for Error<T> {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        Some(match self {
            Error::Reqwest(e) => e,
            Error::Serde(e) => e,
            Error::Io(e) => e,
            Error::ResponseError(_) => return None,
        })
    }
}

impl<T> From<reqwest::Error> for Error<T> {
    fn from(e: reqwest::Error) -> Self {
        Error::Reqwest(e)
    }
}

impl<T> From<serde_json::Error> for Error<T> {
    fn from(e: serde_json::Error) -> Self {
        Error::Serde(e)
    }
}

impl<T> From<std::io::Error> for Error<T> {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub fn urlencode<T: AsRef<str>>(s: T) -> String {
    ::url::form_urlencoded::byte_serialize(s.as_ref().as_bytes()).collect()
}

pub fn parse_deep_object(prefix: &str, value: &serde_json::Value) -> Vec<(String, String)> {
    if let serde_json::Value::Object(object) = value {
        let mut params = vec![];

        for (key, value) in object {
            match value {
                serde_json::Value::Object(_) => params.append(&mut parse_deep_object(
                    &format!("{}[{}]", prefix, key),
                    value,
                )),
                serde_json::Value::Array(array) => {
                    for (i, value) in array.iter().enumerate() {
                        params.append(&mut parse_deep_object(
                            &format!("{}[{}][{}]", prefix, key, i),
                            value,
                        ));
                    }
                }
                serde_json::Value::String(s) => {
                    params.push((format!("{}[{}]", prefix, key), s.clone()))
                }
                _ => params.push((format!("{}[{}]", prefix, key), value.to_string())),
            }
        }

        return params;
    }

    unimplemented!("Only objects are supported with style=deepObject")
}

/// Internal use only
/// A content type supported by this client.
#[allow(dead_code)]
enum ContentType {
    Json,
    Text,
    Unsupported(String),
}

impl From<&str> for ContentType {
    fn from(content_type: &str) -> Self {
        if content_type.starts_with("application") && content_type.contains("json") {
            return Self::Json;
        } else if content_type.starts_with("text/plain") {
            return Self::Text;
        } else {
            return Self::Unsupported(content_type.to_string());
        }
    }
}

pub mod admin_api;
pub mod agent_recommenders_api;
pub mod agent_telemetry_api;
pub mod aliases_api;
pub mod audio_api;
pub mod audit_api;
pub mod auth_api;
pub mod batches_api;
pub mod bootstrap_api;
pub mod budgets_api;
pub mod catalog_api;
pub mod chat_api;
pub mod code_execution_api;
pub mod decisions_api;
pub mod embeddings_api;
pub mod end_users_api;
pub mod feedback_api;
pub mod fetch_api;
pub mod files_api;
pub mod health_api;
pub mod health_checks_api;
pub mod hooks_api;
pub mod hosted_providers_api;
pub mod images_api;
pub mod invitations_api;
pub mod key_api;
pub mod keys_api;
pub mod mcp_api;
pub mod mcp_catalog_api;
pub mod mcp_connections_api;
pub mod mcp_servers_api;
pub mod messages_api;
pub mod model_overrides_api;
pub mod models_api;
pub mod moderations_api;
pub mod oauth_api;
pub mod oauth_apps_api;
pub mod organization_budgets_api;
pub mod organization_guardrail_definitions_api;
pub mod organization_guardrails_api;
pub mod organization_keys_api;
pub mod organization_pricing_api;
pub mod organization_provider_filters_api;
pub mod organization_sso_api;
pub mod organization_traces_api;
pub mod organization_usage_api;
pub mod organizations_api;
pub mod otel_api;
pub mod overview_api;
pub mod platform_connect_api;
pub mod playground_api;
pub mod pricing_api;
pub mod provider_endpoints_api;
pub mod provider_keys_api;
pub mod providers_api;
pub mod rate_limits_api;
pub mod receipts_api;
pub mod rerank_api;
pub mod responses_api;
pub mod routing_api;
pub mod scoped_budgets_api;
pub mod search_api;
pub mod search_tools_api;
pub mod settings_api;
pub mod tinfoil_api;
pub mod tool_settings_api;
pub mod tools_api;
pub mod traces_api;
pub mod update_check_api;
pub mod usage_api;
pub mod users_api;
pub mod vector_stores_api;
pub mod videos_api;
pub mod web_search_keys_api;
pub mod workspace_activation_api;
pub mod workspace_code_execution_policy_api;
pub mod workspace_hosted_providers_api;
pub mod workspace_member_budget_policies_api;
pub mod workspace_web_search_api;
pub mod workspaces_api;

pub mod configuration;
