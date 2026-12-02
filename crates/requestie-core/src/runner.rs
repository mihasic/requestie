use reqwest::Method;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};
use url::Url;
use uuid::Uuid;

use crate::auth::{resolve_auth, ResolvedAuth};
use crate::interp::{interpolate, substitute_path_params};
use crate::models::{
    AssertionKind, AssertionOutcome, AssertionRule, BodyType, EnvironmentData, ExecutionResponse,
    HttpRequestSpec, KeyValueRow, WorkspaceManifest,
};

/// Executes an HTTP request against the given environment, extracting variables and evaluating assertions.
pub async fn execute_http_request(
    manifest: &WorkspaceManifest,
    env: Option<&EnvironmentData>,
    request: &HttpRequestSpec,
) -> Result<ExecutionResponse, String> {
    let vars = env.map(|e| e.variables.clone()).unwrap_or_default();

    let method_str = request.method.trim().to_ascii_uppercase();
    let method = Method::from_bytes(method_str.as_bytes())
        .map_err(|e| format!("Invalid HTTP method '{}': {e}", request.method))?;

    let raw_url = substitute_path_params(&request.url, &request.path_params, &vars);
    let mut url = Url::parse(&raw_url)
        .map_err(|e| format!("Invalid request URL '{raw_url}': {e}"))?;

    {
        let mut qp = url.query_pairs_mut();
        for row in request.query_params.iter().filter(|r| r.enabled && !r.key.trim().is_empty()) {
            qp.append_pair(
                &interpolate(row.key.trim(), &vars),
                &interpolate(&row.value, &vars),
            );
        }
    }

    let resolved_auth = resolve_auth(
        &request.auth,
        &manifest.default_auth,
        &vars,
        manifest.accept_invalid_certs,
    )
    .await?;

    if let ResolvedAuth::ApiKeyQuery {
        ref param_name,
        ref value,
    } = resolved_auth
    {
        url.query_pairs_mut().append_pair(param_name, value);
    }

    let resolved_url = url.to_string();

    let mut client_builder =
        reqwest::Client::builder().danger_accept_invalid_certs(manifest.accept_invalid_certs);
    if let Some(timeout_ms) = request.timeout_ms.filter(|&ms| ms > 0) {
        client_builder = client_builder.timeout(Duration::from_millis(timeout_ms));
    }
    if request.follow_redirects == Some(false) {
        client_builder = client_builder.redirect(reqwest::redirect::Policy::none());
    }
    let client = client_builder
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;

    let mut builder = client.request(method, url);

    let mut has_content_type = false;
    for row in request.headers.iter().filter(|r| r.enabled && !r.key.trim().is_empty()) {
        let key = interpolate(row.key.trim(), &vars);
        let val = interpolate(&row.value, &vars);
        if key.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        builder = builder.header(&key, &val);
    }

    builder = match resolved_auth {
        ResolvedAuth::None | ResolvedAuth::ApiKeyQuery { .. } => builder,
        ResolvedAuth::Bearer(token) => builder.bearer_auth(token),
        ResolvedAuth::Basic { username, password } => builder.basic_auth(username, Some(password)),
        ResolvedAuth::ApiKeyHeader { header_name, value } => builder.header(header_name, value),
    };

    match request.body_type {
        BodyType::None => {}
        BodyType::Json => {
            if !has_content_type {
                builder = builder.header("Content-Type", "application/json");
            }
            builder = builder.body(interpolate(&request.body, &vars));
        }
        BodyType::FormUrlencoded => {
            if !has_content_type {
                builder = builder.header("Content-Type", "application/x-www-form-urlencoded");
            }
            let encoded = encode_form_urlencoded(&request.form_fields, &request.body, &vars);
            builder = builder.body(encoded);
        }
        BodyType::Raw => {
            builder = builder.body(interpolate(&request.body, &vars));
        }
        BodyType::Multipart => {
            let (content_type, bytes) = build_multipart_body(&request.multipart_fields, &vars)?;
            if !has_content_type {
                builder = builder.header("Content-Type", content_type);
            }
            builder = builder.body(bytes);
        }
        BodyType::Graphql => {
            if !has_content_type {
                builder = builder.header("Content-Type", "application/json");
            }
            let payload = build_graphql_payload(&request.body, &request.graphql_variables, &vars)?;
            builder = builder.body(payload);
        }
    }

    let started = Instant::now();
    let resp = builder
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {e}"))?;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let status_code = resp.status();
    let status = status_code.as_u16();
    let status_text = status_code
        .canonical_reason()
        .unwrap_or("")
        .to_string();

    let resp_headers: Vec<KeyValueRow> = resp
        .headers()
        .iter()
        .map(|(k, v)| KeyValueRow {
            key: k.to_string(),
            value: v.to_str().unwrap_or("<binary>").to_string(),
            enabled: true,
            description: None,
        })
        .collect();

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed to read HTTP response body: {e}"))?;
    let size_bytes = bytes.len();

    let parsed_json: Option<Value> = serde_json::from_slice(&bytes).ok();
    let (body, is_json) = match &parsed_json {
        Some(json_val) => (
            serde_json::to_string_pretty(json_val).unwrap_or_default(),
            true,
        ),
        None => (String::from_utf8_lossy(&bytes).into_owned(), false),
    };

    let extracted_vars =
        evaluate_extractions(parsed_json.as_ref(), &resp_headers, &request.extract);
    let assertions = evaluate_assertions(
        status,
        elapsed_ms,
        &resp_headers,
        &body,
        parsed_json.as_ref(),
        &request.assertions,
        &vars,
    );

    let all_passed = assertions.iter().all(|a| a.passed);
    let ok = status_code.is_success() && all_passed;

    Ok(ExecutionResponse {
        ok,
        status,
        status_text,
        elapsed_ms,
        size_bytes,
        resolved_url,
        headers: resp_headers,
        body,
        is_json,
        extracted_vars,
        assertions,
    })
}

pub(crate) fn encode_form_urlencoded(
    form_fields: &[KeyValueRow],
    fallback_body: &str,
    vars: &BTreeMap<String, String>,
) -> String {
    if form_fields.is_empty() {
        return interpolate(fallback_body, vars);
    }
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for row in form_fields
        .iter()
        .filter(|r| r.enabled && !r.key.trim().is_empty())
    {
        ser.append_pair(
            &interpolate(row.key.trim(), vars),
            &interpolate(&row.value, vars),
        );
    }
    ser.finish()
}

pub(crate) fn build_graphql_payload(
    query: &str,
    variables: &str,
    vars: &BTreeMap<String, String>,
) -> Result<String, String> {
    let interpolated_query = interpolate(query, vars);
    let interpolated_vars = interpolate(variables, vars);
    let vars_val: Value = if interpolated_vars.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(&interpolated_vars)
            .map_err(|e| format!("Invalid GraphQL variables JSON: {e}"))?
    };
    let payload = json!({
        "query": interpolated_query,
        "variables": vars_val,
    });
    serde_json::to_string(&payload)
        .map_err(|e| format!("Failed to serialize GraphQL payload: {e}"))
}

fn build_multipart_body(
    fields: &[KeyValueRow],
    vars: &BTreeMap<String, String>,
) -> Result<(String, Vec<u8>), String> {
    let boundary = format!("----requestie-{}", Uuid::new_v4().simple());
    let mut body = Vec::new();

    for row in fields
        .iter()
        .filter(|r| r.enabled && !r.key.trim().is_empty())
    {
        let name = interpolate(row.key.trim(), vars).replace('"', "\\\"");
        let val = interpolate(&row.value, vars);

        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        if let Some(raw_path) = val.strip_prefix("@file:") {
            let path_str = raw_path.trim();
            let file_bytes = fs::read(path_str)
                .map_err(|e| format!("Failed to read multipart file '{path_str}': {e}"))?;
            let filename = Path::new(path_str)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .replace('"', "\\\"");
            body.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(&file_bytes);
            body.extend_from_slice(b"\r\n");
        } else {
            body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n")
                    .as_bytes(),
            );
        }
    }

    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), body))
}

fn evaluate_extractions(
    parsed_json: Option<&Value>,
    headers: &[KeyValueRow],
    rules: &[crate::models::ExtractionRule],
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();

    for rule in rules.iter().filter(|r| r.enabled && !r.variable.trim().is_empty()) {
        let pointer = rule.json_pointer.trim();
        if let Some(header_name) = pointer.strip_prefix("header:") {
            let target = header_name.trim();
            if let Some(found) = headers
                .iter()
                .find(|h| h.key.eq_ignore_ascii_case(target))
            {
                out.insert(rule.variable.clone(), found.value.clone());
            }
        } else if let Some(json) = parsed_json {
            if let Some(val) = json.pointer(pointer) {
                out.insert(rule.variable.clone(), json_value_to_string(val));
            }
        }
    }
    out
}

fn evaluate_assertions(
    status: u16,
    elapsed_ms: u64,
    headers: &[KeyValueRow],
    body: &str,
    parsed_json: Option<&Value>,
    rules: &[AssertionRule],
    vars: &BTreeMap<String, String>,
) -> Vec<AssertionOutcome> {
    rules
        .iter()
        .filter(|r| r.enabled)
        .map(|rule| {
            evaluate_single_assertion(status, elapsed_ms, headers, body, parsed_json, rule, vars)
        })
        .collect()
}

fn evaluate_single_assertion(
    status: u16,
    elapsed_ms: u64,
    headers: &[KeyValueRow],
    body: &str,
    parsed_json: Option<&Value>,
    rule: &AssertionRule,
    vars: &BTreeMap<String, String>,
) -> AssertionOutcome {
    let expected = interpolate(&rule.expected, vars);
    match rule.kind {
        AssertionKind::StatusEq => {
            let actual = status.to_string();
            let passed = actual == expected.trim();
            AssertionOutcome {
                rule: rule.clone(),
                passed,
                actual: Some(actual.clone()),
                message: if passed {
                    format!("Status is {actual}")
                } else {
                    format!("Expected status {expected}, got {actual}")
                },
            }
        }
        AssertionKind::JsonPointerEq => match parsed_json.and_then(|j| j.pointer(&rule.target)) {
            Some(val) => {
                let actual = json_value_to_string(val);
                let passed = actual == expected;
                AssertionOutcome {
                    rule: rule.clone(),
                    passed,
                    actual: Some(actual.clone()),
                    message: if passed {
                        format!("{} == {}", rule.target, expected)
                    } else {
                        format!("{} expected '{}', got '{}'", rule.target, expected, actual)
                    },
                }
            }
            None => AssertionOutcome {
                rule: rule.clone(),
                passed: false,
                actual: None,
                message: format!("JSON pointer '{}' not found in response", rule.target),
            },
        },
        AssertionKind::BodyContains => {
            let passed = body.contains(&expected);
            AssertionOutcome {
                rule: rule.clone(),
                passed,
                actual: None,
                message: if passed {
                    format!("Body contains '{expected}'")
                } else {
                    format!("Body does not contain '{expected}'")
                },
            }
        }
        AssertionKind::HeaderExists => {
            let found = headers
                .iter()
                .find(|h| h.key.eq_ignore_ascii_case(rule.target.trim()));
            let passed = found.is_some();
            AssertionOutcome {
                rule: rule.clone(),
                passed,
                actual: found.map(|h| h.value.clone()),
                message: if passed {
                    format!("Header '{}' exists", rule.target)
                } else {
                    format!("Header '{}' not found", rule.target)
                },
            }
        }
        AssertionKind::StatusInRange => {
            let actual = status.to_string();
            match parse_status_range(expected.trim()) {
                Some((lo, hi)) => {
                    let passed = status >= lo && status <= hi;
                    AssertionOutcome {
                        rule: rule.clone(),
                        passed,
                        actual: Some(actual.clone()),
                        message: if passed {
                            format!("Status {actual} is in range {lo}..{hi}")
                        } else {
                            format!("Expected status in {lo}..{hi}, got {actual}")
                        },
                    }
                }
                None => AssertionOutcome {
                    rule: rule.clone(),
                    passed: false,
                    actual: Some(actual),
                    message: format!("Invalid status range '{}'", expected.trim()),
                },
            }
        }
        AssertionKind::JsonPointerExists => match parsed_json.and_then(|j| j.pointer(&rule.target)) {
            Some(val) if !val.is_null() => AssertionOutcome {
                rule: rule.clone(),
                passed: true,
                actual: Some(json_value_to_string(val)),
                message: format!("JSON pointer '{}' exists and is non-null", rule.target),
            },
            Some(_) => AssertionOutcome {
                rule: rule.clone(),
                passed: false,
                actual: Some("null".to_string()),
                message: format!("JSON pointer '{}' is null", rule.target),
            },
            None => AssertionOutcome {
                rule: rule.clone(),
                passed: false,
                actual: None,
                message: format!("JSON pointer '{}' not found in response", rule.target),
            },
        },
        AssertionKind::HeaderEquals => {
            let found = headers
                .iter()
                .find(|h| h.key.eq_ignore_ascii_case(rule.target.trim()));
            match found {
                Some(h) => {
                    let passed = h.value == expected;
                    AssertionOutcome {
                        rule: rule.clone(),
                        passed,
                        actual: Some(h.value.clone()),
                        message: if passed {
                            format!("Header '{}' == '{}'", rule.target, expected)
                        } else {
                            format!(
                                "Header '{}' expected '{}', got '{}'",
                                rule.target, expected, h.value
                            )
                        },
                    }
                }
                None => AssertionOutcome {
                    rule: rule.clone(),
                    passed: false,
                    actual: None,
                    message: format!("Header '{}' not found", rule.target),
                },
            }
        }
        AssertionKind::ResponseTimeLtMs => {
            let actual = elapsed_ms.to_string();
            match expected.trim().parse::<u64>() {
                Ok(limit) => {
                    let passed = elapsed_ms < limit;
                    AssertionOutcome {
                        rule: rule.clone(),
                        passed,
                        actual: Some(actual.clone()),
                        message: if passed {
                            format!("Response time {elapsed_ms} ms < {limit} ms")
                        } else {
                            format!("Response time {elapsed_ms} ms >= {limit} ms")
                        },
                    }
                }
                Err(_) => AssertionOutcome {
                    rule: rule.clone(),
                    passed: false,
                    actual: Some(actual),
                    message: format!("Invalid response time threshold '{}'", expected.trim()),
                },
            }
        }
    }
}

fn parse_status_range(spec: &str) -> Option<(u16, u16)> {
    let lower = spec.to_ascii_lowercase();
    if lower.len() == 3 && lower.ends_with("xx") {
        let first = lower.as_bytes()[0];
        if first.is_ascii_digit() {
            let base = u16::from(first - b'0') * 100;
            return Some((base, base + 99));
        }
        return None;
    }
    if let Some((lo, hi)) = spec.split_once("..=").or_else(|| spec.split_once("..")) {
        let lo = lo.trim().parse::<u16>().ok()?;
        let hi = hi.trim().parse::<u16>().ok()?;
        return Some((lo.min(hi), lo.max(hi)));
    }
    if let Ok(exact) = spec.parse::<u16>() {
        return Some((exact, exact));
    }
    None
}

fn json_value_to_string(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}
