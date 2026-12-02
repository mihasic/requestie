use serde::{Deserialize, Serialize};
use std::time::Instant;

use crate::models::ExecutionResponse;
use crate::workspace::{execute_request, load_workspace};

/// Execution result of a single request within a collection run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StepRunResult {
    pub request_id: String,
    pub request_name: String,
    pub folder: String,
    pub method: String,
    pub response: Result<ExecutionResponse, String>,
}

/// Aggregated report for a sequential collection or folder batch run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CollectionRunReport {
    pub workspace_name: String,
    pub environment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_filter: Option<String>,
    pub total_requests: usize,
    pub passed_requests: usize,
    pub failed_requests: usize,
    pub total_elapsed_ms: u64,
    pub steps: Vec<StepRunResult>,
}

/// Executes matching saved requests sequentially, persisting extracted variables between steps.
pub async fn run_collection(
    root_dir: String,
    folder_filter: Option<String>,
    env_name: Option<String>,
    fail_fast: bool,
) -> Result<CollectionRunReport, String> {
    let snap = load_workspace(Some(root_dir.clone())).await?;
    let target_env = env_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| snap.active_environment.clone());

    let clean_filter = folder_filter
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let matching: Vec<_> = snap
        .saved_requests
        .into_iter()
        .filter(|req| match &clean_filter {
            Some(f) => {
                let req_folder = req.folder.to_ascii_lowercase();
                let filter_lower = f.to_ascii_lowercase();
                req_folder == filter_lower || req_folder.starts_with(&format!("{filter_lower}/"))
            }
            None => true,
        })
        .collect();

    let started = Instant::now();
    let mut steps = Vec::with_capacity(matching.len());
    let mut passed_requests = 0usize;
    let mut failed_requests = 0usize;

    for req in matching {
        let res = execute_request(root_dir.clone(), req.clone(), Some(target_env.clone())).await;
        let step_passed = match &res {
            Ok(resp) => resp.ok,
            Err(_) => false,
        };
        if step_passed {
            passed_requests += 1;
        } else {
            failed_requests += 1;
        }

        steps.push(StepRunResult {
            request_id: req.id,
            request_name: req.name,
            folder: req.folder,
            method: req.method,
            response: res,
        });

        if fail_fast && !step_passed {
            break;
        }
    }

    Ok(CollectionRunReport {
        workspace_name: snap.name,
        environment: target_env,
        folder_filter: clean_filter,
        total_requests: steps.len(),
        passed_requests,
        failed_requests,
        total_elapsed_ms: started.elapsed().as_millis() as u64,
        steps,
    })
}
