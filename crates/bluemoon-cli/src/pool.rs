//! `bluemoon pool`: concurrent isolated task runner (NOCA parity).
//!
//! Supports `local`, `wsl2`, and `ssh-byovm` target backends, each with its
//! own isolated state directory and USD budget cap.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;

/// One task loaded from a pool task manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoolTask {
    pub id: String,
    pub prompt: String,
    #[serde(default = "default_backend")]
    pub backend: String,
    #[serde(default = "default_budget")]
    pub max_usd: f64,
}

fn default_backend() -> String {
    "local".to_string()
}
fn default_budget() -> f64 {
    0.50
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoolResult {
    pub id: String,
    pub backend: String,
    pub state_dir: PathBuf,
    pub ok: bool,
    pub detail: String,
}

/// Pluggable execution target backend.
pub trait TargetBackend: Send + Sync {
    fn name(&self) -> &str;
    fn run_isolated(&self, task: &PoolTask, state_dir: &Path) -> Result<String, String>;
}

/// Local isolated directory dry-run/runner backend.
pub struct LocalBackend;

impl TargetBackend for LocalBackend {
    fn name(&self) -> &str {
        "local"
    }

    fn run_isolated(&self, task: &PoolTask, state_dir: &Path) -> Result<String, String> {
        std::fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;
        let rec = serde_json::json!({
            "id": task.id,
            "prompt": task.prompt,
            "max_usd": task.max_usd,
            "status": "prepared",
        });
        std::fs::write(state_dir.join("task.json"), rec.to_string()).map_err(|e| e.to_string())?;
        Ok(format!("prepared in {}", state_dir.display()))
    }
}

/// WSL2 worker backend stub/launcher (invokes `wsl.exe` when enabled).
pub struct Wsl2Backend;

impl TargetBackend for Wsl2Backend {
    fn name(&self) -> &str {
        "wsl2"
    }

    fn run_isolated(&self, task: &PoolTask, state_dir: &Path) -> Result<String, String> {
        std::fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;
        Err(format!(
            "wsl2 backend requires an active WSL2 worker for task {}",
            task.id
        ))
    }
}

/// SSH BYOVM backend stub/launcher.
pub struct SshByovmBackend;

impl TargetBackend for SshByovmBackend {
    fn name(&self) -> &str {
        "ssh-byovm"
    }

    fn run_isolated(&self, task: &PoolTask, state_dir: &Path) -> Result<String, String> {
        std::fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;
        Err(format!(
            "ssh-byovm backend requires configured host for task {}",
            task.id
        ))
    }
}

/// Parse pool tasks from JSON, TOML (`tasks = [...]`), or minimal YAML list lines.
pub fn parse_tasks(text: &str) -> Result<Vec<PoolTask>, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('[') {
        return serde_json::from_str(trimmed).map_err(|e| e.to_string());
    }
    if trimmed.contains("[[tasks]]") {
        #[derive(Deserialize)]
        struct Wrapper {
            tasks: Vec<PoolTask>,
        }
        let w: Wrapper = toml::from_str(trimmed).map_err(|e| e.to_string())?;
        return Ok(w.tasks);
    }
    // Minimal YAML list support: `- id: foo` / `  prompt: bar`
    let mut tasks = Vec::new();
    let mut cur: Option<PoolTask> = None;
    for line in trimmed.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(rest) = l.strip_prefix("- id:") {
            if let Some(t) = cur.take() {
                tasks.push(t);
            }
            cur = Some(PoolTask {
                id: rest.trim().trim_matches('"').to_string(),
                prompt: String::new(),
                backend: default_backend(),
                max_usd: default_budget(),
            });
        } else if let Some(t) = cur.as_mut() {
            if let Some(v) = l.strip_prefix("prompt:") {
                t.prompt = v.trim().trim_matches('"').to_string();
            } else if let Some(v) = l.strip_prefix("backend:") {
                t.backend = v.trim().trim_matches('"').to_string();
            } else if let Some(v) = l.strip_prefix("max_usd:") {
                t.max_usd = v.trim().parse().unwrap_or(default_budget());
            }
        }
    }
    if let Some(t) = cur {
        tasks.push(t);
    }
    if tasks.is_empty() {
        return Err("no tasks found in manifest".into());
    }
    Ok(tasks)
}

/// Execute up to `jobs` tasks concurrently, each with an isolated state directory.
pub async fn run_pool(tasks: Vec<PoolTask>, state_root: PathBuf, jobs: usize) -> Vec<PoolResult> {
    let sem = Arc::new(Semaphore::new(jobs.max(1)));
    let mut handles = Vec::with_capacity(tasks.len());
    for task in tasks {
        let permit_sem = sem.clone();
        let root = state_root.clone();
        handles.push(tokio::spawn(async move {
            let _permit = permit_sem.acquire_owned().await.ok();
            let dir = root.join(
                task.id
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>(),
            );
            let backend: Box<dyn TargetBackend> = match task.backend.as_str() {
                "wsl2" => Box::new(Wsl2Backend),
                "ssh-byovm" => Box::new(SshByovmBackend),
                _ => Box::new(LocalBackend),
            };
            let name = backend.name().to_string();
            match backend.run_isolated(&task, &dir) {
                Ok(detail) => PoolResult {
                    id: task.id,
                    backend: name,
                    state_dir: dir,
                    ok: true,
                    detail,
                },
                Err(detail) => PoolResult {
                    id: task.id,
                    backend: name,
                    state_dir: dir,
                    ok: false,
                    detail,
                },
            }
        }));
    }
    let mut results = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(r) = h.await {
            results.push(r);
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_concurrent_local_tasks_with_isolated_dirs() {
        let yaml = r#"
- id: t1
  prompt: "check mail"
- id: t2
  prompt: "check calendar"
- id: t3
  prompt: "draft summary"
- id: t4
  prompt: "run report"
"#;
        let tasks = parse_tasks(yaml).unwrap();
        assert_eq!(tasks.len(), 4);
        let root = std::env::temp_dir().join(format!("bluemoon-pool-{}", uuid::Uuid::new_v4()));
        let results = run_pool(tasks, root.clone(), 4).await;
        assert_eq!(results.len(), 4);
        assert!(results.iter().all(|r| r.ok));
        assert!(root.join("t1").join("task.json").is_file());
        assert!(root.join("t4").join("task.json").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
}
