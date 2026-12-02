use url::Url;
use uuid::Uuid;

use crate::models::{AuthConfig, BodyType, HttpRequestSpec, KeyValueRow, WorkspaceSnapshot};
use crate::workspace::{sanitize_filename, save_request};

/// Parses a shell `curl` command string into a runnable `HttpRequestSpec`.
pub fn parse_curl_command(curl_cmd: &str) -> Result<HttpRequestSpec, String> {
    let tokens = tokenize_shell(curl_cmd)?;
    if tokens.is_empty() {
        return Err("Empty curl command".to_string());
    }

    let mut idx = 0usize;
    if tokens[0].eq_ignore_ascii_case("curl") {
        idx = 1;
    }

    let mut method: Option<String> = None;
    let mut force_get = false;
    let mut url: Option<String> = None;
    let mut headers: Vec<KeyValueRow> = Vec::new();
    let mut data_parts: Vec<String> = Vec::new();
    let mut multipart_fields: Vec<KeyValueRow> = Vec::new();
    let mut auth = AuthConfig::Inherit;
    let mut follow_redirects: Option<bool> = None;
    let mut is_json_flag = false;

    while idx < tokens.len() {
        let tok = &tokens[idx];
        match tok.as_str() {
            "-X" | "--request" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| format!("Missing method after {tok}"))?;
                method = Some(val.to_ascii_uppercase());
            }
            _ if tok.starts_with("--request=") => {
                method = Some(tok["--request=".len()..].to_ascii_uppercase());
            }
            _ if tok.starts_with("-X") && tok.len() > 2 => {
                method = Some(tok[2..].to_ascii_uppercase());
            }
            "-H" | "--header" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| format!("Missing header value after {tok}"))?;
                push_header_or_auth(val, &mut headers, &mut auth);
            }
            _ if tok.starts_with("--header=") => {
                push_header_or_auth(&tok["--header=".len()..], &mut headers, &mut auth);
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-urlencode" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| format!("Missing body data after {tok}"))?;
                data_parts.push(val.clone());
            }
            "--json" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "Missing JSON data after --json".to_string())?;
                data_parts.push(val.clone());
                is_json_flag = true;
            }
            "-F" | "--form" | "--form-string" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| format!("Missing form field after {tok}"))?;
                if let Some((k, v)) = val.split_once('=') {
                    let mapped_val = if tok != "--form-string" && v.starts_with('@') {
                        format!("@file:{}", v[1..].trim())
                    } else {
                        v.to_string()
                    };
                    multipart_fields.push(KeyValueRow {
                        key: k.trim().to_string(),
                        value: mapped_val,
                        enabled: true,
                        description: None,
                    });
                }
            }
            "-u" | "--user" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| format!("Missing credentials after {tok}"))?;
                let (username, password) = val.split_once(':').unwrap_or((val.as_str(), ""));
                auth = AuthConfig::Basic {
                    username: username.to_string(),
                    password: password.to_string(),
                };
            }
            "-b" | "--cookie" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| format!("Missing cookie value after {tok}"))?;
                headers.push(KeyValueRow {
                    key: "Cookie".to_string(),
                    value: val.clone(),
                    enabled: true,
                    description: None,
                });
            }
            "-A" | "--user-agent" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| format!("Missing user-agent after {tok}"))?;
                headers.push(KeyValueRow {
                    key: "User-Agent".to_string(),
                    value: val.clone(),
                    enabled: true,
                    description: None,
                });
            }
            "-G" | "--get" => {
                force_get = true;
            }
            "-L" | "--location" => {
                follow_redirects = Some(true);
            }
            "--url" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "Missing URL after --url".to_string())?;
                url = Some(val.clone());
            }
            _ if tok.starts_with("--url=") => {
                url = Some(tok["--url=".len()..].to_string());
            }
            "-k" | "--insecure" | "-s" | "--silent" | "-S" | "--show-error" | "-v" | "--verbose"
            | "-i" | "--include" | "--compressed" => {}
            _ if tok.starts_with('-') => {
                // Skip unknown flags cleanly (consume next token only for known value flags if needed).
            }
            _ => {
                if url.is_none() {
                    url = Some(tok.clone());
                }
            }
        }
        idx += 1;
    }

    let raw_url = url.ok_or_else(|| "No URL found in curl command".to_string())?;
    let (clean_url, mut query_params) = split_url_query_params(&raw_url);

    let mut body = data_parts.join("&");
    let final_method = if force_get {
        if !body.is_empty() {
            for pair in body.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    query_params.push(KeyValueRow {
                        key: k.to_string(),
                        value: v.to_string(),
                        enabled: true,
                        description: None,
                    });
                }
            }
            body.clear();
        }
        "GET".to_string()
    } else if let Some(m) = method {
        m
    } else if !body.is_empty() || !multipart_fields.is_empty() {
        "POST".to_string()
    } else {
        "GET".to_string()
    };

    let content_type = headers
        .iter()
        .find(|h| h.key.eq_ignore_ascii_case("content-type"))
        .map(|h| h.value.to_ascii_lowercase())
        .unwrap_or_default();

    let body_type = if !multipart_fields.is_empty() {
        BodyType::Multipart
    } else if body.is_empty() {
        BodyType::None
    } else if is_json_flag
        || content_type.contains("json")
        || body.trim_start().starts_with('{')
        || body.trim_start().starts_with('[')
    {
        BodyType::Json
    } else if content_type.contains("x-www-form-urlencoded") {
        BodyType::FormUrlencoded
    } else {
        BodyType::Raw
    };

    let name = derive_request_name(&final_method, &clean_url);
    let id = format!(
        "curl-{}-{}",
        sanitize_filename(&name),
        &Uuid::new_v4().to_string()[..8]
    );

    Ok(HttpRequestSpec {
        id,
        name,
        folder: "Imported".to_string(),
        method: final_method,
        url: clean_url,
        query_params,
        headers,
        body_type,
        body,
        multipart_fields,
        follow_redirects,
        auth,
        ..Default::default()
    })
}

/// Parses a `curl` command, saves it into the workspace, and returns the updated snapshot and spec.
pub async fn import_curl_request(
    root_dir: String,
    curl_cmd: String,
    name: Option<String>,
) -> Result<(WorkspaceSnapshot, HttpRequestSpec), String> {
    let mut req = parse_curl_command(&curl_cmd)?;
    if let Some(custom_name) = name.filter(|s| !s.trim().is_empty()) {
        req.name = custom_name.trim().to_string();
        req.id = format!(
            "curl-{}-{}",
            sanitize_filename(&req.name),
            &Uuid::new_v4().to_string()[..8]
        );
    }
    let snap = save_request(root_dir, req.clone()).await?;
    Ok((snap, req))
}

fn push_header_or_auth(raw: &str, headers: &mut Vec<KeyValueRow>, auth: &mut AuthConfig) {
    let Some((k, v)) = raw.split_once(':') else {
        return;
    };
    let key = k.trim();
    let val = v.trim();
    if key.eq_ignore_ascii_case("authorization") {
        if let Some(token) = val
            .strip_prefix("Bearer ")
            .or_else(|| val.strip_prefix("bearer "))
        {
            *auth = AuthConfig::Bearer {
                token: token.trim().to_string(),
            };
            return;
        }
    }
    headers.push(KeyValueRow {
        key: key.to_string(),
        value: val.to_string(),
        enabled: true,
        description: None,
    });
}

fn split_url_query_params(raw_url: &str) -> (String, Vec<KeyValueRow>) {
    if let Ok(mut parsed) = Url::parse(raw_url) {
        let params: Vec<KeyValueRow> = parsed
            .query_pairs()
            .map(|(k, v)| KeyValueRow {
                key: k.into_owned(),
                value: v.into_owned(),
                enabled: true,
                description: None,
            })
            .collect();
        if !params.is_empty() {
            parsed.set_query(None);
            return (parsed.to_string(), params);
        }
        return (raw_url.to_string(), Vec::new());
    }

    if let Some((base, query)) = raw_url.split_once('?') {
        let params = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|pair| {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                KeyValueRow {
                    key: k.to_string(),
                    value: v.to_string(),
                    enabled: true,
                    description: None,
                }
            })
            .collect();
        return (base.to_string(), params);
    }

    (raw_url.to_string(), Vec::new())
}

fn derive_request_name(method: &str, clean_url: &str) -> String {
    if let Ok(parsed) = Url::parse(clean_url) {
        let path = parsed.path();
        if path.is_empty() || path == "/" {
            return format!("{method} {}", parsed.host_str().unwrap_or(clean_url));
        }
        return format!("{method} {path}");
    }
    format!("{method} {clean_url}")
}

fn tokenize_shell(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    if let Some(&next) = chars.peek() {
                        if matches!(next, '"' | '\\' | '$' | '`') {
                            current.push(chars.next().unwrap());
                        } else if next == '\n' {
                            chars.next();
                        } else if next == '\r' {
                            chars.next();
                            if chars.peek() == Some(&'\n') {
                                chars.next();
                            }
                        } else {
                            current.push(ch);
                        }
                    } else {
                        current.push(ch);
                    }
                } else {
                    current.push(ch);
                }
            }
            _ => {
                if ch == '\\' {
                    if let Some(&next) = chars.peek() {
                        if next == '\n' {
                            chars.next();
                            continue;
                        }
                        if next == '\r' {
                            chars.next();
                            if chars.peek() == Some(&'\n') {
                                chars.next();
                            }
                            continue;
                        }
                        in_token = true;
                        current.push(chars.next().unwrap());
                    }
                } else if ch == '\'' || ch == '"' {
                    in_token = true;
                    quote = Some(ch);
                } else if ch.is_whitespace() {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else {
                    in_token = true;
                    current.push(ch);
                }
            }
        }
    }

    if quote.is_some() {
        return Err("Unterminated quote in curl command".to_string());
    }
    if in_token {
        tokens.push(current);
    }

    Ok(tokens)
}
