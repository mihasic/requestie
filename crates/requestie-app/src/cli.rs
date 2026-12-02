use clap::{Parser, Subcommand};
use std::collections::BTreeMap;
use std::fs;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "requestie", about = "Local-first OpenAPI & HTTP workspace desktop + CLI")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Lists loaded OpenAPI specs and their operations.
    Spec { workspace_dir: String },
    /// Lists environments and saved requests in the workspace.
    List { workspace_dir: String },
    /// Executes a saved request (by id or name) or an OpenAPI operationKey.
    Run {
        workspace_dir: String,
        target: String,
        #[arg(long)]
        env: Option<String>,
    },
    /// Runs all saved requests (or a specific folder) sequentially with variable chaining.
    RunAll {
        workspace_dir: String,
        #[arg(long)]
        folder: Option<String>,
        #[arg(long)]
        env: Option<String>,
        #[arg(long)]
        fail_fast: bool,
        #[arg(long)]
        json: bool,
    },
    /// Generates a runnable code snippet for a saved request or OpenAPI operation.
    Codegen {
        workspace_dir: String,
        target: String,
        #[arg(long, default_value = "curl")]
        lang: String,
        #[arg(long)]
        env: Option<String>,
    },
    /// Imports a curl command as a saved request in the workspace.
    ImportCurl {
        workspace_dir: String,
        curl_command: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Exports workspace requests and non-secret env variables as a `.http` file.
    ExportHttp {
        workspace_dir: String,
        #[arg(long)]
        folder: Option<String>,
        #[arg(long)]
        output: Option<String>,
    },
    /// Imports a Bruno collection directory into the workspace.
    ImportBruno {
        workspace_dir: String,
        bruno_dir: String,
    },
    /// Imports a Postman v2.1 collection JSON (and optional environment JSON).
    ImportPostman {
        workspace_dir: String,
        collection_path: String,
        #[arg(long = "env-file")]
        env_file: Option<String>,
    },
}

pub fn run_from_args() -> ExitCode {
    let cli = Cli::parse();
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("Error starting Tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    match rt.block_on(run_cli(cli)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn find_request_target(
    snap: &requestie_core::WorkspaceSnapshot,
    target: &str,
) -> Result<requestie_core::HttpRequestSpec, String> {
    snap.saved_requests
        .iter()
        .find(|r| r.id == target || r.name.eq_ignore_ascii_case(target))
        .cloned()
        .or_else(|| {
            snap.loaded_specs.iter().find_map(|s| {
                s.operations
                    .iter()
                    .find(|op| op.operation_key.eq_ignore_ascii_case(target))
                    .map(|op| op.default_request.clone())
            })
        })
        .ok_or_else(|| format!("Request or OpenAPI operation '{target}' not found in workspace"))
}

fn resolve_env_vars(
    snap: &requestie_core::WorkspaceSnapshot,
    env_name: Option<&str>,
) -> BTreeMap<String, String> {
    let target_env = env_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&snap.active_environment);
    snap.environments
        .iter()
        .find(|e| e.name == target_env)
        .map(|e| e.variables.clone())
        .unwrap_or_default()
}

async fn run_cli(cli: Cli) -> Result<bool, String> {
    match cli.command {
        Commands::Spec { workspace_dir } => {
            let snap = requestie_core::load_workspace(Some(workspace_dir)).await?;
            if snap.loaded_specs.is_empty() {
                println!("No OpenAPI specs configured in {}", snap.name);
            }
            for spec in &snap.loaded_specs {
                println!(
                    "Spec [{}] {} v{} ({})",
                    spec.source.id, spec.title, spec.version, spec.source.location
                );
                if let Some(err) = &spec.load_error {
                    println!("  ERROR: {err}");
                }
                for op in &spec.operations {
                    let tags = if op.tags.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", op.tags.join(", "))
                    };
                    let summary = op.summary.as_deref().unwrap_or("");
                    println!("  - {}{}  {}", op.operation_key, tags, summary);
                }
            }
            Ok(true)
        }
        Commands::List { workspace_dir } => {
            let snap = requestie_core::load_workspace(Some(workspace_dir)).await?;
            println!(
                "Workspace: {} (active env: {})",
                snap.name, snap.active_environment
            );
            println!("Environments ({}):", snap.environments.len());
            for env in &snap.environments {
                let marker = if env.name == snap.active_environment {
                    "*"
                } else {
                    " "
                };
                println!(
                    "  {marker} {} ({} vars, {} secrets)",
                    env.name,
                    env.variables.len(),
                    env.secret_keys.len()
                );
            }
            println!("Saved requests ({}):", snap.saved_requests.len());
            for req in &snap.saved_requests {
                println!(
                    "  - [{}] {} ({}) {} {}",
                    req.id, req.name, req.folder, req.method, req.url
                );
            }
            Ok(true)
        }
        Commands::Run {
            workspace_dir,
            target,
            env,
        } => {
            let snap = requestie_core::load_workspace(Some(workspace_dir.clone())).await?;
            let req = find_request_target(&snap, &target)?;

            let resp = requestie_core::execute_request(workspace_dir, req, env).await?;
            println!(
                "{} {} ({} ms, {} bytes) -> {}",
                resp.status, resp.status_text, resp.elapsed_ms, resp.size_bytes, resp.resolved_url
            );
            if !resp.extracted_vars.is_empty() {
                println!("Extracted:");
                for (k, v) in &resp.extracted_vars {
                    println!("  {k} = {v}");
                }
            }
            if !resp.assertions.is_empty() {
                println!("Assertions:");
                for a in &resp.assertions {
                    let badge = if a.passed { "PASS" } else { "FAIL" };
                    println!("  [{badge}] {}", a.message);
                }
            }
            if !resp.body.is_empty() {
                println!("{}", resp.body);
            }
            Ok(resp.assertions.iter().all(|a| a.passed))
        }
        Commands::RunAll {
            workspace_dir,
            folder,
            env,
            fail_fast,
            json,
        } => {
            let report = requestie_core::run_collection(workspace_dir, folder, env, fail_fast).await?;
            if json {
                let text = serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("Failed to serialize report: {e}"))?;
                println!("{text}");
            } else {
                println!(
                    "Collection '{}' (env: {}): {}/{} passed, {} failed ({} ms)",
                    report.workspace_name,
                    report.environment,
                    report.passed_requests,
                    report.total_requests,
                    report.failed_requests,
                    report.total_elapsed_ms
                );
                for step in &report.steps {
                    match &step.response {
                        Ok(resp) => {
                            let badge = if resp.ok { "PASS" } else { "FAIL" };
                            println!(
                                "  [{badge}] {} {} -> {} ({} ms)",
                                step.method, step.request_name, resp.status, resp.elapsed_ms
                            );
                            for a in &resp.assertions {
                                if !a.passed {
                                    println!("         FAIL assertion: {}", a.message);
                                }
                            }
                        }
                        Err(err) => {
                            println!("  [ERR ] {} {} -> {err}", step.method, step.request_name);
                        }
                    }
                }
            }
            Ok(report.failed_requests == 0)
        }
        Commands::Codegen {
            workspace_dir,
            target,
            lang,
            env,
        } => {
            let parsed_lang = requestie_core::CodegenLang::parse(&lang)?;
            let snap = requestie_core::load_workspace(Some(workspace_dir)).await?;
            let req = find_request_target(&snap, &target)?;
            let vars = resolve_env_vars(&snap, env.as_deref());
            let snippet =
                requestie_core::generate_code(&req, &vars, &snap.default_auth, parsed_lang);
            println!("{snippet}");
            Ok(true)
        }
        Commands::ImportCurl {
            workspace_dir,
            curl_command,
            name,
        } => {
            let (snap, req) =
                requestie_core::import_curl_request(workspace_dir, curl_command, name).await?;
            println!(
                "Imported curl request '{}' [{}] ({} {}) into '{}' ({} saved requests)",
                req.name,
                req.id,
                req.method,
                req.url,
                snap.name,
                snap.saved_requests.len()
            );
            Ok(true)
        }
        Commands::ExportHttp {
            workspace_dir,
            folder,
            output,
        } => {
            let snap = requestie_core::load_workspace(Some(workspace_dir)).await?;
            let content = requestie_core::export_http_file(&snap, folder.as_deref());
            if let Some(out_path) = output {
                fs::write(&out_path, &content)
                    .map_err(|e| format!("Failed to write {out_path}: {e}"))?;
                println!("Exported HTTP file to {out_path}");
            } else {
                print!("{content}");
            }
            Ok(true)
        }
        Commands::ImportBruno {
            workspace_dir,
            bruno_dir,
        } => {
            let snap = requestie_core::import_bruno_collection(workspace_dir, bruno_dir).await?;
            println!(
                "Imported Bruno collection into '{}' ({} requests, {} environments)",
                snap.name,
                snap.saved_requests.len(),
                snap.environments.len()
            );
            Ok(true)
        }
        Commands::ImportPostman {
            workspace_dir,
            collection_path,
            env_file,
        } => {
            let snap =
                requestie_core::import_postman_collection(workspace_dir, collection_path, env_file)
                    .await?;
            println!(
                "Imported Postman collection into '{}' ({} requests, {} environments)",
                snap.name,
                snap.saved_requests.len(),
                snap.environments.len()
            );
            Ok(true)
        }
    }
}
