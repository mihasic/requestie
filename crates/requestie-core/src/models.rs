use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A single key/value row used for headers, query params, and path params.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KeyValueRow {
    pub key: String,
    pub value: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Authentication configuration matching the IPC contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthConfig {
    #[default]
    Inherit,
    None,
    Bearer {
        token: String,
    },
    Basic {
        username: String,
        password: String,
    },
    #[serde(rename_all = "camelCase")]
    ApiKey {
        header_name: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_query: Option<bool>,
    },
    #[serde(rename = "oauth2_client_credentials", rename_all = "camelCase")]
    OAuth2ClientCredentials {
        token_url: String,
        client_id: String,
        client_secret: String,
        scope: String,
    },
    #[serde(rename = "oauth2_pkce", rename_all = "camelCase")]
    OAuth2Pkce {
        auth_url: String,
        token_url: String,
        client_id: String,
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redirect_port: Option<u16>,
    },
    AzCli {
        scope: String,
    },
}

/// Supported response assertion kinds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssertionKind {
    StatusEq,
    JsonPointerEq,
    BodyContains,
    HeaderExists,
    StatusInRange,
    JsonPointerExists,
    HeaderEquals,
    ResponseTimeLtMs,
}

/// A single assertion rule evaluated against an HTTP response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AssertionRule {
    pub kind: AssertionKind,
    pub target: String,
    pub expected: String,
    pub enabled: bool,
}

/// A rule for extracting a JSON field into an environment variable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExtractionRule {
    pub variable: String,
    pub json_pointer: String,
    pub enabled: bool,
}

/// Reference linking a saved request back to an OpenAPI spec operation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiRef {
    pub spec_id: String,
    pub operation_key: String,
}

/// Request body encoding format.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BodyType {
    #[default]
    None,
    Json,
    FormUrlencoded,
    Raw,
    Multipart,
    Graphql,
}

/// Persisted and executable HTTP request specification.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct HttpRequestSpec {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub path_params: Vec<KeyValueRow>,
    #[serde(default)]
    pub query_params: Vec<KeyValueRow>,
    #[serde(default)]
    pub headers: Vec<KeyValueRow>,
    #[serde(default)]
    pub body_type: BodyType,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub form_fields: Vec<KeyValueRow>,
    #[serde(default)]
    pub multipart_fields: Vec<KeyValueRow>,
    #[serde(default)]
    pub graphql_variables: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_redirects: Option<bool>,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub extract: Vec<ExtractionRule>,
    #[serde(default)]
    pub assertions: Vec<AssertionRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_api_ref: Option<OpenApiRef>,
}

/// Configured OpenAPI specification source in a workspace.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiSource {
    pub id: String,
    pub name: String,
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_base_url: Option<String>,
}

/// Parsed OpenAPI operation metadata and pre-filled request template.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiOperationSummary {
    pub operation_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub default_request: HttpRequestSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_json_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub response_schemas: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_hint: Option<String>,
}

/// Loaded OpenAPI specification and any parse/fetch error.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoadedOpenApiSpec {
    pub source: OpenApiSource,
    pub title: String,
    pub version: String,
    #[serde(default)]
    pub servers: Vec<String>,
    #[serde(default)]
    pub operations: Vec<OpenApiOperationSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_error: Option<String>,
}

/// Environment variables and list of keys stored in `.secrets.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentData {
    pub name: String,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    #[serde(default)]
    pub secret_keys: Vec<String>,
}

/// Full workspace state returned to the UI and CLI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSnapshot {
    pub root_dir: String,
    pub name: String,
    pub active_environment: String,
    pub accept_invalid_certs: bool,
    pub default_auth: AuthConfig,
    #[serde(default)]
    pub spec_sources: Vec<OpenApiSource>,
    #[serde(default)]
    pub loaded_specs: Vec<LoadedOpenApiSpec>,
    #[serde(default)]
    pub environments: Vec<EnvironmentData>,
    #[serde(default)]
    pub saved_requests: Vec<HttpRequestSpec>,
}

/// Result of evaluating a single assertion rule.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AssertionOutcome {
    pub rule: AssertionRule,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    pub message: String,
}

/// HTTP response, timings, extractions, and assertions from running a request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionResponse {
    pub ok: bool,
    pub status: u16,
    pub status_text: String,
    pub elapsed_ms: u64,
    pub size_bytes: usize,
    pub resolved_url: String,
    #[serde(default)]
    pub headers: Vec<KeyValueRow>,
    pub body: String,
    pub is_json: bool,
    #[serde(default)]
    pub extracted_vars: BTreeMap<String, String>,
    #[serde(default)]
    pub assertions: Vec<AssertionOutcome>,
}

/// Manifest stored in `requestie.json` inside a workspace directory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceManifest {
    pub name: String,
    pub active_environment: String,
    #[serde(default)]
    pub accept_invalid_certs: bool,
    #[serde(default)]
    pub default_auth: AuthConfig,
    #[serde(default)]
    pub spec_sources: Vec<OpenApiSource>,
}
