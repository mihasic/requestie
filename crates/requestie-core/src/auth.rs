use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;
use uuid::Uuid;

use crate::interp::interpolate;
use crate::models::AuthConfig;

#[derive(Clone)]
struct CachedToken {
    access_token: String,
    expires_at: Instant,
}

static TOKEN_CACHE: OnceLock<Mutex<HashMap<String, CachedToken>>> = OnceLock::new();

fn token_cache() -> &'static Mutex<HashMap<String, CachedToken>> {
    TOKEN_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Resolved authentication output ready to attach to a `reqwest::RequestBuilder`.
#[derive(Debug, Clone)]
pub enum ResolvedAuth {
    None,
    Bearer(String),
    Basic { username: String, password: String },
    ApiKeyHeader { header_name: String, value: String },
    ApiKeyQuery { param_name: String, value: String },
}

/// Resolves an `AuthConfig` (including `Inherit`, OAuth2 flows, and `az` CLI).
pub async fn resolve_auth(
    request_auth: &AuthConfig,
    workspace_default: &AuthConfig,
    vars: &BTreeMap<String, String>,
    accept_invalid_certs: bool,
) -> Result<ResolvedAuth, String> {
    let effective = match request_auth {
        AuthConfig::Inherit => match workspace_default {
            AuthConfig::Inherit => &AuthConfig::None,
            other => other,
        },
        other => other,
    };

    match effective {
        AuthConfig::Inherit | AuthConfig::None => Ok(ResolvedAuth::None),
        AuthConfig::Bearer { token } => Ok(ResolvedAuth::Bearer(interpolate(token, vars))),
        AuthConfig::Basic { username, password } => Ok(ResolvedAuth::Basic {
            username: interpolate(username, vars),
            password: interpolate(password, vars),
        }),
        AuthConfig::ApiKey {
            header_name,
            value,
            in_query,
        } => {
            let name = interpolate(header_name, vars);
            let val = interpolate(value, vars);
            if in_query.unwrap_or(false) {
                Ok(ResolvedAuth::ApiKeyQuery {
                    param_name: name,
                    value: val,
                })
            } else {
                Ok(ResolvedAuth::ApiKeyHeader {
                    header_name: name,
                    value: val,
                })
            }
        }
        AuthConfig::OAuth2ClientCredentials {
            token_url,
            client_id,
            client_secret,
            scope,
        } => {
            let token_url = interpolate(token_url, vars);
            let client_id = interpolate(client_id, vars);
            let client_secret = interpolate(client_secret, vars);
            let scope = interpolate(scope, vars);
            let token = fetch_client_credentials(
                &token_url,
                &client_id,
                &client_secret,
                &scope,
                accept_invalid_certs,
            )
            .await?;
            Ok(ResolvedAuth::Bearer(token))
        }
        AuthConfig::OAuth2Pkce {
            auth_url,
            token_url,
            client_id,
            scope,
            redirect_port,
        } => {
            let auth_url = interpolate(auth_url, vars);
            let token_url = interpolate(token_url, vars);
            let client_id = interpolate(client_id, vars);
            let scope = interpolate(scope, vars);
            let token = fetch_pkce_token(
                &auth_url,
                &token_url,
                &client_id,
                &scope,
                *redirect_port,
                accept_invalid_certs,
            )
            .await?;
            Ok(ResolvedAuth::Bearer(token))
        }
        AuthConfig::AzCli { scope } => {
            let scope = interpolate(scope, vars);
            let token = fetch_az_cli_token(&scope).await?;
            Ok(ResolvedAuth::Bearer(token))
        }
    }
}

fn get_cached_token(cache_key: &str) -> Option<String> {
    let guard = token_cache().lock().ok()?;
    let entry = guard.get(cache_key)?;
    if entry.expires_at > Instant::now() + Duration::from_secs(30) {
        Some(entry.access_token.clone())
    } else {
        None
    }
}

fn put_cached_token(cache_key: String, access_token: String, expires_in_secs: u64) {
    if let Ok(mut guard) = token_cache().lock() {
        guard.insert(
            cache_key,
            CachedToken {
                access_token,
                expires_at: Instant::now() + Duration::from_secs(expires_in_secs),
            },
        );
    }
}

async fn fetch_client_credentials(
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    scope: &str,
    accept_invalid_certs: bool,
) -> Result<String, String> {
    let cache_key = format!("cc|{token_url}|{client_id}|{scope}");
    if let Some(tok) = get_cached_token(&cache_key) {
        return Ok(tok);
    }

    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(accept_invalid_certs)
        .build()
        .map_err(|e| format!("Failed to build OAuth2 HTTP client: {e}"))?;

    let mut params = vec![
        ("grant_type", "client_credentials"),
        ("client_id", client_id),
        ("client_secret", client_secret),
    ];
    if !scope.trim().is_empty() {
        params.push(("scope", scope));
    }

    let resp = client
        .post(token_url)
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("OAuth2 client_credentials request failed: {e}"))?;

    let status = resp.status();
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid OAuth2 token response JSON (HTTP {status}): {e}"))?;

    if !status.is_success() {
        return Err(format!("OAuth2 client_credentials failed (HTTP {status}): {body}"));
    }

    let access_token = body
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("OAuth2 response missing access_token: {body}"))?
        .to_string();
    let expires_in = body
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);

    put_cached_token(cache_key, access_token.clone(), expires_in);
    Ok(access_token)
}

async fn fetch_pkce_token(
    auth_url: &str,
    token_url: &str,
    client_id: &str,
    scope: &str,
    redirect_port: Option<u16>,
    accept_invalid_certs: bool,
) -> Result<String, String> {
    let cache_key = format!("pkce|{token_url}|{client_id}|{scope}");
    if let Some(tok) = get_cached_token(&cache_key) {
        return Ok(tok);
    }

    // Generate 32 random bytes from two UUID v4s for the PKCE verifier.
    let mut raw_bytes = [0u8; 32];
    raw_bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    raw_bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    let code_verifier = URL_SAFE_NO_PAD.encode(raw_bytes);

    let challenge_digest = Sha256::digest(code_verifier.as_bytes());
    let code_challenge = URL_SAFE_NO_PAD.encode(challenge_digest);
    let state = Uuid::new_v4().to_string();

    let bind_addr = format!("127.0.0.1:{}", redirect_port.unwrap_or(0));
    let listener = TcpListener::bind(&bind_addr)
        .await
        .map_err(|e| format!("Failed to bind PKCE callback listener on {bind_addr}: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read PKCE callback port: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let mut full_auth = Url::parse(auth_url)
        .map_err(|e| format!("Invalid OAuth2 PKCE authUrl '{auth_url}': {e}"))?;
    {
        let mut qp = full_auth.query_pairs_mut();
        qp.append_pair("response_type", "code")
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state);
        if !scope.trim().is_empty() {
            qp.append_pair("scope", scope);
        }
    }

    open_browser(full_auth.as_str())?;

    let code = wait_for_pkce_callback(&listener, &state).await?;

    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(accept_invalid_certs)
        .build()
        .map_err(|e| format!("Failed to build OAuth2 HTTP client: {e}"))?;

    let params = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", client_id),
        ("code_verifier", code_verifier.as_str()),
    ];

    let resp = client
        .post(token_url)
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("OAuth2 PKCE token exchange failed: {e}"))?;

    let status = resp.status();
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid OAuth2 PKCE token JSON (HTTP {status}): {e}"))?;

    if !status.is_success() {
        return Err(format!("OAuth2 PKCE token exchange failed (HTTP {status}): {body}"));
    }

    let access_token = body
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("OAuth2 PKCE response missing access_token: {body}"))?
        .to_string();
    let expires_in = body
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);

    put_cached_token(cache_key, access_token.clone(), expires_in);
    Ok(access_token)
}

fn open_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(target_os = "macos"))]
    let cmd = "xdg-open";

    std::process::Command::new(cmd)
        .arg(url)
        .spawn()
        .map_err(|e| format!("Failed to open browser for OAuth2 PKCE ({cmd}): {e}"))?;
    Ok(())
}

async fn wait_for_pkce_callback(listener: &TcpListener, expected_state: &str) -> Result<String, String> {
    let accept_fut = async {
        let (mut socket, _) = listener
            .accept()
            .await
            .map_err(|e| format!("PKCE callback accept error: {e}"))?;
        let mut buf = [0u8; 4096];
        let n = socket
            .read(&mut buf)
            .await
            .map_err(|e| format!("PKCE callback read error: {e}"))?;
        let req_str = String::from_utf8_lossy(&buf[..n]);
        let first_line = req_str.lines().next().unwrap_or("");
        let path_part = first_line.split_whitespace().nth(1).unwrap_or("/");
        let parsed = Url::parse(&format!("http://127.0.0.1{path_part}"))
            .map_err(|e| format!("Failed to parse PKCE callback URL: {e}"))?;

        let mut code = None;
        let mut state = None;
        let mut error = None;
        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "code" => code = Some(v.into_owned()),
                "state" => state = Some(v.into_owned()),
                "error" => error = Some(v.into_owned()),
                _ => {}
            }
        }

        let html = if error.is_some() {
            "<html><body><h3>Authentication failed. You may close this window.</h3></body></html>"
        } else {
            "<html><body><h3>Authentication complete. You may close this window.</h3></body></html>"
        };
        let http_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        let _ = socket.write_all(http_resp.as_bytes()).await;

        if let Some(err) = error {
            return Err(format!("OAuth2 PKCE authorization error: {err}"));
        }
        if state.as_deref() != Some(expected_state) {
            return Err("OAuth2 PKCE state mismatch".to_string());
        }
        code.ok_or_else(|| "OAuth2 PKCE callback missing code parameter".to_string())
    };

    tokio::time::timeout(Duration::from_secs(120), accept_fut)
        .await
        .map_err(|_| "OAuth2 PKCE timed out after 120 seconds waiting for browser callback".to_string())?
}

async fn fetch_az_cli_token(scope: &str) -> Result<String, String> {
    let output = tokio::process::Command::new("az")
        .args([
            "account",
            "get-access-token",
            "--scope",
            scope,
            "--query",
            "accessToken",
            "-o",
            "tsv",
        ])
        .output()
        .await
        .map_err(|e| format!("Failed to run Azure CLI (`az`): {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("`az account get-access-token` failed: {stderr}"));
    }

    let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if token.is_empty() {
        return Err("`az account get-access-token` returned an empty token".to_string());
    }
    Ok(token)
}
