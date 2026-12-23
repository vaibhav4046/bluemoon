//! Opt-in gated terminal and scoped filesystem controller (`:8002` / in-proc).
//!
//! Safety rules:
//! - Disabled until `[terminal] enabled = true`.
//! - Every command passes `bluemoon_safety::rules::assess_tier1` before spawn.
//! - Filesystem access is canonicalized against `allow_dirs`; an empty list
//!   grants read-only access to the current directory only.

use bluemoon_core::dsl::Command as DslCommand;
use bluemoon_core::Mode;
use bluemoon_safety::rules::{assess_tier1, Finding};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TermError {
    #[error("terminal lane is disabled; set [terminal] enabled = true")]
    Disabled,
    #[error("command blocked by safety gate: {0}")]
    Blocked(String),
    #[error("path is outside allow_dirs: {0}")]
    ScopeDenied(String),
    #[error("write refused: allow_dirs is empty (read-only mode)")]
    ReadOnly,
    #[error("I/O error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Scoped terminal and filesystem executor.
#[derive(Debug, Clone)]
pub struct TermController {
    enabled: bool,
    allow_dirs: Vec<PathBuf>,
}

impl TermController {
    pub fn new(enabled: bool, allow_dirs: Vec<PathBuf>) -> Self {
        let canonical = allow_dirs
            .into_iter()
            .filter_map(|p| std::fs::canonicalize(p).ok())
            .collect();
        Self {
            enabled,
            allow_dirs: canonical,
        }
    }

    fn ensure_enabled(&self) -> Result<(), TermError> {
        self.enabled.then_some(()).ok_or(TermError::Disabled)
    }

    fn check_command(&self, cmd: &str) -> Result<(), TermError> {
        let dsl = DslCommand::Type {
            text: cmd.to_string(),
        };
        if let Some(finding) = assess_tier1(&dsl, Some("terminal"), Mode::Drive)
            .into_iter()
            .next()
        {
            match finding {
                Finding::Block { reason, .. }
                | Finding::Confirm { reason, .. }
                | Finding::Suspect { reason, .. } => return Err(TermError::Blocked(reason)),
            }
        }
        Ok(())
    }

    fn resolve_read(&self, path: &Path) -> Result<PathBuf, TermError> {
        let canon = std::fs::canonicalize(path)
            .map_err(|e| TermError::Io(format!("{}: {e}", path.display())))?;
        if self.allow_dirs.is_empty() {
            let cwd = std::env::current_dir()
                .and_then(std::fs::canonicalize)
                .map_err(|e| TermError::Io(e.to_string()))?;
            if !canon.starts_with(&cwd) {
                return Err(TermError::ScopeDenied(path.display().to_string()));
            }
            return Ok(canon);
        }
        if self.allow_dirs.iter().any(|root| canon.starts_with(root)) {
            Ok(canon)
        } else {
            Err(TermError::ScopeDenied(path.display().to_string()))
        }
    }

    fn resolve_write(&self, path: &Path) -> Result<PathBuf, TermError> {
        if self.allow_dirs.is_empty() {
            return Err(TermError::ReadOnly);
        }
        let parent = path
            .parent()
            .ok_or_else(|| TermError::ScopeDenied(path.display().to_string()))?;
        let canon_parent = std::fs::canonicalize(parent)
            .map_err(|e| TermError::Io(format!("{}: {e}", parent.display())))?;
        if !self
            .allow_dirs
            .iter()
            .any(|root| canon_parent.starts_with(root))
        {
            return Err(TermError::ScopeDenied(path.display().to_string()));
        }
        let name = path
            .file_name()
            .ok_or_else(|| TermError::ScopeDenied(path.display().to_string()))?;
        Ok(canon_parent.join(name))
    }

    pub fn run_command(&self, cmd: &str, cwd: Option<&Path>) -> Result<CommandOutput, TermError> {
        self.ensure_enabled()?;
        self.check_command(cmd)?;
        let work_dir = match cwd {
            Some(p) => Some(self.resolve_read(p)?),
            None => self.allow_dirs.first().cloned(),
        };
        let mut proc = if cfg!(windows) {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-NonInteractive", "-Command", cmd]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", cmd]);
            c
        };
        if let Some(dir) = work_dir {
            proc.current_dir(dir);
        }
        proc.stdout(Stdio::piped()).stderr(Stdio::piped());
        let out = proc.output().map_err(|e| TermError::Io(e.to_string()))?;
        Ok(CommandOutput {
            status: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    pub fn list_dir(&self, path: &Path) -> Result<Vec<String>, TermError> {
        self.ensure_enabled()?;
        let target = self.resolve_read(path)?;
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(target).map_err(|e| TermError::Io(e.to_string()))? {
            let entry = entry.map_err(|e| TermError::Io(e.to_string()))?;
            entries.push(entry.file_name().to_string_lossy().into_owned());
        }
        entries.sort();
        Ok(entries)
    }

    pub fn read_file(&self, path: &Path) -> Result<String, TermError> {
        self.ensure_enabled()?;
        let target = self.resolve_read(path)?;
        std::fs::read_to_string(target).map_err(|e| TermError::Io(e.to_string()))
    }

    pub fn write_file(&self, path: &Path, content: &str) -> Result<(), TermError> {
        self.ensure_enabled()?;
        let target = self.resolve_write(path)?;
        std::fs::write(target, content).map_err(|e| TermError::Io(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_term_refuses_all_calls() {
        let term = TermController::new(false, Vec::new());
        assert!(matches!(
            term.run_command("echo hi", None),
            Err(TermError::Disabled)
        ));
    }

    #[test]
    fn blocks_destructive_and_encoded_commands() {
        let term = TermController::new(true, Vec::new());
        for bad in [
            "rm -rf /",
            "powershell -enc SQBFAFgA",
            "Set-MpPreference -DisableRealtimeMonitoring $true",
            "vssadmin delete shadows /all",
            "netsh advfirewall set allprofiles state off",
        ] {
            assert!(
                matches!(term.run_command(bad, None), Err(TermError::Blocked(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn enforces_allow_dirs_scope_and_readonly_default() {
        let base = std::env::temp_dir().join(format!(
            "bluemoon-term-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let allowed = base.join("allowed");
        let outside = base.join("outside");
        std::fs::create_dir_all(&allowed).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "nope").unwrap();

        let ro = TermController::new(true, Vec::new());
        assert!(matches!(
            ro.write_file(&allowed.join("a.txt"), "x"),
            Err(TermError::ReadOnly)
        ));

        let scoped = TermController::new(true, vec![allowed.clone()]);
        scoped.write_file(&allowed.join("ok.txt"), "hello").unwrap();
        assert_eq!(scoped.read_file(&allowed.join("ok.txt")).unwrap(), "hello");
        assert!(matches!(
            scoped.read_file(&outside.join("secret.txt")),
            Err(TermError::ScopeDenied(_))
        ));
        assert!(matches!(
            scoped.read_file(&allowed.join("..").join("outside").join("secret.txt")),
            Err(TermError::ScopeDenied(_))
        ));
        let _ = std::fs::remove_dir_all(&base);
    }
}
