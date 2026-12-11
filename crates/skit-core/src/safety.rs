use serde::{Deserialize, Serialize};

use crate::error::{Result, SkitError};
use crate::git::validate_slug;

/// Explicit target required by the `flush` safety guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FlushTarget {
    Petri { slug: String },
    Nudge { number: i64 },
    Repo { owner: String, name: String },
    StaleWorkdir { label: String },
}

impl FlushTarget {
    fn validate(&self) -> Result<String> {
        match self {
            Self::Petri { slug } => {
                validate_slug(slug)?;
                Ok(format!("petri experiment 'refs/petri/{slug}'"))
            }
            Self::Nudge { number } => {
                if *number <= 0 {
                    return Err(SkitError::InvalidIdentifier {
                        value: number.to_string(),
                        reason: "nudge number must be positive".to_string(),
                    });
                }
                Ok(format!("nudge suggestion 'refs/nudges/{number}'"))
            }
            Self::Repo { owner, name } => {
                validate_slug(owner)?;
                validate_slug(name)?;
                Ok(format!("repository '{owner}/{name}'"))
            }
            Self::StaleWorkdir { label } => {
                validate_slug(label)?;
                Ok(format!("stale workdir '{label}'"))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlushRequest {
    pub target: Option<FlushTarget>,
    pub dry_run: bool,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlushDecision {
    DryRunPreview { target_description: String },
    Proceed { target_description: String },
}

/// Guard every destructive `flush` operation so accidental fat-fingers never wipe work.
///
/// Rules:
/// 1. An explicit target is always required.
/// 2. `--dry-run` always returns a non-destructive preview (takes precedence over `--force`).
/// 3. Executing a real discard requires explicit `--force`.
pub fn evaluate_flush_guard(req: &FlushRequest) -> Result<FlushDecision> {
    let Some(target) = &req.target else {
        return Err(SkitError::UnsafeFlush(
            "no target specified; pass an explicit target (e.g., --petri <slug> or --nudge <id>)"
                .to_string(),
        ));
    };

    let target_description = target.validate()?;

    if req.dry_run {
        return Ok(FlushDecision::DryRunPreview { target_description });
    }

    if !req.force {
        return Err(SkitError::UnsafeFlush(format!(
            "refusing to flush {target_description} without --force (use --dry-run to preview safely)"
        )));
    }

    Ok(FlushDecision::Proceed { target_description })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_flush_without_target() {
        let req = FlushRequest {
            target: None,
            dry_run: false,
            force: true,
        };
        let err = evaluate_flush_guard(&req).expect_err("missing target must fail");
        assert!(err.to_string().contains("no target specified"));
    }

    #[test]
    fn blocks_flush_without_force_or_dry_run() {
        let req = FlushRequest {
            target: Some(FlushTarget::Petri {
                slug: "exp-42".to_string(),
            }),
            dry_run: false,
            force: false,
        };
        let err = evaluate_flush_guard(&req).expect_err("unforced flush must fail");
        assert!(err.to_string().contains("--force"));
        assert!(err.to_string().contains("--dry-run"));
    }

    #[test]
    fn dry_run_previews_safely_even_when_force_is_set() {
        let req = FlushRequest {
            target: Some(FlushTarget::Petri {
                slug: "exp-42".to_string(),
            }),
            dry_run: true,
            force: true,
        };
        let decision = evaluate_flush_guard(&req).expect("dry-run should preview");
        assert_eq!(
            decision,
            FlushDecision::DryRunPreview {
                target_description: "petri experiment 'refs/petri/exp-42'".to_string(),
            }
        );
    }

    #[test]
    fn proceeds_when_explicit_target_and_force_provided() {
        let req = FlushRequest {
            target: Some(FlushTarget::Nudge { number: 7 }),
            dry_run: false,
            force: true,
        };
        let decision = evaluate_flush_guard(&req).expect("explicit target + force should proceed");
        assert_eq!(
            decision,
            FlushDecision::Proceed {
                target_description: "nudge suggestion 'refs/nudges/7'".to_string(),
            }
        );
    }

    #[test]
    fn rejects_path_traversal_in_flush_target() {
        let req = FlushRequest {
            target: Some(FlushTarget::Petri {
                slug: "../main".to_string(),
            }),
            dry_run: false,
            force: true,
        };
        assert!(evaluate_flush_guard(&req).is_err());
    }

    #[test]
    fn guards_repository_flush_target() {
        let unforced = FlushRequest {
            target: Some(FlushTarget::Repo {
                owner: "bunte44".to_string(),
                name: "test2".to_string(),
            }),
            dry_run: false,
            force: false,
        };
        assert!(evaluate_flush_guard(&unforced).is_err());

        let forced = FlushRequest {
            target: Some(FlushTarget::Repo {
                owner: "bunte44".to_string(),
                name: "test2".to_string(),
            }),
            dry_run: false,
            force: true,
        };
        assert_eq!(
            evaluate_flush_guard(&forced).expect("forced repo flush"),
            FlushDecision::Proceed {
                target_description: "repository 'bunte44/test2'".to_string(),
            }
        );
    }
}
