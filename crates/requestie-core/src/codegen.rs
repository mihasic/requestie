use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use std::collections::BTreeMap;
use url::Url;

use crate::interp::{interpolate, substitute_path_params};
use crate::models::{AuthConfig, BodyType, HttpRequestSpec, KeyValueRow};
use crate::runner::{build_graphql_payload, encode_form_urlencoded};

/// Target language / format for request code snippet generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodegenLang {
    Curl,
    Python,
    CSharp,
    HttpFile,
}

impl CodegenLang {
    /// Parses a CLI/UI language identifier (`curl`, `python`, `csharp`, `http`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "curl" | "sh" | "bash" => Ok(Self::Curl),
            "python" | "py" | "httpx" => Ok(Self::Python),
            "csharp" | "cs" | "c#" | "dotnet" => Ok(Self::CSharp),
            "http" | "httpfile" | "rest" => Ok(Self::HttpFile),
            other => Err(format!(
                "Unsupported codegen language '{other}' (expected curl, python, csharp, or http)"
            )),
        }
    }
}

struct PreparedRequest {
    name: String,
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    multipart_fields: Vec<(String, String)>,
    auth_comment: Option<String>,
}

/// Generates an idiomatic, runnable code snippet for `req` in the chosen language.
pub fn generate_code(
    req: &HttpRequestSpec,
    vars: &BTreeMap<String, String>,
    default_auth: &AuthConfig,
    lang: CodegenLang,
) -> String {
    let prepared = prepare_request(req, vars, default_auth);
    match lang {
        CodegenLang::Curl => render_curl(&prepared),
        CodegenLang::Python => render_python(&prepared),
        CodegenLang::CSharp => render_csharp(&prepared),
        CodegenLang::HttpFile => render_http_file(&prepared),
    }
}

fn prepare_request(
    req: &HttpRequestSpec,
    vars: &BTreeMap<String, String>,
    default_auth: &AuthConfig,
) -> PreparedRequest {
    let method = req.method.trim().to_ascii_uppercase();
    let base_url = substitute_path_params(&req.url, &req.path_params, vars);

    let mut extra_query: Vec<(String, String)> = req
        .query_params
        .iter()
        .filter(|r| r.enabled && !r.key.trim().is_empty())
        .map(|r| {
            (
                interpolate(r.key.trim(), vars),
                interpolate(&r.value, vars),
            )
        })
        .collect();

    let effective_auth = match &req.auth {
        AuthConfig::Inherit => match default_auth {
            AuthConfig::Inherit => &AuthConfig::None,
            other => other,
        },
        other => other,
    };

    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|r| r.enabled && !r.key.trim().is_empty())
        .map(|r| {
            (
                interpolate(r.key.trim(), vars),
                interpolate(&r.value, vars),
            )
        })
        .collect();

    let has_auth_header = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
    let mut auth_comment = None;

    match effective_auth {
        AuthConfig::Inherit | AuthConfig::None => {}
        AuthConfig::Bearer { token } => {
            if !has_auth_header {
                headers.push((
                    "Authorization".to_string(),
                    format!("Bearer {}", interpolate(token, vars)),
                ));
            }
        }
        AuthConfig::Basic { username, password } => {
            if !has_auth_header {
                let creds = format!(
                    "{}:{}",
                    interpolate(username, vars),
                    interpolate(password, vars)
                );
                headers.push((
                    "Authorization".to_string(),
                    format!("Basic {}", STANDARD.encode(creds.as_bytes())),
                ));
            }
        }
        AuthConfig::ApiKey {
            header_name,
            value,
            in_query,
        } => {
            let k = interpolate(header_name, vars);
            let v = interpolate(value, vars);
            if in_query.unwrap_or(false) {
                extra_query.push((k, v));
            } else if !headers.iter().any(|(hk, _)| hk.eq_ignore_ascii_case(&k)) {
                headers.push((k, v));
            }
        }
        AuthConfig::OAuth2ClientCredentials { .. } => {
            auth_comment = Some("OAuth2 Client Credentials token required".to_string());
            if !has_auth_header {
                headers.push(("Authorization".to_string(), "Bearer <ACCESS_TOKEN>".to_string()));
            }
        }
        AuthConfig::OAuth2Pkce { .. } => {
            auth_comment = Some("OAuth2 PKCE token required".to_string());
            if !has_auth_header {
                headers.push(("Authorization".to_string(), "Bearer <ACCESS_TOKEN>".to_string()));
            }
        }
        AuthConfig::AzCli { scope } => {
            auth_comment = Some(format!(
                "Azure CLI token required for scope {}",
                interpolate(scope, vars)
            ));
            if !has_auth_header {
                headers.push(("Authorization".to_string(), "Bearer <AZ_TOKEN>".to_string()));
            }
        }
    }

    let url = append_query_params(&base_url, &extra_query);

    let has_content_type = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));

    let mut body = None;
    let mut multipart_fields = Vec::new();

    match req.body_type {
        BodyType::None => {}
        BodyType::Json => {
            if !has_content_type {
                headers.push(("Content-Type".to_string(), "application/json".to_string()));
            }
            body = Some(interpolate(&req.body, vars));
        }
        BodyType::FormUrlencoded => {
            if !has_content_type {
                headers.push((
                    "Content-Type".to_string(),
                    "application/x-www-form-urlencoded".to_string(),
                ));
            }
            body = Some(encode_form_urlencoded(&req.form_fields, &req.body, vars));
        }
        BodyType::Raw => {
            body = Some(interpolate(&req.body, vars));
        }
        BodyType::Multipart => {
            multipart_fields = resolve_kv_rows(&req.multipart_fields, vars);
        }
        BodyType::Graphql => {
            if !has_content_type {
                headers.push(("Content-Type".to_string(), "application/json".to_string()));
            }
            let payload = build_graphql_payload(&req.body, &req.graphql_variables, vars)
                .unwrap_or_else(|_| interpolate(&req.body, vars));
            body = Some(payload);
        }
    }

    PreparedRequest {
        name: req.name.clone(),
        method,
        url,
        headers,
        body,
        multipart_fields,
        auth_comment,
    }
}

fn resolve_kv_rows(rows: &[KeyValueRow], vars: &BTreeMap<String, String>) -> Vec<(String, String)> {
    rows.iter()
        .filter(|r| r.enabled && !r.key.trim().is_empty())
        .map(|r| (interpolate(r.key.trim(), vars), interpolate(&r.value, vars)))
        .collect()
}

fn append_query_params(base_url: &str, params: &[(String, String)]) -> String {
    if params.is_empty() {
        return base_url.to_string();
    }
    if let Ok(mut parsed) = Url::parse(base_url) {
        {
            let mut qp = parsed.query_pairs_mut();
            for (k, v) in params {
                qp.append_pair(k, v);
            }
        }
        return parsed.to_string();
    }

    // Fallback when URL still contains unresolved `{{host}}` placeholders.
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in params {
        ser.append_pair(k, v);
    }
    let query = ser.finish();
    let sep = if base_url.contains('?') { '&' } else { '?' };
    format!("{base_url}{sep}{query}")
}

fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn render_curl(req: &PreparedRequest) -> String {
    let mut lines = Vec::new();
    if let Some(comment) = &req.auth_comment {
        lines.push(format!("# {comment}"));
    }
    lines.push(format!("curl -X {} {}", req.method, sh_single_quote(&req.url)));

    for (k, v) in &req.headers {
        lines.push(format!("  -H {}", sh_single_quote(&format!("{k}: {v}"))));
    }

    if !req.multipart_fields.is_empty() {
        for (k, v) in &req.multipart_fields {
            let val = if let Some(path) = v.strip_prefix("@file:") {
                format!("@{}", path.trim())
            } else {
                v.clone()
            };
            lines.push(format!("  -F {}", sh_single_quote(&format!("{k}={val}"))));
        }
    } else if let Some(body) = &req.body {
        if !body.is_empty() {
            lines.push(format!("  --data-raw {}", sh_single_quote(body)));
        }
    }

    lines.join(" \\\n")
}

fn py_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn render_python(req: &PreparedRequest) -> String {
    let mut lines = vec!["import httpx".to_string(), String::new()];
    if let Some(comment) = &req.auth_comment {
        lines.push(format!("# {comment}"));
    }
    lines.push(format!("url = {}", py_quote(&req.url)));

    if !req.headers.is_empty() {
        lines.push("headers = {".to_string());
        for (k, v) in &req.headers {
            lines.push(format!("    {}: {},", py_quote(k), py_quote(v)));
        }
        lines.push("}".to_string());
    }

    let mut args = vec![py_quote(&req.method), "url".to_string()];
    if !req.headers.is_empty() {
        args.push("headers=headers".to_string());
    }

    if !req.multipart_fields.is_empty() {
        let mut data_fields = Vec::new();
        let mut file_fields = Vec::new();
        for (k, v) in &req.multipart_fields {
            if let Some(path) = v.strip_prefix("@file:") {
                file_fields.push((k, path.trim()));
            } else {
                data_fields.push((k, v.as_str()));
            }
        }
        if !data_fields.is_empty() {
            lines.push("data = {".to_string());
            for (k, v) in data_fields {
                lines.push(format!("    {}: {},", py_quote(k), py_quote(v)));
            }
            lines.push("}".to_string());
            args.push("data=data".to_string());
        }
        if !file_fields.is_empty() {
            lines.push("files = {".to_string());
            for (k, path) in file_fields {
                lines.push(format!("    {}: open({}, \"rb\"),", py_quote(k), py_quote(path)));
            }
            lines.push("}".to_string());
            args.push("files=files".to_string());
        }
    } else if let Some(body) = &req.body {
        if !body.is_empty() {
            lines.push(format!("content = {}", py_quote(body)));
            args.push("content=content".to_string());
        }
    }

    lines.push(String::new());
    lines.push(format!("response = httpx.request({})", args.join(", ")));
    lines.push("print(response.status_code)".to_string());
    lines.push("print(response.text)".to_string());
    lines.join("\n")
}

fn cs_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn render_csharp(req: &PreparedRequest) -> String {
    let mut lines = vec![
        "using System.Net.Http;".to_string(),
        "using System.Text;".to_string(),
        String::new(),
    ];
    if let Some(comment) = &req.auth_comment {
        lines.push(format!("// {comment}"));
    }
    lines.push("using var client = new HttpClient();".to_string());
    lines.push(format!(
        "using var request = new HttpRequestMessage(new HttpMethod({}), {});",
        cs_quote(&req.method),
        cs_quote(&req.url)
    ));

    let mut content_type = None;
    for (k, v) in &req.headers {
        if k.eq_ignore_ascii_case("content-type") {
            content_type = Some(v.as_str());
        } else {
            lines.push(format!(
                "request.Headers.TryAddWithoutValidation({}, {});",
                cs_quote(k),
                cs_quote(v)
            ));
        }
    }

    if !req.multipart_fields.is_empty() {
        lines.push("using var multipart = new MultipartFormDataContent();".to_string());
        for (k, v) in &req.multipart_fields {
            if let Some(path) = v.strip_prefix("@file:") {
                let path = path.trim();
                let filename = std::path::Path::new(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file");
                lines.push(format!(
                    "multipart.Add(new ByteArrayContent(File.ReadAllBytes({})), {}, {});",
                    cs_quote(path),
                    cs_quote(k),
                    cs_quote(filename)
                ));
            } else {
                lines.push(format!(
                    "multipart.Add(new StringContent({}), {});",
                    cs_quote(v),
                    cs_quote(k)
                ));
            }
        }
        lines.push("request.Content = multipart;".to_string());
    } else if let Some(body) = &req.body {
        if !body.is_empty() {
            let media = content_type.unwrap_or("text/plain");
            lines.push(format!(
                "request.Content = new StringContent({}, Encoding.UTF8, {});",
                cs_quote(body),
                cs_quote(media)
            ));
        }
    }

    lines.push(String::new());
    lines.push("using var response = await client.SendAsync(request);".to_string());
    lines.push("Console.WriteLine((int)response.StatusCode);".to_string());
    lines.push("Console.WriteLine(await response.Content.ReadAsStringAsync());".to_string());
    lines.join("\n")
}

fn render_http_file(req: &PreparedRequest) -> String {
    let mut lines = Vec::new();
    let title = if req.name.trim().is_empty() {
        req.url.as_str()
    } else {
        req.name.as_str()
    };
    lines.push(format!("### {title}"));
    if let Some(comment) = &req.auth_comment {
        lines.push(format!("# {comment}"));
    }
    lines.push(format!("{} {}", req.method, req.url));

    if !req.multipart_fields.is_empty() {
        let boundary = "----RequestieBoundary";
        let has_ct = req
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        for (k, v) in &req.headers {
            lines.push(format!("{k}: {v}"));
        }
        if !has_ct {
            lines.push(format!("Content-Type: multipart/form-data; boundary={boundary}"));
        }
        lines.push(String::new());
        for (k, v) in &req.multipart_fields {
            lines.push(format!("--{boundary}"));
            if let Some(path) = v.strip_prefix("@file:") {
                let p = path.trim();
                let filename = std::path::Path::new(p)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file");
                lines.push(format!(
                    "Content-Disposition: form-data; name=\"{k}\"; filename=\"{filename}\""
                ));
                lines.push(String::new());
                lines.push(format!("< {p}"));
            } else {
                lines.push(format!("Content-Disposition: form-data; name=\"{k}\""));
                lines.push(String::new());
                lines.push(v.clone());
            }
        }
        lines.push(format!("--{boundary}--"));
    } else {
        for (k, v) in &req.headers {
            lines.push(format!("{k}: {v}"));
        }
        if let Some(body) = &req.body {
            if !body.is_empty() {
                lines.push(String::new());
                lines.push(body.clone());
            }
        }
    }

    lines.join("\n")
}
