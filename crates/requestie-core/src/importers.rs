use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::models::{
    AssertionKind, AssertionRule, AuthConfig, BodyType, EnvironmentData, HttpRequestSpec,
    KeyValueRow, WorkspaceManifest,
};
use crate::workspace::{persist_environment, persist_request, sanitize_filename};

const HTTP_METHODS: &[&str] = &["get", "post", "put", "delete", "patch", "head", "options"];

/// Imports a Bruno collection directory into the workspace.
pub fn import_bruno(
    root: &Path,
    bruno_dir: &Path,
    manifest: &mut WorkspaceManifest,
) -> Result<(), String> {
    if !bruno_dir.exists() {
        return Err(format!(
            "Bruno directory does not exist: {}",
            bruno_dir.display()
        ));
    }

    let bruno_json = bruno_dir.join("bruno.json");
    if bruno_json.exists() {
        if let Ok(raw) = fs::read_to_string(&bruno_json) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some(name) = val.get("name").and_then(Value::as_str) {
                    if !name.trim().is_empty() {
                        manifest.name = name.trim().to_string();
                    }
                }
            }
        }
    }

    let collection_bru = bruno_dir.join("collection.bru");
    if collection_bru.exists() {
        let raw = fs::read_to_string(&collection_bru)
            .map_err(|e| format!("Failed to read {}: {e}", collection_bru.display()))?;
        let blocks = parse_bru_blocks(&raw);
        if let Some(auth) = parse_bru_auth(&blocks, None) {
            manifest.default_auth = auth;
        }
    }

    let env_dir = bruno_dir.join("environments");
    if env_dir.exists() {
        let entries = fs::read_dir(&env_dir)
            .map_err(|e| format!("Failed to read Bruno environments dir: {e}"))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("Dir entry error: {e}"))?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("bru") {
                continue;
            }
            let raw = fs::read_to_string(&path)
                .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
            let env_name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("imported")
                .to_string();
            let blocks = parse_bru_blocks(&raw);
            let mut variables = BTreeMap::new();
            let mut secret_keys = Vec::new();

            if let Some(vars_block) = blocks.get("vars") {
                for row in parse_bru_kv(vars_block) {
                    if row.enabled {
                        variables.insert(row.key, row.value);
                    }
                }
            }
            if let Some(secret_block) = blocks.get("vars:secret") {
                for line in secret_block.lines() {
                    let key = line.trim().trim_matches(|c| c == '[' || c == ']' || c == ',');
                    if !key.is_empty() && !secret_keys.contains(&key.to_string()) {
                        secret_keys.push(key.to_string());
                    }
                }
            }

            let env = EnvironmentData {
                name: env_name,
                variables,
                secret_keys,
            };
            persist_environment(root, &env)?;
        }
    }

    let mut bru_files = Vec::new();
    collect_bru_files(bruno_dir, &mut bru_files)?;
    bru_files.sort();

    for file in bru_files {
        if file == collection_bru || file.starts_with(&env_dir) {
            continue;
        }
        let raw = fs::read_to_string(&file)
            .map_err(|e| format!("Failed to read {}: {e}", file.display()))?;
        let rel = file.strip_prefix(bruno_dir).unwrap_or(&file);
        let folder = rel
            .parent()
            .and_then(|p| p.to_str())
            .unwrap_or("")
            .replace('\\', "/");

        if let Some(req) = parse_bruno_request(&file, &folder, &raw) {
            persist_request(root, &req)?;
        }
    }

    Ok(())
}

fn collect_bru_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("Failed to read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Dir entry error: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_bru_files(&path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("bru") {
            out.push(path);
        }
    }
    Ok(())
}

fn parse_bruno_request(file: &Path, folder: &str, raw: &str) -> Option<HttpRequestSpec> {
    let blocks = parse_bru_blocks(raw);
    let meta = blocks.get("meta").map(|b| parse_bru_kv_map(b)).unwrap_or_default();

    let (method, method_block) = HTTP_METHODS
        .iter()
        .find_map(|&m| blocks.get(m).map(|b| (m.to_ascii_uppercase(), b)))?;

    let method_kv = parse_bru_kv_map(method_block);
    let url = method_kv.get("url").cloned().unwrap_or_default();
    let auth_mode = method_kv.get("auth").map(String::as_str);
    let body_mode = method_kv.get("body").map(String::as_str).unwrap_or("none");

    let name = meta
        .get("name")
        .cloned()
        .unwrap_or_else(|| {
            file.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("request")
                .to_string()
        });

    let id_base = if folder.is_empty() {
        name.clone()
    } else {
        format!("{folder}/{name}")
    };
    let id = format!("bru-{}", sanitize_filename(&id_base));

    let path_params = blocks
        .get("params:path")
        .map(|b| parse_bru_kv(b))
        .unwrap_or_default();
    let query_params = blocks
        .get("params:query")
        .map(|b| parse_bru_kv(b))
        .unwrap_or_default();
    let headers = blocks
        .get("headers")
        .map(|b| parse_bru_kv(b))
        .unwrap_or_default();

    let (body_type, body) = if let Some(json_body) = blocks.get("body:json") {
        (BodyType::Json, json_body.trim().to_string())
    } else if let Some(form_body) = blocks.get("body:form-urlencoded") {
        let encoded = parse_bru_kv(form_body)
            .into_iter()
            .filter(|r| r.enabled)
            .map(|r| format!("{}={}", r.key, r.value))
            .collect::<Vec<_>>()
            .join("&");
        (BodyType::FormUrlencoded, encoded)
    } else if let Some(text_body) = blocks.get("body:text").or_else(|| blocks.get("body:xml")) {
        (BodyType::Raw, text_body.trim().to_string())
    } else if body_mode == "json" {
        (BodyType::Json, String::new())
    } else {
        (BodyType::None, String::new())
    };

    let auth = parse_bru_auth(&blocks, auth_mode).unwrap_or(AuthConfig::Inherit);
    let assertions = blocks
        .get("tests")
        .map(|t| extract_bruno_status_assertions(t))
        .unwrap_or_default();

    Some(HttpRequestSpec {
        id,
        name,
        folder: folder.to_string(),
        method,
        url,
        path_params,
        query_params,
        headers,
        body_type,
        body,
        auth,
        extract: Vec::new(),
        assertions,
        open_api_ref: None,
        ..Default::default()
    })
}

/// Parses top-level `blockName { ... }` or `blockName [ ... ]` sections from a `.bru` file.
pub(crate) fn parse_bru_blocks(input: &str) -> BTreeMap<String, String> {
    let mut blocks = BTreeMap::new();
    let mut chars = input.char_indices().peekable();

    while let Some((idx, ch)) = chars.next() {
        if ch.is_whitespace() {
            continue;
        }
        // Read block header up to '{', '[', or newline
        let start = idx;
        let mut open_delim = None;
        for (i, c) in chars.by_ref() {
            if c == '{' || c == '[' {
                open_delim = Some((i, c, if c == '{' { '}' } else { ']' }));
                break;
            }
            if c == '\n' {
                break;
            }
        }
        let Some((open_idx, open_ch, close_ch)) = open_delim else {
            continue;
        };
        let header = input[start..open_idx].trim().to_string();
        if header.is_empty() {
            continue;
        }

        // Balance delimiters while ignoring them inside string literals.
        let mut depth = 1usize;
        let mut in_string = false;
        let mut quote_char = '"';
        let mut escaped = false;
        let body_start = open_idx + 1;
        let mut body_end = input.len();

        for (i, c) in chars.by_ref() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == quote_char {
                    in_string = false;
                }
                continue;
            }
            if c == '"' || c == '\'' {
                in_string = true;
                quote_char = c;
            } else if c == open_ch {
                depth += 1;
            } else if c == close_ch {
                depth -= 1;
                if depth == 0 {
                    body_end = i;
                    break;
                }
            }
        }

        let body = dedent_block(&input[body_start..body_end]);
        blocks.insert(header, body);
    }

    blocks
}

fn dedent_block(raw: &str) -> String {
    let trimmed = raw.trim_matches(|c| c == '\r' || c == '\n');
    let min_indent = trimmed
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);

    trimmed
        .lines()
        .map(|l| {
            if l.len() >= min_indent {
                &l[min_indent..]
            } else {
                l.trim_start()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_bru_kv(block: &str) -> Vec<KeyValueRow> {
    let mut rows = Vec::new();
    for line in block.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let (enabled, rest) = if let Some(stripped) = trimmed.strip_prefix('~') {
            (false, stripped.trim())
        } else {
            (true, trimmed)
        };
        if let Some((k, v)) = rest.split_once(':') {
            rows.push(KeyValueRow {
                key: k.trim().to_string(),
                value: v.trim().to_string(),
                enabled,
                description: None,
            });
        }
    }
    rows
}

fn parse_bru_kv_map(block: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for row in parse_bru_kv(block) {
        if row.enabled {
            map.insert(row.key, row.value);
        }
    }
    map
}

fn parse_bru_auth(blocks: &BTreeMap<String, String>, auth_mode: Option<&str>) -> Option<AuthConfig> {
    match auth_mode {
        Some("none") => return Some(AuthConfig::None),
        Some("inherit") => return Some(AuthConfig::Inherit),
        _ => {}
    }

    if let Some(b) = blocks.get("auth:bearer") {
        let kv = parse_bru_kv_map(b);
        return Some(AuthConfig::Bearer {
            token: kv.get("token").cloned().unwrap_or_default(),
        });
    }
    if let Some(b) = blocks.get("auth:basic") {
        let kv = parse_bru_kv_map(b);
        return Some(AuthConfig::Basic {
            username: kv.get("username").cloned().unwrap_or_default(),
            password: kv.get("password").cloned().unwrap_or_default(),
        });
    }
    if let Some(b) = blocks.get("auth:apikey") {
        let kv = parse_bru_kv_map(b);
        let in_query = kv.get("placement").is_some_and(|p| p == "queryparams" || p == "query");
        return Some(AuthConfig::ApiKey {
            header_name: kv.get("key").cloned().unwrap_or_else(|| "X-API-Key".to_string()),
            value: kv.get("value").cloned().unwrap_or_default(),
            in_query: if in_query { Some(true) } else { None },
        });
    }
    if let Some(b) = blocks.get("auth:oauth2") {
        let kv = parse_bru_kv_map(b);
        let grant_type = kv.get("grant_type").map(String::as_str).unwrap_or("");
        let token_url = kv.get("access_token_url").cloned().unwrap_or_default();
        let client_id = kv.get("client_id").cloned().unwrap_or_default();
        let client_secret = kv.get("client_secret").cloned().unwrap_or_default();
        let scope = kv.get("scope").cloned().unwrap_or_default();
        let auth_url = kv.get("authorization_url").cloned().unwrap_or_default();

        return match grant_type {
            "client_credentials" => Some(AuthConfig::OAuth2ClientCredentials {
                token_url,
                client_id,
                client_secret,
                scope,
            }),
            "authorization_code" | "authorization_code_pkce" => Some(AuthConfig::OAuth2Pkce {
                auth_url,
                token_url,
                client_id,
                scope,
                redirect_port: None,
            }),
            _ => None,
        };
    }

    None
}

fn extract_bruno_status_assertions(tests_block: &str) -> Vec<AssertionRule> {
    let mut rules = Vec::new();
    for needle in ["expect(res.status).to.equal(", "expect(res.getStatus()).to.equal("] {
        let mut rest = tests_block;
        while let Some(pos) = rest.find(needle) {
            let after = &rest[pos + needle.len()..];
            if let Some(end) = after.find(')') {
                let code = after[..end].trim();
                if code.chars().all(|c| c.is_ascii_digit()) && !code.is_empty() {
                    rules.push(AssertionRule {
                        kind: AssertionKind::StatusEq,
                        target: String::new(),
                        expected: code.to_string(),
                        enabled: true,
                    });
                }
                rest = &after[end..];
            } else {
                break;
            }
        }
    }
    rules
}

/// Imports a Postman v2.1 collection JSON (and optional environment JSON) into the workspace.
pub fn import_postman(
    root: &Path,
    collection_path: &Path,
    environment_path: Option<&Path>,
    manifest: &mut WorkspaceManifest,
) -> Result<(), String> {
    let raw = fs::read_to_string(collection_path)
        .map_err(|e| format!("Failed to read Postman collection {}: {e}", collection_path.display()))?;
    let doc: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid Postman collection JSON: {e}"))?;

    if let Some(name) = doc.pointer("/info/name").and_then(Value::as_str) {
        if !name.trim().is_empty() {
            manifest.name = name.trim().to_string();
        }
    }

    if let Some(auth_val) = doc.get("auth") {
        if let Some(auth) = parse_postman_auth(auth_val) {
            manifest.default_auth = auth;
        }
    }

    if let Some(items) = doc.get("item").and_then(Value::as_array) {
        import_postman_items(root, items, "")?;
    }

    if let Some(env_path) = environment_path {
        import_postman_environment(root, env_path)?;
    }

    Ok(())
}

fn import_postman_items(root: &Path, items: &[Value], folder: &str) -> Result<(), String> {
    for item in items {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("request")
            .to_string();

        if let Some(sub_items) = item.get("item").and_then(Value::as_array) {
            let next_folder = if folder.is_empty() {
                name
            } else {
                format!("{folder}/{name}")
            };
            import_postman_items(root, sub_items, &next_folder)?;
            continue;
        }

        let Some(req_obj) = item.get("request") else {
            continue;
        };

        let method = req_obj
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .to_ascii_uppercase();

        let (url, path_params, query_params) = parse_postman_url(req_obj.get("url"));
        let headers = parse_postman_kv_array(req_obj.get("header"));
        let (body_type, body) = parse_postman_body(req_obj.get("body"));
        let auth = req_obj
            .get("auth")
            .and_then(parse_postman_auth)
            .unwrap_or(AuthConfig::Inherit);
        let assertions = parse_postman_test_assertions(item.get("event"));

        let id_seed = if folder.is_empty() {
            name.clone()
        } else {
            format!("{folder}/{name}")
        };
        let id = format!(
            "pm-{}-{}",
            sanitize_filename(&id_seed),
            &Uuid::new_v4().to_string()[..8]
        );

        let spec = HttpRequestSpec {
            id,
            name,
            folder: folder.to_string(),
            method,
            url,
            path_params,
            query_params,
            headers,
            body_type,
            body,
            auth,
            extract: Vec::new(),
            assertions,
            open_api_ref: None,
            ..Default::default()
        };
        persist_request(root, &spec)?;
    }
    Ok(())
}

fn parse_postman_url(url_val: Option<&Value>) -> (String, Vec<KeyValueRow>, Vec<KeyValueRow>) {
    let Some(val) = url_val else {
        return (String::new(), Vec::new(), Vec::new());
    };
    if let Some(raw) = val.as_str() {
        return (raw.to_string(), Vec::new(), Vec::new());
    }

    let raw = val
        .get("raw")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            let protocol = val.get("protocol").and_then(Value::as_str).unwrap_or("https");
            let host = val
                .get("host")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("."))
                .unwrap_or_default();
            let path = val
                .get("path")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("/"))
                .unwrap_or_default();
            if host.is_empty() {
                path
            } else if path.is_empty() {
                format!("{protocol}://{host}")
            } else {
                format!("{protocol}://{host}/{path}")
            }
        });

    let path_params = parse_postman_kv_array(val.get("variable"));
    let query_params = parse_postman_kv_array(val.get("query"));
    // Strip existing query string from raw if query_params were parsed separately to avoid duplicates.
    let clean_url = if !query_params.is_empty() {
        raw.split('?').next().unwrap_or(&raw).to_string()
    } else {
        raw
    };

    (clean_url, path_params, query_params)
}

fn parse_postman_kv_array(arr_val: Option<&Value>) -> Vec<KeyValueRow> {
    let Some(arr) = arr_val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|row| {
            let key = row.get("key").and_then(Value::as_str)?.to_string();
            let value = row
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let disabled = row.get("disabled").and_then(Value::as_bool).unwrap_or(false);
            let description = row
                .get("description")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            Some(KeyValueRow {
                key,
                value,
                enabled: !disabled,
                description,
            })
        })
        .collect()
}

fn parse_postman_body(body_val: Option<&Value>) -> (BodyType, String) {
    let Some(body) = body_val else {
        return (BodyType::None, String::new());
    };
    let mode = body.get("mode").and_then(Value::as_str).unwrap_or("none");
    match mode {
        "raw" => {
            let raw = body.get("raw").and_then(Value::as_str).unwrap_or("").to_string();
            let lang = body
                .pointer("/options/raw/language")
                .and_then(Value::as_str)
                .unwrap_or("");
            let trimmed = raw.trim_start();
            let body_type = if lang == "json" || trimmed.starts_with('{') || trimmed.starts_with('[') {
                BodyType::Json
            } else {
                BodyType::Raw
            };
            (body_type, raw)
        }
        "urlencoded" => {
            let rows = parse_postman_kv_array(body.get("urlencoded"));
            let encoded = rows
                .into_iter()
                .filter(|r| r.enabled)
                .map(|r| format!("{}={}", r.key, r.value))
                .collect::<Vec<_>>()
                .join("&");
            (BodyType::FormUrlencoded, encoded)
        }
        _ => (BodyType::None, String::new()),
    }
}

fn parse_postman_auth(auth_val: &Value) -> Option<AuthConfig> {
    let kind = auth_val.get("type").and_then(Value::as_str)?;
    let attrs = |section: &str| -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        if let Some(arr) = auth_val.get(section).and_then(Value::as_array) {
            for item in arr {
                if let (Some(k), Some(v)) = (
                    item.get("key").and_then(Value::as_str),
                    item.get("value").and_then(Value::as_str),
                ) {
                    map.insert(k.to_string(), v.to_string());
                }
            }
        }
        map
    };

    match kind {
        "noauth" => Some(AuthConfig::None),
        "bearer" => {
            let m = attrs("bearer");
            Some(AuthConfig::Bearer {
                token: m.get("token").cloned().unwrap_or_default(),
            })
        }
        "basic" => {
            let m = attrs("basic");
            Some(AuthConfig::Basic {
                username: m.get("username").cloned().unwrap_or_default(),
                password: m.get("password").cloned().unwrap_or_default(),
            })
        }
        "apikey" => {
            let m = attrs("apikey");
            let in_query = m.get("in").is_some_and(|v| v == "query");
            Some(AuthConfig::ApiKey {
                header_name: m.get("key").cloned().unwrap_or_else(|| "X-API-Key".to_string()),
                value: m.get("value").cloned().unwrap_or_default(),
                in_query: if in_query { Some(true) } else { None },
            })
        }
        "oauth2" => {
            let m = attrs("oauth2");
            let grant_type = m.get("grant_type").map(String::as_str).unwrap_or("");
            let token_url = m.get("accessTokenUrl").cloned().unwrap_or_default();
            let auth_url = m.get("authUrl").cloned().unwrap_or_default();
            let client_id = m.get("clientId").cloned().unwrap_or_default();
            let client_secret = m.get("clientSecret").cloned().unwrap_or_default();
            let scope = m.get("scope").cloned().unwrap_or_default();
            if grant_type == "client_credentials" {
                Some(AuthConfig::OAuth2ClientCredentials {
                    token_url,
                    client_id,
                    client_secret,
                    scope,
                })
            } else {
                Some(AuthConfig::OAuth2Pkce {
                    auth_url,
                    token_url,
                    client_id,
                    scope,
                    redirect_port: None,
                })
            }
        }
        _ => None,
    }
}

fn parse_postman_test_assertions(events_val: Option<&Value>) -> Vec<AssertionRule> {
    let mut rules = Vec::new();
    let Some(events) = events_val.and_then(Value::as_array) else {
        return rules;
    };
    for ev in events {
        if ev.get("listen").and_then(Value::as_str) != Some("test") {
            continue;
        }
        let Some(lines) = ev.pointer("/script/exec").and_then(Value::as_array) else {
            continue;
        };
        let script = lines
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        let needle = "to.have.status(";
        let mut rest = script.as_str();
        while let Some(pos) = rest.find(needle) {
            let after = &rest[pos + needle.len()..];
            if let Some(end) = after.find(')') {
                let code = after[..end].trim();
                if code.chars().all(|c| c.is_ascii_digit()) && !code.is_empty() {
                    rules.push(AssertionRule {
                        kind: AssertionKind::StatusEq,
                        target: String::new(),
                        expected: code.to_string(),
                        enabled: true,
                    });
                }
                rest = &after[end..];
            } else {
                break;
            }
        }
    }
    rules
}

fn import_postman_environment(root: &Path, env_path: &Path) -> Result<(), String> {
    let raw = fs::read_to_string(env_path)
        .map_err(|e| format!("Failed to read Postman environment {}: {e}", env_path.display()))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid Postman environment JSON: {e}"))?;

    let name = val
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("postman")
        .to_string();

    let mut variables = BTreeMap::new();
    let mut secret_keys = Vec::new();

    if let Some(values) = val.get("values").and_then(Value::as_array) {
        for entry in values {
            let enabled = entry.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            if !enabled {
                continue;
            }
            let Some(key) = entry.get("key").and_then(Value::as_str) else {
                continue;
            };
            let v = entry
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let is_secret = entry.get("type").and_then(Value::as_str) == Some("secret");
            variables.insert(key.to_string(), v);
            if is_secret && !secret_keys.contains(&key.to_string()) {
                secret_keys.push(key.to_string());
            }
        }
    }

    let env = EnvironmentData {
        name,
        variables,
        secret_keys,
    };
    persist_environment(root, &env)
}
