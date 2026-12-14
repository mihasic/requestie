use jiff::Timestamp;
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::models::KeyValueRow;

/// Interpolates `{{var}}` placeholders using `vars` and built-in dynamic tokens.
pub fn interpolate(input: &str, vars: &BTreeMap<String, String>) -> String {
    if !input.contains("{{") {
        return input.to_string();
    }

    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        if let Some(end) = after_open.find("}}") {
            let key = after_open[..end].trim();
            if let Some(val) = resolve_token(key, vars) {
                out.push_str(&val);
            } else {
                out.push_str("{{");
                out.push_str(&after_open[..end]);
                out.push_str("}}");
            }
            rest = &after_open[end + 2..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }

    out.push_str(rest);
    out
}

pub(crate) fn format_utc_rfc3339_secs(ts: Timestamp) -> String {
    Timestamp::from_second(ts.as_second())
        .unwrap_or(ts)
        .to_string()
}

fn resolve_token(key: &str, vars: &BTreeMap<String, String>) -> Option<String> {
    match key {
        "$uuid" => Some(Uuid::new_v4().to_string()),
        "$timestamp" => Some(Timestamp::now().as_second().to_string()),
        "$isoTimestamp" => Some(format_utc_rfc3339_secs(Timestamp::now())),
        "$randomInt" => {
            let bytes = Uuid::new_v4();
            let b = bytes.as_bytes();
            let raw = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            let val = 1000 + (raw % 999_000);
            Some(val.to_string())
        }
        "$randomString" => Some(random_alnum(8)),
        "$randomEmail" => Some(format!("user_{}@example.com", random_alnum(6).to_ascii_lowercase())),
        _ => {
            if let Some(env_var) = key.strip_prefix("$env.") {
                if !env_var.is_empty() {
                    return Some(std::env::var(env_var).unwrap_or_default());
                }
            }
            vars.get(key).cloned()
        }
    }
}

fn random_alnum(len: usize) -> String {
    const CHARSET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut out = String::with_capacity(len);
    while out.len() < len {
        let id = Uuid::new_v4();
        for &b in id.as_bytes() {
            if out.len() >= len {
                break;
            }
            out.push(CHARSET[(b as usize) % CHARSET.len()] as char);
        }
    }
    out
}

/// Substitutes `{param}` and `:param` path placeholders from enabled `path_params`.
pub fn substitute_path_params(
    url: &str,
    path_params: &[KeyValueRow],
    vars: &BTreeMap<String, String>,
) -> String {
    let mut result = interpolate(url, vars);

    for row in path_params.iter().filter(|r| r.enabled && !r.key.trim().is_empty()) {
        let key = row.key.trim();
        let val = interpolate(&row.value, vars);

        // Replace `{param}` anywhere in the URL.
        let brace_pat = format!("{{{key}}}");
        if result.contains(&brace_pat) {
            result = result.replace(&brace_pat, &val);
        }

        // Replace `:param` only when bounded as a path segment to avoid touching `:8080` or `https://`.
        result = replace_colon_param(&result, key, &val);
    }

    result
}

fn replace_colon_param(url: &str, key: &str, value: &str) -> String {
    let needle = format!(":{key}");
    let mut out = String::with_capacity(url.len());
    let mut i = 0;
    let bytes = url.as_bytes();

    while i < url.len() {
        if url[i..].starts_with(&needle) {
            let prev_ok = i == 0 || bytes[i - 1] == b'/';
            let after_idx = i + needle.len();
            let next_ok = after_idx == url.len()
                || matches!(bytes[after_idx], b'/' | b'?' | b'#');
            if prev_ok && next_ok {
                out.push_str(value);
                i = after_idx;
                continue;
            }
        }
        let ch = url[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_vars_and_builtins() {
        let mut vars = BTreeMap::new();
        vars.insert("host".into(), "https://api.example.com".into());
        vars.insert("id".into(), "42".into());

        let rendered = interpolate("{{host}}/items/{{id}}?req={{$uuid}}&t={{$timestamp}}&iso={{$isoTimestamp}}&r={{$randomInt}}&miss={{unknown}}", &vars);
        assert!(rendered.starts_with("https://api.example.com/items/42?req="));
        assert!(rendered.ends_with("&miss={{unknown}}"));
        assert!(!rendered.contains("{{$uuid}}"));
        assert!(!rendered.contains("{{$timestamp}}"));
        assert!(!rendered.contains("{{$isoTimestamp}}"));
        assert!(!rendered.contains("{{$randomInt}}"));

        let iso = interpolate("{{$isoTimestamp}}", &vars);
        assert_eq!(iso.len(), 20);
        assert!(iso.ends_with('Z'));
        assert_eq!(&iso[4..5], "-");
        assert_eq!(&iso[10..11], "T");
    }

    #[test]
    fn substitutes_brace_and_colon_path_params() {
        let mut vars = BTreeMap::new();
        vars.insert("owner".into(), "acme".into());

        let params = vec![
            KeyValueRow {
                key: "dataOwner".into(),
                value: "{{owner}}".into(),
                enabled: true,
                description: None,
            },
            KeyValueRow {
                key: "deviceId".into(),
                value: "dev-9".into(),
                enabled: true,
                description: None,
            },
        ];

        let url = substitute_path_params(
            "https://localhost:8443/v2/{dataOwner}/devices/:deviceId/status",
            &params,
            &vars,
        );
        assert_eq!(url, "https://localhost:8443/v2/acme/devices/dev-9/status");
    }
}
