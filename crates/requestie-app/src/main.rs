mod cli;
mod ui;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gpui_component::highlighter::LanguageRegistry;

/// Resolves the default workspace path when launched without an explicit directory.
pub fn resolve_default_workspace() -> String {
    let candidates = [
        PathBuf::from("./examples/demo-workspace"),
        PathBuf::from("../examples/demo-workspace"),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/demo-workspace"),
    ];
    for candidate in candidates {
        if candidate.exists() {
            return candidate
                .canonicalize()
                .unwrap_or(candidate)
                .to_string_lossy()
                .to_string();
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join("RequestieWorkspace")
        .to_string_lossy()
        .to_string()
}

fn run_smoke_test() -> Result<(), String> {
    let workspace_dir = resolve_default_workspace();
    let rt = tokio::runtime::Runtime::new()
        .map_err(|e| format!("failed to start tokio runtime: {e}"))?;
    let snap = rt.block_on(requestie_core::load_workspace(Some(workspace_dir.clone())))?;

    if snap.loaded_specs.is_empty() {
        return Err(format!("expected loaded_specs in {workspace_dir}, found 0"));
    }
    if snap.environments.is_empty() {
        return Err(format!("expected environments in {workspace_dir}, found 0"));
    }
    if snap.saved_requests.is_empty() {
        return Err(format!("expected saved_requests in {workspace_dir}, found 0"));
    }

    let has_json = LanguageRegistry::singleton()
        .languages()
        .iter()
        .any(|lang| lang.as_ref() == "json");
    if !has_json {
        return Err("Tree-sitter JSON grammar missing from LanguageRegistry".into());
    }

    let total_ops: usize = snap.loaded_specs.iter().map(|s| s.operations.len()).sum();
    println!(
        "smoke-test ok: workspace='{}' specs={} (ops={}) envs={} saved_requests={} tree-sitter-json=ready",
        snap.name,
        snap.loaded_specs.len(),
        total_ops,
        snap.environments.len(),
        snap.saved_requests.len(),
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args()
        .filter(|a| !a.starts_with("-psn_"))
        .collect();
    if args.iter().any(|a| a == "--smoke-test") {
        return match run_smoke_test() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("smoke-test failed: {err}");
                ExitCode::FAILURE
            }
        };
    }

    if args.len() == 1 {
        ui::launch(resolve_default_workspace());
        return ExitCode::SUCCESS;
    }

    if args.get(1).map(|s| s.as_str()) == Some("ui") {
        let dir = args
            .get(2)
            .cloned()
            .unwrap_or_else(resolve_default_workspace);
        ui::launch(dir);
        return ExitCode::SUCCESS;
    }

    cli::run_from_args()
}
