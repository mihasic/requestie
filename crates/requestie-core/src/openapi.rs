use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::models::{
    AssertionRule, AuthConfig, BodyType, ExtractionRule, HttpRequestSpec, KeyValueRow,
    LoadedOpenApiSpec, OpenApiOperationSummary, OpenApiRef, OpenApiSource,
};

const MAX_REF_DEPTH: u8 = 8;
const HTTP_METHODS: &[&str] = &["get", "post", "put", "delete", "patch", "head", "options"];

/// Loads and parses an OpenAPI 3.0.x / 3.1.x (or Swagger 2.0) document from disk or HTTP(S).
pub async fn load_spec(
    workspace_root: &Path,
    source: &OpenApiSource,
    accept_invalid_certs: bool,
) -> LoadedOpenApiSpec {
    match load_spec_inner(workspace_root, source, accept_invalid_certs).await {
        Ok(spec) => spec,
        Err(err) => LoadedOpenApiSpec {
            source: source.clone(),
            title: source.name.clone(),
            version: String::new(),
            servers: Vec::new(),
            operations: Vec::new(),
            load_error: Some(err),
        },
    }
}

async fn load_spec_inner(
    workspace_root: &Path,
    source: &OpenApiSource,
    accept_invalid_certs: bool,
) -> Result<LoadedOpenApiSpec, String> {
    let raw = fetch_spec_text(workspace_root, &source.location, accept_invalid_certs).await?;
    let doc = parse_json_or_yaml(&source.location, &raw)?;
    parse_openapi_doc(source, &doc)
}

async fn fetch_spec_text(
    workspace_root: &Path,
    location: &str,
    accept_invalid_certs: bool,
) -> Result<String, String> {
    if location.starts_with("http://") || location.starts_with("https://") {
        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(accept_invalid_certs)
            .build()
            .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
        let resp = client
            .get(location)
            .send()
            .await
            .map_err(|e| format!("Failed to fetch OpenAPI spec from {location}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "Failed to fetch OpenAPI spec from {location}: HTTP {}",
                resp.status()
            ));
        }
        resp.text()
            .await
            .map_err(|e| format!("Failed to read OpenAPI response body: {e}"))
    } else {
        let p = Path::new(location);
        let full_path = if p.is_absolute() {
            p.to_path_buf()
        } else {
            workspace_root.join(p)
        };
        fs::read_to_string(&full_path)
            .map_err(|e| format!("Failed to read OpenAPI spec {}: {e}", full_path.display()))
    }
}

fn parse_json_or_yaml(location: &str, raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim_start();
    if location.ends_with(".json") || trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(raw) {
            return Ok(v);
        }
    }
    serde_saphyr::from_str::<Value>(raw).map_err(|e| format!("Failed to parse OpenAPI spec: {e}"))
}

/// Parses an already-deserialized OpenAPI/Swagger `Value` into a `LoadedOpenApiSpec`.
pub fn parse_openapi_doc(source: &OpenApiSource, doc: &Value) -> Result<LoadedOpenApiSpec, String> {
    let info = doc.get("info").and_then(Value::as_object);
    let title = info
        .and_then(|i| i.get("title"))
        .and_then(Value::as_str)
        .unwrap_or(&source.name)
        .to_string();
    let version = info
        .and_then(|i| i.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let servers = extract_servers(doc);
    let base_url = resolve_base_url(source, &servers);

    let mut operations = Vec::new();
    if let Some(paths) = doc.get("paths").and_then(Value::as_object) {
        for (path, path_item) in paths {
            let Some(path_obj) = path_item.as_object() else {
                continue;
            };
            let path_params = path_obj
                .get("parameters")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            for &method in HTTP_METHODS {
                let Some(op_val) = path_obj.get(method) else {
                    continue;
                };
                let op = resolve_ref(doc, op_val, 0);
                if !op.is_object() {
                    continue;
                }
                operations.push(build_operation_summary(
                    doc,
                    source,
                    &base_url,
                    method,
                    path,
                    &path_params,
                    &op,
                ));
            }
        }
    }

    Ok(LoadedOpenApiSpec {
        source: source.clone(),
        title,
        version,
        servers,
        operations,
        load_error: None,
    })
}

fn extract_servers(doc: &Value) -> Vec<String> {
    if let Some(servers) = doc.get("servers").and_then(Value::as_array) {
        let list: Vec<String> = servers
            .iter()
            .filter_map(|s| s.get("url").and_then(Value::as_str))
            .map(ToString::to_string)
            .collect();
        if !list.is_empty() {
            return list;
        }
    }

    // Swagger 2.0 fallback: host + basePath + schemes
    if let Some(host) = doc.get("host").and_then(Value::as_str) {
        let scheme = doc
            .get("schemes")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .unwrap_or("https");
        let base_path = doc.get("basePath").and_then(Value::as_str).unwrap_or("");
        return vec![format!("{scheme}://{host}{base_path}")];
    }

    Vec::new()
}

fn resolve_base_url(source: &OpenApiSource, servers: &[String]) -> String {
    if let Some(base) = source.default_base_url.as_deref() {
        let trimmed = base.trim();
        if !trimmed.is_empty() {
            return trimmed.trim_end_matches('/').to_string();
        }
    }
    if let Some(first) = servers.first() {
        let trimmed = first.trim();
        if !trimmed.is_empty() && trimmed != "/" {
            return trimmed.trim_end_matches('/').to_string();
        }
    }
    "{{host}}".to_string()
}

fn build_operation_summary(
    doc: &Value,
    source: &OpenApiSource,
    base_url: &str,
    method: &str,
    path: &str,
    path_level_params: &[Value],
    op: &Value,
) -> OpenApiOperationSummary {
    let upper_method = method.to_ascii_uppercase();
    let operation_key = format!("{upper_method} {path}");
    let operation_id = op
        .get("operationId")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let summary = op
        .get("summary")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let description = op
        .get("description")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let tags: Vec<String> = op
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();

    let mut merged_params: BTreeMap<(String, String), Value> = BTreeMap::new();
    let op_params = op
        .get("parameters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    for raw_param in path_level_params.iter().chain(op_params.iter()) {
        let p = resolve_ref(doc, raw_param, 0);
        let Some(name) = p.get("name").and_then(Value::as_str) else {
            continue;
        };
        let location = p.get("in").and_then(Value::as_str).unwrap_or("query");
        merged_params.insert((location.to_string(), name.to_string()), p);
    }

    let mut path_params = Vec::new();
    let mut query_params = Vec::new();
    let mut headers = Vec::new();
    let mut swagger_body_schema: Option<Value> = None;

    for ((location, name), param) in merged_params {
        let required = param
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(location == "path");
        let desc = param
            .get("description")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let schema = param.get("schema").unwrap_or(&Value::Null);
        let sample_val = if let Some(ex) = param.get("example") {
            scalar_to_string(ex)
        } else if schema.is_object() {
            scalar_to_string(&synthesize_sample(doc, schema, 0))
        } else {
            String::new()
        };

        match location.as_str() {
            "path" => path_params.push(KeyValueRow {
                key: name,
                value: sample_val,
                enabled: true,
                description: desc,
            }),
            "query" => query_params.push(KeyValueRow {
                key: name,
                value: sample_val,
                enabled: required,
                description: desc,
            }),
            "header" => headers.push(KeyValueRow {
                key: name,
                value: sample_val,
                enabled: required,
                description: desc,
            }),
            "body" => {
                swagger_body_schema = param.get("schema").cloned();
            }
            _ => {}
        }
    }

    let (body_type, body, request_json_schema) =
        extract_request_body(doc, op, swagger_body_schema.as_ref());

    let (extract, assertions) = extract_vendor_extensions(op);
    let response_schemas = extract_response_schemas(doc, op);
    let security_hint = extract_security_hint(doc, op);

    let folder = tags
        .first()
        .cloned()
        .unwrap_or_else(|| source.name.clone());
    let req_name = summary
        .clone()
        .or_else(|| operation_id.clone())
        .unwrap_or_else(|| operation_key.clone());
    let req_id = format!("{}:{}", source.id, operation_key);
    let url = format!("{base_url}{path}");

    let default_request = HttpRequestSpec {
        id: req_id,
        name: req_name,
        folder,
        method: upper_method,
        url,
        path_params,
        query_params,
        headers,
        body_type,
        body,
        auth: AuthConfig::Inherit,
        extract,
        assertions,
        open_api_ref: Some(OpenApiRef {
            spec_id: source.id.clone(),
            operation_key: operation_key.clone(),
        }),
        ..Default::default()
    };

    OpenApiOperationSummary {
        operation_key,
        operation_id,
        method: method.to_ascii_uppercase(),
        path: path.to_string(),
        summary,
        description,
        tags,
        default_request,
        request_json_schema,
        response_schemas,
        security_hint,
    }
}

fn extract_request_body(
    doc: &Value,
    op: &Value,
    swagger_body_schema: Option<&Value>,
) -> (BodyType, String, Option<Value>) {
    if let Some(raw_rb) = op.get("requestBody") {
        let rb = resolve_ref(doc, raw_rb, 0);
        if let Some(content) = rb.get("content").and_then(Value::as_object) {
            if let Some(json_media) = content.get("application/json") {
                return build_json_body(doc, json_media.get("schema"), json_media.get("example"));
            }
            if let Some(form_media) = content.get("application/x-www-form-urlencoded") {
                if let Some(schema) = form_media.get("schema") {
                    let sample = synthesize_sample(doc, schema, 0);
                    let body = if let Some(obj) = sample.as_object() {
                        obj.iter()
                            .map(|(k, v)| format!("{k}={}", scalar_to_string(v)))
                            .collect::<Vec<_>>()
                            .join("&")
                    } else {
                        String::new()
                    };
                    return (BodyType::FormUrlencoded, body, None);
                }
                return (BodyType::FormUrlencoded, String::new(), None);
            }
            if let Some((mime, media)) = content.iter().next() {
                if mime.contains("json") {
                    return build_json_body(doc, media.get("schema"), media.get("example"));
                }
                return (BodyType::Raw, String::new(), None);
            }
        }
    }

    if let Some(schema) = swagger_body_schema {
        return build_json_body(doc, Some(schema), None);
    }

    (BodyType::None, String::new(), None)
}

fn build_json_body(
    doc: &Value,
    schema_opt: Option<&Value>,
    media_example: Option<&Value>,
) -> (BodyType, String, Option<Value>) {
    let Some(raw_schema) = schema_opt else {
        let body = media_example
            .and_then(|v| serde_json::to_string_pretty(v).ok())
            .unwrap_or_default();
        return (BodyType::Json, body, None);
    };

    let deref_schema = dereference_schema(doc, raw_schema, 0);
    let sample = media_example
        .cloned()
        .unwrap_or_else(|| synthesize_sample(doc, raw_schema, 0));
    let body = serde_json::to_string_pretty(&sample).unwrap_or_else(|_| "{}".to_string());
    (BodyType::Json, body, Some(deref_schema))
}

fn extract_vendor_extensions(op: &Value) -> (Vec<ExtractionRule>, Vec<AssertionRule>) {
    let Some(ext) = op.get("x-requestie").and_then(Value::as_object) else {
        return (Vec::new(), Vec::new());
    };

    let extract = ext
        .get("extract")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let mut normalized = item.clone();
                    if let Some(obj) = normalized.as_object_mut() {
                        obj.entry("enabled".to_string()).or_insert(Value::Bool(true));
                    }
                    serde_json::from_value::<ExtractionRule>(normalized).ok()
                })
                .collect()
        })
        .unwrap_or_default();

    let assertions = ext
        .get("assertions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let mut normalized = item.clone();
                    if let Some(obj) = normalized.as_object_mut() {
                        obj.entry("enabled".to_string()).or_insert(Value::Bool(true));
                    }
                    serde_json::from_value::<AssertionRule>(normalized).ok()
                })
                .collect()
        })
        .unwrap_or_default();

    (extract, assertions)
}

fn extract_response_schemas(doc: &Value, op: &Value) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let Some(responses) = op.get("responses").and_then(Value::as_object) else {
        return out;
    };
    for (status_code, raw_resp) in responses {
        let resp = resolve_ref(doc, raw_resp, 0);
        let schema_opt = resp
            .pointer("/content/application~1json/schema")
            .or_else(|| {
                resp.get("content")
                    .and_then(Value::as_object)
                    .and_then(|content| {
                        content
                            .iter()
                            .find(|(mime, _)| mime.contains("json"))
                            .and_then(|(_, media)| media.get("schema"))
                    })
            })
            .or_else(|| resp.get("schema"));

        if let Some(schema) = schema_opt {
            out.insert(status_code.clone(), dereference_schema(doc, schema, 0));
        }
    }
    out
}

fn extract_security_hint(doc: &Value, op: &Value) -> Option<String> {
    let sec_arr = op
        .get("security")
        .or_else(|| doc.get("security"))
        .and_then(Value::as_array)?;
    if sec_arr.is_empty() {
        return None;
    }

    let schemes = doc
        .pointer("/components/securitySchemes")
        .or_else(|| doc.pointer("/securityDefinitions"))
        .and_then(Value::as_object);

    let mut hints = Vec::new();
    for req_item in sec_arr {
        let Some(req_obj) = req_item.as_object() else {
            continue;
        };
        let mut parts = Vec::new();
        for scheme_name in req_obj.keys() {
            let desc = schemes
                .and_then(|s| s.get(scheme_name))
                .map(|raw| resolve_ref(doc, raw, 0))
                .and_then(|scheme_val| {
                    let kind = scheme_val.get("type").and_then(Value::as_str)?;
                    match kind {
                        "http" => {
                            let scheme = scheme_val
                                .get("scheme")
                                .and_then(Value::as_str)
                                .unwrap_or("http");
                            Some(format!("{scheme} ({scheme_name})"))
                        }
                        "apiKey" => {
                            let location = scheme_val
                                .get("in")
                                .and_then(Value::as_str)
                                .unwrap_or("header");
                            let key_name = scheme_val
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("X-API-Key");
                            Some(format!("apiKey {location}:{key_name} ({scheme_name})"))
                        }
                        other => Some(format!("{other} ({scheme_name})")),
                    }
                })
                .unwrap_or_else(|| scheme_name.clone());
            parts.push(desc);
        }
        if !parts.is_empty() {
            hints.push(parts.join(" + "));
        }
    }

    if hints.is_empty() {
        None
    } else {
        Some(hints.join(" | "))
    }
}

/// Resolves an internal `#/...` JSON Pointer `$ref` up to `MAX_REF_DEPTH`.
pub fn resolve_ref(doc: &Value, val: &Value, depth: u8) -> Value {
    if depth >= MAX_REF_DEPTH {
        return val.clone();
    }
    if let Some(ref_str) = val.get("$ref").and_then(Value::as_str) {
        if let Some(pointer) = ref_str.strip_prefix('#') {
            if let Some(target) = doc.pointer(pointer) {
                let mut resolved = resolve_ref(doc, target, depth + 1);
                // Preserve sibling overrides (OpenAPI 3.1 allows siblings alongside $ref).
                if let (Some(orig_obj), Some(res_obj)) = (val.as_object(), resolved.as_object_mut())
                {
                    for (k, v) in orig_obj {
                        if k != "$ref" {
                            res_obj.insert(k.clone(), v.clone());
                        }
                    }
                }
                return resolved;
            }
        }
    }
    val.clone()
}

/// Recursively dereferences `$ref` entries inside a JSON Schema for standalone editor validation.
pub fn dereference_schema(doc: &Value, val: &Value, depth: u8) -> Value {
    if depth >= MAX_REF_DEPTH {
        return val.clone();
    }
    let resolved = resolve_ref(doc, val, depth);
    match resolved {
        Value::Object(obj) => {
            let mut out = Map::new();
            for (k, v) in obj {
                if k == "$ref" {
                    continue;
                }
                let mapped = match k.as_str() {
                    "properties" | "$defs" | "definitions" => {
                        if let Some(props) = v.as_object() {
                            let mut pmap = Map::new();
                            for (pk, pv) in props {
                                pmap.insert(pk.clone(), dereference_schema(doc, pv, depth + 1));
                            }
                            Value::Object(pmap)
                        } else {
                            v
                        }
                    }
                    "items" | "additionalProperties" if v.is_object() => {
                        dereference_schema(doc, &v, depth + 1)
                    }
                    "allOf" | "oneOf" | "anyOf" => {
                        if let Some(arr) = v.as_array() {
                            Value::Array(
                                arr.iter()
                                    .map(|item| dereference_schema(doc, item, depth + 1))
                                    .collect(),
                            )
                        } else {
                            v
                        }
                    }
                    _ => v,
                };
                out.insert(k, mapped);
            }
            merge_all_of_object_fields(&mut out);
            Value::Object(out)
        }
        other => other,
    }
}

/// Synthesizes a realistic sample JSON `Value` from an OpenAPI schema.
pub fn synthesize_sample(doc: &Value, schema: &Value, depth: u8) -> Value {
    if depth >= MAX_REF_DEPTH {
        return Value::Null;
    }

    let resolved = resolve_ref(doc, schema, depth);
    let Some(obj) = resolved.as_object() else {
        return Value::Null;
    };

    if let Some(example) = obj.get("example") {
        return example.clone();
    }
    if let Some(first_ex) = obj.get("examples").and_then(Value::as_array).and_then(|a| a.first()) {
        return first_ex.clone();
    }
    if let Some(default_val) = obj.get("default") {
        return default_val.clone();
    }
    if let Some(first_enum) = obj.get("enum").and_then(Value::as_array).and_then(|a| a.first()) {
        return first_enum.clone();
    }

    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
        let mut merged = Map::new();
        for sub in all_of {
            if let Value::Object(sub_obj) = synthesize_sample(doc, sub, depth + 1) {
                for (k, v) in sub_obj {
                    merged.insert(k, v);
                }
            }
        }
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, prop_schema) in props {
                merged.insert(k.clone(), synthesize_sample(doc, prop_schema, depth + 1));
            }
        }
        return Value::Object(merged);
    }

    if let Some(first_alt) = obj
        .get("oneOf")
        .or_else(|| obj.get("anyOf"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        return synthesize_sample(doc, first_alt, depth + 1);
    }

    let schema_type = match obj.get("type") {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null"),
        _ => None,
    };

    if schema_type == Some("object") || obj.contains_key("properties") {
        let mut map = Map::new();
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, prop_schema) in props {
                map.insert(k.clone(), synthesize_sample(doc, prop_schema, depth + 1));
            }
        }
        return Value::Object(map);
    }

    match schema_type {
        Some("array") => {
            if let Some(items) = obj.get("items") {
                Value::Array(vec![synthesize_sample(doc, items, depth + 1)])
            } else {
                Value::Array(Vec::new())
            }
        }
        Some("integer") | Some("number") => Value::Number(0.into()),
        Some("boolean") => Value::Bool(true),
        Some("string") | None => {
            let fmt = obj.get("format").and_then(Value::as_str).unwrap_or("");
            let s = match fmt {
                "uuid" => "00000000-0000-0000-0000-000000000000",
                "date-time" => "2026-01-01T00:00:00Z",
                "date" => "2026-01-01",
                "email" => "user@example.com",
                "uri" | "url" => "https://example.com",
                _ => "string",
            };
            Value::String(s.to_string())
        }
        Some("null") => Value::Null,
        _ => Value::String("string".to_string()),
    }
}

fn merge_all_of_object_fields(out: &mut Map<String, Value>) {
    let Some(all_of) = out.get("allOf").and_then(Value::as_array).cloned() else {
        return;
    };

    let mut merged_props = out
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut merged_required: Vec<Value> = out
        .get("required")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    for sub in &all_of {
        let Some(sub_obj) = sub.as_object() else {
            continue;
        };
        if let Some(props) = sub_obj.get("properties").and_then(Value::as_object) {
            for (k, v) in props {
                merged_props.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if let Some(req) = sub_obj.get("required").and_then(Value::as_array) {
            for r in req {
                if !merged_required.contains(r) {
                    merged_required.push(r.clone());
                }
            }
        }
        if !out.contains_key("type") {
            if let Some(t) = sub_obj.get("type") {
                out.insert("type".to_string(), t.clone());
            }
        }
    }

    if !merged_props.is_empty() {
        out.entry("type".to_string())
            .or_insert_with(|| Value::String("object".to_string()));
        out.insert("properties".to_string(), Value::Object(merged_props));
    }
    if !merged_required.is_empty() {
        out.insert("required".to_string(), Value::Array(merged_required));
    }
}

fn scalar_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}
