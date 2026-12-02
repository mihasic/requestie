use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::importers;
use crate::models::{
    AuthConfig, EnvironmentData, ExecutionResponse, HttpRequestSpec, LoadedOpenApiSpec,
    OpenApiSource, WorkspaceManifest, WorkspaceSnapshot,
};
use crate::openapi;
use crate::runner;

type SecretsMap = BTreeMap<String, BTreeMap<String, String>>;

const MANIFEST_FILE: &str = "requestie.json";
const SECRETS_FILE: &str = ".secrets.json";
const ENVS_DIR: &str = "environments";
const REQUESTS_DIR: &str = "requests";

pub(crate) fn resolve_root(path: Option<String>) -> PathBuf {
    match path {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p),
        _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    }
}

pub(crate) fn ensure_workspace_initialized(root: &Path) -> Result<WorkspaceManifest, String> {
    fs::create_dir_all(root).map_err(|e| format!("Failed to create workspace dir: {e}"))?;
    fs::create_dir_all(root.join(ENVS_DIR))
        .map_err(|e| format!("Failed to create environments dir: {e}"))?;
    fs::create_dir_all(root.join(REQUESTS_DIR))
        .map_err(|e| format!("Failed to create requests dir: {e}"))?;

    let manifest_path = root.join(MANIFEST_FILE);
    if manifest_path.exists() {
        let raw = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("Failed to read {MANIFEST_FILE}: {e}"))?;
        serde_json::from_str(&raw).map_err(|e| format!("Invalid {MANIFEST_FILE}: {e}"))
    } else {
        let default_name = root
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Requestie Workspace")
            .to_string();
        let manifest = WorkspaceManifest {
            name: default_name,
            active_environment: "local".to_string(),
            accept_invalid_certs: false,
            default_auth: AuthConfig::None,
            spec_sources: Vec::new(),
        };
        write_manifest(root, &manifest)?;

        let default_env_path = root.join(ENVS_DIR).join("local.json");
        if !default_env_path.exists() {
            let env = EnvironmentData {
                name: "local".to_string(),
                variables: BTreeMap::new(),
                secret_keys: Vec::new(),
            };
            let json = serde_json::to_string_pretty(&env)
                .map_err(|e| format!("Failed to serialize default environment: {e}"))?;
            fs::write(&default_env_path, json)
                .map_err(|e| format!("Failed to write default environment: {e}"))?;
        }
        Ok(manifest)
    }
}

pub(crate) fn write_manifest(root: &Path, manifest: &WorkspaceManifest) -> Result<(), String> {
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("Failed to serialize {MANIFEST_FILE}: {e}"))?;
    fs::write(root.join(MANIFEST_FILE), json)
        .map_err(|e| format!("Failed to write {MANIFEST_FILE}: {e}"))
}

fn read_secrets(root: &Path) -> Result<SecretsMap, String> {
    let path = root.join(SECRETS_FILE);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("Failed to read {SECRETS_FILE}: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    serde_json::from_str(&raw).map_err(|e| format!("Invalid {SECRETS_FILE}: {e}"))
}

fn write_secrets(root: &Path, secrets: &SecretsMap) -> Result<(), String> {
    let path = root.join(SECRETS_FILE);
    if secrets.is_empty() && !path.exists() {
        return Ok(());
    }
    let json = serde_json::to_string_pretty(secrets)
        .map_err(|e| format!("Failed to serialize {SECRETS_FILE}: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Failed to write {SECRETS_FILE}: {e}"))
}

pub(crate) fn load_environments(root: &Path) -> Result<Vec<EnvironmentData>, String> {
    let env_dir = root.join(ENVS_DIR);
    if !env_dir.exists() {
        return Ok(Vec::new());
    }
    let secrets = read_secrets(root)?;
    let mut envs = Vec::new();

    let entries = fs::read_dir(&env_dir).map_err(|e| format!("Failed to read environments dir: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to read dir entry: {e}"))?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        let mut env: EnvironmentData = serde_json::from_str(&raw)
            .map_err(|e| format!("Invalid environment file {}: {e}", path.display()))?;

        if let Some(env_secrets) = secrets.get(&env.name) {
            for (k, v) in env_secrets {
                env.variables.insert(k.clone(), v.clone());
                if !env.secret_keys.contains(k) {
                    env.secret_keys.push(k.clone());
                }
            }
        }
        envs.push(env);
    }

    envs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(envs)
}

pub(crate) fn persist_environment(root: &Path, env: &EnvironmentData) -> Result<(), String> {
    fs::create_dir_all(root.join(ENVS_DIR))
        .map_err(|e| format!("Failed to create environments dir: {e}"))?;

    let mut secrets = read_secrets(root)?;
    let env_secrets = secrets.entry(env.name.clone()).or_default();

    // Remove stale secret entries no longer marked as secretKeys.
    env_secrets.retain(|k, _| env.secret_keys.contains(k));

    let mut sanitized_vars = env.variables.clone();
    for key in &env.secret_keys {
        let val = sanitized_vars.get(key).cloned().unwrap_or_default();
        env_secrets.insert(key.clone(), val);
        sanitized_vars.insert(key.clone(), String::new());
    }

    if env_secrets.is_empty() {
        secrets.remove(&env.name);
    }
    write_secrets(root, &secrets)?;

    let sanitized_env = EnvironmentData {
        name: env.name.clone(),
        variables: sanitized_vars,
        secret_keys: env.secret_keys.clone(),
    };
    let file_name = format!("{}.json", sanitize_filename(&env.name));
    let json = serde_json::to_string_pretty(&sanitized_env)
        .map_err(|e| format!("Failed to serialize environment: {e}"))?;
    fs::write(root.join(ENVS_DIR).join(file_name), json)
        .map_err(|e| format!("Failed to write environment file: {e}"))
}

fn collect_request_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let entries = fs::read_dir(dir).map_err(|e| format!("Failed to read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Dir entry error: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_request_files(&path, out)?;
        } else if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.ends_with(".req.json"))
        {
            out.push(path);
        }
    }
    Ok(())
}

fn load_saved_requests_with_paths(root: &Path) -> Result<Vec<(PathBuf, HttpRequestSpec)>, String> {
    let mut files = Vec::new();
    collect_request_files(&root.join(REQUESTS_DIR), &mut files)?;
    files.sort();

    let mut items = Vec::with_capacity(files.len());
    for path in files {
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        let req: HttpRequestSpec = serde_json::from_str(&raw)
            .map_err(|e| format!("Invalid request file {}: {e}", path.display()))?;
        items.push((path, req));
    }
    items.sort_by(|a, b| {
        (&a.1.folder, &a.1.name, &a.1.id).cmp(&(&b.1.folder, &b.1.name, &b.1.id))
    });
    Ok(items)
}

pub(crate) fn persist_request(root: &Path, request: &HttpRequestSpec) -> Result<(), String> {
    let existing = load_saved_requests_with_paths(root)?;
    let old_path = existing
        .iter()
        .find(|(_, r)| r.id == request.id)
        .map(|(p, _)| p.clone());

    let mut target_dir = root.join(REQUESTS_DIR);
    for seg in request.folder.split('/').filter(|s| !s.trim().is_empty()) {
        target_dir = target_dir.join(sanitize_filename(seg));
    }
    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("Failed to create request folder: {e}"))?;

    let base = sanitize_filename(if request.name.trim().is_empty() {
        &request.id
    } else {
        &request.name
    });
    let mut target_path = target_dir.join(format!("{base}.req.json"));
    if target_path.exists() && old_path.as_ref() != Some(&target_path) {
        let id_suffix = sanitize_filename(&request.id);
        target_path = target_dir.join(format!("{base}-{id_suffix}.req.json"));
    }

    if let Some(old) = old_path {
        if old != target_path && old.exists() {
            let _ = fs::remove_file(old);
        }
    }

    let json = serde_json::to_string_pretty(request)
        .map_err(|e| format!("Failed to serialize request: {e}"))?;
    fs::write(&target_path, json)
        .map_err(|e| format!("Failed to write {}: {e}", target_path.display()))
}

pub(crate) fn sanitize_filename(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed
    }
}

async fn build_snapshot(root: &Path, manifest: WorkspaceManifest) -> Result<WorkspaceSnapshot, String> {
    let environments = load_environments(root)?;
    let saved_requests = load_saved_requests_with_paths(root)?
        .into_iter()
        .map(|(_, req)| req)
        .collect();

    let mut loaded_specs: Vec<LoadedOpenApiSpec> = Vec::with_capacity(manifest.spec_sources.len());
    for source in &manifest.spec_sources {
        loaded_specs.push(openapi::load_spec(root, source, manifest.accept_invalid_certs).await);
    }

    Ok(WorkspaceSnapshot {
        root_dir: root.to_string_lossy().to_string(),
        name: manifest.name,
        active_environment: manifest.active_environment,
        accept_invalid_certs: manifest.accept_invalid_certs,
        default_auth: manifest.default_auth,
        spec_sources: manifest.spec_sources,
        loaded_specs,
        environments,
        saved_requests,
    })
}

/// 1. Loads (or initializes) a Requestie workspace directory.
pub async fn load_workspace(path: Option<String>) -> Result<WorkspaceSnapshot, String> {
    let root = resolve_root(path);
    let manifest = ensure_workspace_initialized(&root)?;
    build_snapshot(&root, manifest).await
}

/// 2. Updates workspace settings (`activeEnvironment`, `acceptInvalidCerts`, `defaultAuth`).
pub async fn save_workspace_settings(
    root_dir: String,
    active_environment: String,
    accept_invalid_certs: bool,
    default_auth: AuthConfig,
) -> Result<WorkspaceSnapshot, String> {
    let root = PathBuf::from(&root_dir);
    let mut manifest = ensure_workspace_initialized(&root)?;
    manifest.active_environment = active_environment;
    manifest.accept_invalid_certs = accept_invalid_certs;
    manifest.default_auth = default_auth;
    write_manifest(&root, &manifest)?;
    build_snapshot(&root, manifest).await
}

/// 3. Saves an environment, storing `secretKeys` values only in `.secrets.json`.
pub async fn save_environment(
    root_dir: String,
    env: EnvironmentData,
) -> Result<WorkspaceSnapshot, String> {
    let root = PathBuf::from(&root_dir);
    let manifest = ensure_workspace_initialized(&root)?;
    persist_environment(&root, &env)?;
    build_snapshot(&root, manifest).await
}

/// 4. Adds an OpenAPI specification source to the workspace manifest.
pub async fn add_openapi_spec(
    root_dir: String,
    name: String,
    location: String,
) -> Result<WorkspaceSnapshot, String> {
    let root = PathBuf::from(&root_dir);
    let mut manifest = ensure_workspace_initialized(&root)?;
    let base_id = sanitize_filename(&name);
    let id = if manifest.spec_sources.iter().any(|s| s.id == base_id) {
        format!("{base_id}-{}", manifest.spec_sources.len() + 1)
    } else {
        base_id
    };

    manifest.spec_sources.push(OpenApiSource {
        id,
        name,
        location,
        default_base_url: None,
    });
    write_manifest(&root, &manifest)?;
    build_snapshot(&root, manifest).await
}

/// 5. Reloads all OpenAPI specs from disk / remote URLs.
pub async fn reload_openapi_specs(root_dir: String) -> Result<WorkspaceSnapshot, String> {
    load_workspace(Some(root_dir)).await
}

/// 6. Saves (creates or updates) a `.req.json` request in the workspace.
pub async fn save_request(
    root_dir: String,
    request: HttpRequestSpec,
) -> Result<WorkspaceSnapshot, String> {
    let root = PathBuf::from(&root_dir);
    let manifest = ensure_workspace_initialized(&root)?;
    persist_request(&root, &request)?;
    build_snapshot(&root, manifest).await
}

/// 7. Deletes a saved `.req.json` request by `id`.
pub async fn delete_request(
    root_dir: String,
    request_id: String,
) -> Result<WorkspaceSnapshot, String> {
    let root = PathBuf::from(&root_dir);
    let manifest = ensure_workspace_initialized(&root)?;
    let existing = load_saved_requests_with_paths(&root)?;
    if let Some((path, _)) = existing.into_iter().find(|(_, r)| r.id == request_id) {
        fs::remove_file(&path)
            .map_err(|e| format!("Failed to delete {}: {e}", path.display()))?;
    }
    build_snapshot(&root, manifest).await
}

/// 8. Executes an HTTP request against the active (or specified) environment and persists extracted variables.
pub async fn execute_request(
    root_dir: String,
    request: HttpRequestSpec,
    env_name: Option<String>,
) -> Result<ExecutionResponse, String> {
    let root = PathBuf::from(&root_dir);
    let manifest = ensure_workspace_initialized(&root)?;
    let envs = load_environments(&root)?;

    let target_env_name = env_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| manifest.active_environment.clone());

    let mut active_env = envs.into_iter().find(|e| e.name == target_env_name);
    let response = runner::execute_http_request(&manifest, active_env.as_ref(), &request).await?;

    if !response.extracted_vars.is_empty() {
        let mut env = active_env.take().unwrap_or_else(|| EnvironmentData {
            name: target_env_name.clone(),
            variables: BTreeMap::new(),
            secret_keys: Vec::new(),
        });
        for (k, v) in &response.extracted_vars {
            env.variables.insert(k.clone(), v.clone());
        }
        persist_environment(&root, &env)?;
        active_env = Some(env);
    }

    let _ = crate::history::record_history_entry(
        &root,
        &target_env_name,
        active_env.as_ref(),
        &request,
        &response,
    );

    Ok(response)
}

/// 9. Imports a Bruno collection directory into the workspace.
pub async fn import_bruno_collection(
    root_dir: String,
    bruno_dir: String,
) -> Result<WorkspaceSnapshot, String> {
    let root = PathBuf::from(&root_dir);
    let mut manifest = ensure_workspace_initialized(&root)?;
    importers::import_bruno(&root, Path::new(&bruno_dir), &mut manifest)?;
    write_manifest(&root, &manifest)?;
    build_snapshot(&root, manifest).await
}

/// 10. Imports a Postman v2.1 collection (and optional environment JSON) into the workspace.
pub async fn import_postman_collection(
    root_dir: String,
    collection_path: String,
    environment_path: Option<String>,
) -> Result<WorkspaceSnapshot, String> {
    let root = PathBuf::from(&root_dir);
    let mut manifest = ensure_workspace_initialized(&root)?;
    importers::import_postman(
        &root,
        Path::new(&collection_path),
        environment_path.as_deref().map(Path::new),
        &mut manifest,
    )?;
    write_manifest(&root, &manifest)?;
    build_snapshot(&root, manifest).await
}
