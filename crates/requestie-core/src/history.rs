use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};
use std::fs;
use std::path::Path;
use uuid::Uuid;

use crate::interp::format_utc_rfc3339_secs;
use crate::models::{AuthConfig, EnvironmentData, ExecutionResponse, HttpRequestSpec, KeyValueRow};

const HISTORY_FILE: &str = ".history.json";
const MAX_HISTORY_ENTRIES: usize = 50;

/// A persisted request/response execution record stored locally in `<root_dir>/.history.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub timestamp_utc: String,
    pub environment: String,
    pub request: HttpRequestSpec,
    pub response: ExecutionResponse,
}

/// Classification of a line in a line-by-line diff.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    Same,
    Added,
    Removed,
}

/// A single line in a line-by-line text diff.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

/// Computes a line-by-line diff between `old_text` and `new_text`.
pub fn diff_texts(old_text: &str, new_text: &str) -> Vec<DiffLine> {
    let diff = TextDiff::from_lines(old_text, new_text);
    diff.iter_all_changes()
        .map(|change| {
            let kind = match change.tag() {
                ChangeTag::Equal => DiffKind::Same,
                ChangeTag::Insert => DiffKind::Added,
                ChangeTag::Delete => DiffKind::Removed,
            };
            let text = change
                .value()
                .trim_end_matches(&['\r', '\n'][..])
                .to_string();
            DiffLine { kind, text }
        })
        .collect()
}

/// Loads local execution history from `<root_dir>/.history.json` (newest first).
pub fn load_history(root_dir: &str) -> Vec<HistoryEntry> {
    let path = Path::new(root_dir).join(HISTORY_FILE);
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    if raw.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Clears local execution history by removing `<root_dir>/.history.json` if present.
pub fn clear_history(root_dir: &str) -> Result<(), String> {
    let path = Path::new(root_dir).join(HISTORY_FILE);
    if path.exists() {
        fs::remove_file(&path)
            .map_err(|e| format!("Failed to remove {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Records an HTTP execution in `<root_dir>/.history.json` (keeping up to 50 recent entries)
/// with active environment secret values redacted from stored headers and auth fields.
pub(crate) fn record_history_entry(
    root: &Path,
    env_name: &str,
    active_env: Option<&EnvironmentData>,
    request: &HttpRequestSpec,
    response: &ExecutionResponse,
) -> Result<(), String> {
    let secret_values = collect_secret_values(active_env);

    let mut sanitized_req = request.clone();
    redact_headers(&mut sanitized_req.headers, &secret_values);
    redact_auth(&mut sanitized_req.auth, &secret_values);

    let mut sanitized_resp = response.clone();
    redact_headers(&mut sanitized_resp.headers, &secret_values);

    let entry = HistoryEntry {
        id: Uuid::new_v4().to_string(),
        timestamp_utc: format_utc_rfc3339_secs(Timestamp::now()),
        environment: env_name.to_string(),
        request: sanitized_req,
        response: sanitized_resp,
    };

    let root_str = root.to_string_lossy();
    let mut entries = load_history(&root_str);
    entries.insert(0, entry);
    entries.truncate(MAX_HISTORY_ENTRIES);

    let path = root.join(HISTORY_FILE);
    let json = serde_json::to_string_pretty(&entries)
        .map_err(|e| format!("Failed to serialize {HISTORY_FILE}: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

fn collect_secret_values(env: Option<&EnvironmentData>) -> Vec<String> {
    let Some(env) = env else {
        return Vec::new();
    };
    let mut values: Vec<String> = env
        .secret_keys
        .iter()
        .filter_map(|k| env.variables.get(k))
        .filter(|v| !v.is_empty())
        .cloned()
        .collect();
    // Sort longest first so longer secrets are redacted before substrings.
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    values.dedup();
    values
}

fn redact_string(input: &str, secrets: &[String]) -> String {
    let mut out = input.to_string();
    for sec in secrets {
        if out.contains(sec.as_str()) {
            out = out.replace(sec.as_str(), "[REDACTED]");
        }
    }
    out
}

fn redact_headers(headers: &mut [KeyValueRow], secrets: &[String]) {
    if secrets.is_empty() {
        return;
    }
    for row in headers {
        row.value = redact_string(&row.value, secrets);
    }
}

fn redact_auth(auth: &mut AuthConfig, secrets: &[String]) {
    if secrets.is_empty() {
        return;
    }
    match auth {
        AuthConfig::Bearer { token } => {
            *token = redact_string(token, secrets);
        }
        AuthConfig::Basic { username, password } => {
            *username = redact_string(username, secrets);
            *password = redact_string(password, secrets);
        }
        AuthConfig::ApiKey { value, .. } => {
            *value = redact_string(value, secrets);
        }
        AuthConfig::OAuth2ClientCredentials { client_secret, .. } => {
            *client_secret = redact_string(client_secret, secrets);
        }
        AuthConfig::Inherit
        | AuthConfig::None
        | AuthConfig::OAuth2Pkce { .. }
        | AuthConfig::AzCli { .. } => {}
    }
}
