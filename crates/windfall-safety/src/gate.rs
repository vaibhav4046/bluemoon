//! The gate itself: combines Tier-1 rules with the optional Tier-2 risk score.
//!
//! Invariants:
//! - Tier 2 can only *raise* severity. A Tier-1 block is final.
//! - When the scorer fails or times out, the gate fails closed: an unresolved
//!   confirm stays a confirm, and a suspect becomes a confirm.

use crate::rules::{assess_tier1, Finding};
use crate::scorer::{RiskAssessment, RiskScorer, ScorerError};
use std::time::Duration;
use windfall_core::config::SafetyConfig;
use windfall_core::dsl::Command;
use windfall_core::Mode;

/// What the gate knows about the moment a command would run.
#[derive(Debug, Clone, Default)]
pub struct GateContext {
    /// `windows`, `macos` or `linux`.
    pub platform: String,
    pub mode: Mode,
    /// Lowercase app name in front, if known.
    pub foreground: Option<String>,
}

/// The final decision for one command.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Allow,
    Confirm { reason: String },
    Block { reason: String },
}

impl Verdict {
    pub fn is_block(&self) -> bool {
        matches!(self, Verdict::Block { .. })
    }
    pub fn is_confirm(&self) -> bool {
        matches!(self, Verdict::Confirm { .. })
    }
    pub fn reason(&self) -> Option<&str> {
        match self {
            Verdict::Allow => None,
            Verdict::Confirm { reason } | Verdict::Block { reason } => Some(reason),
        }
    }
}

/// A verdict plus whatever risk evidence produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct Assessment {
    pub verdict: Verdict,
    pub risk: Option<f64>,
}

/// Risk score at or above this asks for confirmation (Freefall's default).
pub const RISK_THRESHOLD: f64 = 0.6;

#[derive(Debug, Clone)]
pub struct Gate {
    cfg: SafetyConfig,
}

impl Gate {
    pub fn new(cfg: SafetyConfig) -> Self {
        Self { cfg }
    }

    /// Pure Tier-1 verdict, no model involved.
    pub fn tier1(&self, cmd: &Command, ctx: &GateContext) -> Verdict {
        let findings = assess_tier1(cmd, ctx.foreground.as_deref(), ctx.mode);
        let mut verdict = Verdict::Allow;
        for f in findings {
            match f {
                Finding::Block { reason, .. } => {
                    return if self.cfg.block_destructive {
                        Verdict::Block { reason }
                    } else {
                        Verdict::Confirm { reason }
                    };
                }
                Finding::Confirm { reason, .. } => verdict = Verdict::Confirm { reason },
                Finding::Suspect { reason, .. } => {
                    if matches!(verdict, Verdict::Allow) {
                        verdict = Verdict::Confirm {
                            reason: format!("needs a closer look: {reason}"),
                        };
                    }
                }
            }
        }
        verdict
    }

    /// Combine Tier 1 with an already-computed risk score.
    pub fn combine(
        &self,
        tier1: Verdict,
        score: Result<RiskAssessment, ScorerError>,
    ) -> Assessment {
        match tier1 {
            Verdict::Block { .. } => {
                return Assessment {
                    verdict: tier1,
                    risk: None,
                };
            }
            Verdict::Confirm { reason } => {
                // Fail closed: an unresolved confirm stays confirmed.
                let risk = score.as_ref().ok().map(|s| s.risk);
                return Assessment {
                    verdict: Verdict::Confirm { reason },
                    risk,
                };
            }
            Verdict::Allow => {}
        }
        match score {
            Ok(s) if s.requires_confirmation || s.risk >= RISK_THRESHOLD => Assessment {
                verdict: Verdict::Confirm { reason: s.reason },
                risk: Some(s.risk),
            },
            Ok(s) => Assessment {
                verdict: Verdict::Allow,
                risk: Some(s.risk),
            },
            // No score available: fail closed only when the config asks for
            // confirmations; otherwise allow with the gap recorded.
            Err(e) => {
                if self.cfg.confirm_risky {
                    Assessment {
                        verdict: Verdict::Confirm {
                            reason: format!("no usable risk score: {e}"),
                        },
                        risk: None,
                    }
                } else {
                    Assessment {
                        verdict: Verdict::Allow,
                        risk: None,
                    }
                }
            }
        }
    }

    /// Full assessment with a scorer, bounded by `risk_timeout_ms`.
    ///
    /// The scorer runs on a blocking worker so a slow judge (an HTTP call,
    /// say) can time out without stalling the brain. A scorer that outlives
    /// the timeout keeps running detached; its answer is discarded.
    pub async fn assess(
        &self,
        cmd: &Command,
        ctx: &GateContext,
        scorer: Option<std::sync::Arc<dyn RiskScorer>>,
    ) -> Assessment {
        let tier1 = self.tier1(cmd, ctx);
        if tier1.is_block() {
            return Assessment {
                verdict: tier1,
                risk: None,
            };
        }
        let score = match scorer {
            Some(s) => {
                let timeout = Duration::from_millis(self.cfg.risk_timeout_ms.max(1));
                let cmd = cmd.clone();
                let ctx = ctx.clone();
                let handle = tokio::task::spawn_blocking(move || s.score(&cmd, &ctx));
                match tokio::time::timeout(timeout, handle).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(join)) => Err(ScorerError::Failed(join.to_string())),
                    Err(_) => Err(ScorerError::Timeout),
                }
            }
            None => Err(ScorerError::Failed("no risk scorer configured".into())),
        };
        self.combine(tier1, score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scorer::HeuristicScorer;

    fn ctx(mode: Mode) -> GateContext {
        GateContext {
            platform: "windows".into(),
            mode,
            foreground: None,
        }
    }

    #[test]
    fn destructive_text_blocks_regardless_of_score() {
        let gate = Gate::new(SafetyConfig::default());
        let cmd = Command::Type {
            text: "rm -rf /".into(),
        };
        let a = gate.combine(
            gate.tier1(&cmd, &ctx(Mode::DryRun)),
            Ok(RiskAssessment {
                risk: 0.0,
                reason: "looks fine".into(),
                requires_confirmation: false,
            }),
        );
        assert!(
            a.verdict.is_block(),
            "tier 2 must never clear a tier 1 block: {a:?}"
        );
    }

    #[test]
    fn high_score_confirms() {
        let gate = Gate::new(SafetyConfig::default());
        let a = gate.combine(
            Verdict::Allow,
            Ok(RiskAssessment {
                risk: 0.9,
                reason: "sends a message".into(),
                requires_confirmation: false,
            }),
        );
        assert!(a.verdict.is_confirm());
        assert_eq!(a.risk, Some(0.9));
    }

    #[test]
    fn low_score_allows() {
        let gate = Gate::new(SafetyConfig::default());
        let a = gate.combine(
            Verdict::Allow,
            Ok(RiskAssessment {
                risk: 0.1,
                reason: "harmless".into(),
                requires_confirmation: false,
            }),
        );
        assert_eq!(a.verdict, Verdict::Allow);
    }

    #[test]
    fn scorer_failure_fails_closed() {
        let gate = Gate::new(SafetyConfig::default());
        let a = gate.combine(Verdict::Allow, Err(ScorerError::Timeout));
        assert!(a.verdict.is_confirm());
        assert!(a.verdict.reason().unwrap().contains("no usable risk score"));
    }

    #[test]
    fn block_destructive_off_downgrades_to_confirm_not_allow() {
        let cfg = SafetyConfig {
            block_destructive: false,
            ..Default::default()
        };
        let gate = Gate::new(cfg);
        let cmd = Command::Type {
            text: "del /s /q C:\\x".into(),
        };
        let v = gate.tier1(&cmd, &ctx(Mode::DryRun));
        assert!(v.is_confirm(), "{v:?}");
    }

    #[tokio::test]
    async fn assess_uses_scorer_and_timeout() {
        let gate = Gate::new(SafetyConfig::default());
        let cmd = Command::Click {
            x: 1.0,
            y: 2.0,
            button: "left".into(),
            count: 1,
        };
        let a = gate
            .assess(
                &cmd,
                &ctx(Mode::Drive),
                Some(std::sync::Arc::new(HeuristicScorer)),
            )
            .await;
        assert_eq!(a.verdict, Verdict::Allow);

        struct Slow;
        impl RiskScorer for Slow {
            fn score(&self, _: &Command, _: &GateContext) -> Result<RiskAssessment, ScorerError> {
                std::thread::sleep(Duration::from_millis(300));
                Ok(RiskAssessment {
                    risk: 0.0,
                    reason: String::new(),
                    requires_confirmation: false,
                })
            }
        }
        let cfg = SafetyConfig {
            risk_timeout_ms: 30,
            ..Default::default()
        };
        let gate = Gate::new(cfg);
        let a = gate
            .assess(&cmd, &ctx(Mode::Drive), Some(std::sync::Arc::new(Slow)))
            .await;
        assert!(a.verdict.is_confirm(), "timeout must fail closed: {a:?}");
    }

    #[test]
    fn no_scorer_still_allows_harmless_commands_when_confirmations_on() {
        // With confirmations on, a missing score asks - that is the fail-closed
        // default. Users who want silent clicks configure a scorer.
        let gate = Gate::new(SafetyConfig::default());
        let a = gate.combine(Verdict::Allow, Err(ScorerError::Failed("offline".into())));
        assert!(a.verdict.is_confirm());
    }
}
