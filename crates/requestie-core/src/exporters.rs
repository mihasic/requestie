use std::collections::BTreeMap;

use crate::codegen::{generate_code, CodegenLang};
use crate::models::WorkspaceSnapshot;

/// Exports all (or folder-filtered) workspace requests and non-secret env variables to `.http` REST Client format.
pub fn export_http_file(snap: &WorkspaceSnapshot, folder_filter: Option<&str>) -> String {
    let mut blocks = Vec::new();

    if let Some(active_env) = snap
        .environments
        .iter()
        .find(|e| e.name == snap.active_environment)
    {
        let mut env_lines = Vec::new();
        for (k, v) in &active_env.variables {
            if !active_env.secret_keys.contains(k) {
                env_lines.push(format!("@{k} = {v}"));
            }
        }
        if !env_lines.is_empty() {
            blocks.push(env_lines.join("\n"));
        }
    }

    let filter = folder_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let empty_vars = BTreeMap::new();
    for req in &snap.saved_requests {
        if let Some(ref f) = filter {
            let folder_lower = req.folder.to_ascii_lowercase();
            let prefix = format!("{f}/");
            if folder_lower != *f && !folder_lower.starts_with(&prefix) {
                continue;
            }
        }
        blocks.push(generate_code(
            req,
            &empty_vars,
            &snap.default_auth,
            CodegenLang::HttpFile,
        ));
    }

    if blocks.is_empty() {
        String::new()
    } else {
        format!("{}\n", blocks.join("\n\n"))
    }
}
