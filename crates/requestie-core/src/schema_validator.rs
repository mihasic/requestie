use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// A JSON syntax or JSON Schema validation issue mapped to a 0-based line/column span.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaIssue {
    pub line: u32,
    pub col_start: u32,
    pub col_end: u32,
    pub is_error: bool,
    pub path: String,
    pub message: String,
}

/// Property metadata extracted from a JSON Schema for editor autocomplete and hover hints.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaPropertyHint {
    pub name: String,
    pub prop_type: String,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub enum_values: Vec<String>,
    pub sample_value: String,
}

/// Validates a JSON request/response body for syntax errors and optional JSON Schema constraints.
pub fn validate_json_body(body: &str, schema: Option<&Value>) -> Vec<SchemaIssue> {
    let parsed: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(err) => {
            let line = err.line().saturating_sub(1) as u32;
            let col = err.column().saturating_sub(1) as u32;
            return vec![SchemaIssue {
                line,
                col_start: col,
                col_end: col + 1,
                is_error: true,
                path: "$".to_string(),
                message: format!("JSON syntax error: {err}"),
            }];
        }
    };

    let Some(schema) = schema else {
        return Vec::new();
    };

    let mut issues = Vec::new();
    let mut segments = Vec::new();
    validate_value_against_schema(body, &parsed, schema, &mut segments, &mut issues);
    issues
}

fn validate_value_against_schema(
    raw_body: &str,
    val: &Value,
    schema: &Value,
    segments: &mut Vec<String>,
    issues: &mut Vec<SchemaIssue>,
) {
    let Some(schema_obj) = schema.as_object() else {
        return;
    };

    if let Some(all_of) = schema_obj.get("allOf").and_then(Value::as_array) {
        for sub in all_of {
            validate_value_against_schema(raw_body, val, sub, segments, issues);
        }
    }

    if let Some(alts) = schema_obj
        .get("oneOf")
        .or_else(|| schema_obj.get("anyOf"))
        .and_then(Value::as_array)
    {
        if !alts.is_empty() {
            let mut best_issues: Option<Vec<SchemaIssue>> = None;
            let mut any_matched = false;
            for alt in alts {
                let mut alt_issues = Vec::new();
                validate_value_against_schema(raw_body, val, alt, segments, &mut alt_issues);
                if alt_issues.is_empty() {
                    any_matched = true;
                    break;
                }
                if best_issues
                    .as_ref()
                    .is_none_or(|b| alt_issues.len() < b.len())
                {
                    best_issues = Some(alt_issues);
                }
            }
            if !any_matched {
                if let Some(mut chosen) = best_issues {
                    issues.append(&mut chosen);
                }
            }
        }
    }

    let path_str = format_path(segments);

    if let Some(type_val) = schema_obj.get("type") {
        if !matches_schema_type(val, type_val) {
            let expected = describe_type_val(type_val);
            let actual = value_type_name(val);
            let (line, col_start, col_end) = locate_path_in_json(raw_body, segments);
            issues.push(SchemaIssue {
                line,
                col_start,
                col_end,
                is_error: true,
                path: path_str.clone(),
                message: format!("Expected type '{expected}', got '{actual}'"),
            });
            return;
        }
    }

    if let Some(enum_vals) = schema_obj.get("enum").and_then(Value::as_array) {
        if !enum_vals.contains(val) {
            let allowed: Vec<String> = enum_vals.iter().map(scalar_display).collect();
            let (line, col_start, col_end) = locate_path_in_json(raw_body, segments);
            issues.push(SchemaIssue {
                line,
                col_start,
                col_end,
                is_error: true,
                path: path_str.clone(),
                message: format!(
                    "Value {} is not one of allowed enum values [{}]",
                    scalar_display(val),
                    allowed.join(", ")
                ),
            });
        }
    }

    if let Some(num) = val.as_f64() {
        if let Some(min) = schema_obj.get("minimum").and_then(Value::as_f64) {
            if num < min {
                let (line, col_start, col_end) = locate_path_in_json(raw_body, segments);
                issues.push(SchemaIssue {
                    line,
                    col_start,
                    col_end,
                    is_error: true,
                    path: path_str.clone(),
                    message: format!("Value {num} is less than minimum {min}"),
                });
            }
        }
        if let Some(max) = schema_obj.get("maximum").and_then(Value::as_f64) {
            if num > max {
                let (line, col_start, col_end) = locate_path_in_json(raw_body, segments);
                issues.push(SchemaIssue {
                    line,
                    col_start,
                    col_end,
                    is_error: true,
                    path: path_str.clone(),
                    message: format!("Value {num} exceeds maximum {max}"),
                });
            }
        }
    }

    if let Some(s) = val.as_str() {
        let len = s.chars().count();
        if let Some(min_len) = schema_obj.get("minLength").and_then(Value::as_u64) {
            if (len as u64) < min_len {
                let (line, col_start, col_end) = locate_path_in_json(raw_body, segments);
                issues.push(SchemaIssue {
                    line,
                    col_start,
                    col_end,
                    is_error: true,
                    path: path_str.clone(),
                    message: format!("String length {len} is less than minLength {min_len}"),
                });
            }
        }
        if let Some(max_len) = schema_obj.get("maxLength").and_then(Value::as_u64) {
            if (len as u64) > max_len {
                let (line, col_start, col_end) = locate_path_in_json(raw_body, segments);
                issues.push(SchemaIssue {
                    line,
                    col_start,
                    col_end,
                    is_error: true,
                    path: path_str.clone(),
                    message: format!("String length {len} exceeds maxLength {max_len}"),
                });
            }
        }
    }

    if let Some(obj) = val.as_object() {
        if let Some(required) = schema_obj.get("required").and_then(Value::as_array) {
            for req in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(req) {
                    let (line, col_start, col_end) = locate_path_in_json(raw_body, segments);
                    let req_path = if path_str == "$" {
                        format!("$.{req}")
                    } else {
                        format!("{path_str}.{req}")
                    };
                    issues.push(SchemaIssue {
                        line,
                        col_start,
                        col_end,
                        is_error: true,
                        path: req_path,
                        message: format!("Missing required property '{req}'"),
                    });
                }
            }
        }

        let props = schema_obj.get("properties").and_then(Value::as_object);
        let disallow_additional = schema_obj.get("additionalProperties") == Some(&Value::Bool(false));

        for (k, v) in obj {
            segments.push(k.clone());
            if let Some(prop_schema) = props.and_then(|p| p.get(k)) {
                validate_value_against_schema(raw_body, v, prop_schema, segments, issues);
            } else if disallow_additional {
                let (line, col_start, col_end) = locate_path_in_json(raw_body, segments);
                issues.push(SchemaIssue {
                    line,
                    col_start,
                    col_end,
                    is_error: true,
                    path: format_path(segments),
                    message: format!("Additional property '{k}' is not allowed"),
                });
            }
            segments.pop();
        }
    }

    if let Some(arr) = val.as_array() {
        if let Some(items_schema) = schema_obj.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                segments.push(format!("[{idx}]"));
                validate_value_against_schema(raw_body, item, items_schema, segments, issues);
                segments.pop();
            }
        }
    }
}

fn matches_schema_type(val: &Value, type_val: &Value) -> bool {
    match type_val {
        Value::String(s) => matches_single_type(val, s),
        Value::Array(arr) => arr
            .iter()
            .filter_map(Value::as_str)
            .any(|t| matches_single_type(val, t)),
        _ => true,
    }
}

fn matches_single_type(val: &Value, expected: &str) -> bool {
    match expected {
        "string" => val.is_string(),
        "number" => val.is_number(),
        "integer" => val.is_i64() || val.is_u64(),
        "boolean" => val.is_boolean(),
        "array" => val.is_array(),
        "object" => val.is_object(),
        "null" => val.is_null(),
        _ => true,
    }
}

fn describe_type_val(type_val: &Value) -> String {
    match type_val {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" | "),
        _ => "any".to_string(),
    }
}

fn value_type_name(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                "integer"
            } else {
                "number"
            }
        }
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn format_path(segments: &[String]) -> String {
    if segments.is_empty() {
        return "$".to_string();
    }
    let mut out = String::from("$");
    for seg in segments {
        if seg.starts_with('[') {
            out.push_str(seg);
        } else {
            out.push('.');
            out.push_str(seg);
        }
    }
    out
}

fn locate_path_in_json(body: &str, segments: &[String]) -> (u32, u32, u32) {
    let key_segments: Vec<&str> = segments
        .iter()
        .map(String::as_str)
        .filter(|s| !s.starts_with('['))
        .collect();

    if key_segments.is_empty() {
        return (0, 0, 1);
    }

    let lines: Vec<&str> = body.lines().collect();
    let mut search_from = 0usize;
    let mut last_match = (0u32, 0u32, 1u32);

    for seg in key_segments {
        let needle = format!("\"{seg}\"");
        let mut found = None;
        for (line_idx, line) in lines.iter().enumerate().skip(search_from) {
            if let Some(pos) = find_json_key_col(line, &needle) {
                found = Some((line_idx, pos as u32, (pos + needle.len()) as u32));
                search_from = line_idx;
                break;
            }
        }
        if let Some((line_idx, col_start, col_end)) = found {
            last_match = (line_idx as u32, col_start, col_end);
        } else {
            // Fallback: scan from the start in case object keys appear out of order.
            for (line_idx, line) in lines.iter().enumerate() {
                if let Some(pos) = find_json_key_col(line, &needle) {
                    last_match = (line_idx as u32, pos as u32, (pos + needle.len()) as u32);
                    break;
                }
            }
        }
    }

    last_match
}

fn find_json_key_col(line: &str, quoted_key: &str) -> Option<usize> {
    let mut offset = 0usize;
    while let Some(rel) = line[offset..].find(quoted_key) {
        let abs = offset + rel;
        let rest = line[abs + quoted_key.len()..].trim_start();
        if rest.starts_with(':') {
            return Some(abs);
        }
        offset = abs + quoted_key.len();
    }
    None
}

/// Extracts property autocomplete & hover hints from a dereferenced JSON Schema.
pub fn extract_schema_completions(schema: &Value) -> Vec<SchemaPropertyHint> {
    let mut props = Map::new();
    let mut required = BTreeSet::new();
    collect_schema_properties(schema, &mut props, &mut required);

    props
        .into_iter()
        .map(|(name, prop_schema)| {
            let prop_type = prop_schema
                .get("type")
                .map(describe_type_val)
                .unwrap_or_else(|| {
                    if prop_schema.get("properties").is_some() {
                        "object".to_string()
                    } else {
                        "any".to_string()
                    }
                });
            let description = prop_schema
                .get("description")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let enum_values = prop_schema
                .get("enum")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().map(scalar_display).collect())
                .unwrap_or_default();
            let sample_value = synthesize_hint_sample(&prop_schema, &prop_type);
            let is_required = required.contains(&name);

            SchemaPropertyHint {
                name,
                prop_type,
                required: is_required,
                description,
                enum_values,
                sample_value,
            }
        })
        .collect()
}

fn collect_schema_properties(
    schema: &Value,
    props: &mut Map<String, Value>,
    required: &mut BTreeSet<String>,
) {
    let Some(obj) = schema.as_object() else {
        return;
    };

    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
        for sub in all_of {
            collect_schema_properties(sub, props, required);
        }
    }

    if let Some(first_alt) = obj
        .get("oneOf")
        .or_else(|| obj.get("anyOf"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        collect_schema_properties(first_alt, props, required);
    }

    if let Some(req_arr) = obj.get("required").and_then(Value::as_array) {
        for r in req_arr.iter().filter_map(Value::as_str) {
            required.insert(r.to_string());
        }
    }

    if let Some(obj_props) = obj.get("properties").and_then(Value::as_object) {
        for (k, v) in obj_props {
            props.insert(k.clone(), v.clone());
        }
    }
}

fn synthesize_hint_sample(prop_schema: &Value, prop_type: &str) -> String {
    if let Some(ex) = prop_schema
        .get("example")
        .or_else(|| prop_schema.get("default"))
        .or_else(|| {
            prop_schema
                .get("enum")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
        })
    {
        return serde_json::to_string(ex).unwrap_or_else(|_| "\"\"".to_string());
    }

    match prop_type {
        "integer" | "number" => "0".to_string(),
        "boolean" => "true".to_string(),
        "array" => "[]".to_string(),
        "object" => "{}".to_string(),
        "null" => "null".to_string(),
        _ => {
            let fmt = prop_schema
                .get("format")
                .and_then(Value::as_str)
                .unwrap_or("");
            let s = match fmt {
                "uuid" => "00000000-0000-0000-0000-000000000000",
                "date-time" => "2026-01-01T00:00:00Z",
                "date" => "2026-01-01",
                "email" => "user@example.com",
                "uri" | "url" => "https://example.com",
                _ => "string",
            };
            serde_json::to_string(s).unwrap_or_else(|_| "\"string\"".to_string())
        }
    }
}

fn scalar_display(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}
