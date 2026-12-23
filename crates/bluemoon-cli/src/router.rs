//! Deterministic 4-lane task router (`Instant -> UIA / CDP / Terminal -> Visual -> Live`).

use serde::{Deserialize, Serialize};

/// Execution lane selected for a task or step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Instant,
    Uia,
    Cdp,
    Terminal,
    Visual,
    Live,
}

impl Lane {
    pub fn as_str(self) -> &'static str {
        match self {
            Lane::Instant => "instant",
            Lane::Uia => "uia",
            Lane::Cdp => "cdp",
            Lane::Terminal => "terminal",
            Lane::Visual => "visual",
            Lane::Live => "live",
        }
    }
}

/// Capabilities known when routing a single request.
#[derive(Debug, Clone, Copy, Default)]
pub struct RouteCtx {
    pub is_instant: bool,
    pub live_active: bool,
    pub is_browser_front: bool,
    pub cdp_enabled: bool,
    pub terminal_enabled: bool,
    pub uia_control_count: usize,
}

fn is_shell_or_file_task(task: &str) -> bool {
    let low = task.to_ascii_lowercase();
    [
        "run test",
        "run cargo",
        "git status",
        "git diff",
        "list files",
        "create folder",
        "rename file",
        "write csv",
        "export csv",
        "read file",
        "terminal",
        "powershell",
    ]
    .iter()
    .any(|kw| low.contains(kw))
}

/// Select the fastest exact execution lane for `task`.
pub fn route_task(task: &str, ctx: RouteCtx) -> Lane {
    if ctx.is_instant {
        return Lane::Instant;
    }
    if ctx.live_active {
        return Lane::Live;
    }
    if ctx.terminal_enabled && is_shell_or_file_task(task) {
        return Lane::Terminal;
    }
    if ctx.is_browser_front && ctx.cdp_enabled {
        return Lane::Cdp;
    }
    if ctx.uia_control_count >= 3 {
        return Lane::Uia;
    }
    Lane::Visual
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_to_fastest_exact_lane() {
        assert_eq!(
            route_task(
                "scroll down",
                RouteCtx {
                    is_instant: true,
                    ..Default::default()
                }
            ),
            Lane::Instant
        );
        assert_eq!(
            route_task(
                "run cargo test",
                RouteCtx {
                    terminal_enabled: true,
                    uia_control_count: 40,
                    ..Default::default()
                }
            ),
            Lane::Terminal
        );
        assert_eq!(
            route_task(
                "fill checkout form",
                RouteCtx {
                    is_browser_front: true,
                    cdp_enabled: true,
                    uia_control_count: 40,
                    ..Default::default()
                }
            ),
            Lane::Cdp
        );
        assert_eq!(
            route_task(
                "fill form",
                RouteCtx {
                    uia_control_count: 10,
                    ..Default::default()
                }
            ),
            Lane::Uia
        );
        assert_eq!(
            route_task(
                "click canvas icon",
                RouteCtx {
                    uia_control_count: 1,
                    ..Default::default()
                }
            ),
            Lane::Visual
        );
        assert_eq!(
            route_task(
                "steer now",
                RouteCtx {
                    live_active: true,
                    uia_control_count: 10,
                    ..Default::default()
                }
            ),
            Lane::Live
        );
    }
}
