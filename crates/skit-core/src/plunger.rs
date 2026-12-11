use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::SkitConfig;
use crate::db::Store;
use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlungerReport {
    pub stuck_runs_found: usize,
    pub stuck_runs_unclogged: usize,
    pub stale_git_locks_found: Vec<String>,
    pub stale_git_locks_removed: usize,
    pub healthy: bool,
}

/// Inspect `SkitHus` runtime state for stuck `running` harness runs and stale Git `.lock` files.
/// Pass `unclog = true` to mark stuck runs `timed_out` and remove stale lock files.
pub fn run_plunger(config: &SkitConfig, store: &Store, unclog: bool) -> Result<PlungerReport> {
    let stuck_runs = store.find_stuck_experiment_runs()?;
    let mut stuck_runs_unclogged = 0;
    if unclog {
        for run_id in &stuck_runs {
            if store.mark_experiment_run_timed_out(*run_id)? {
                stuck_runs_unclogged += 1;
            }
        }
    }

    let mut lock_paths = Vec::new();
    if config.repos_dir().is_dir() {
        find_git_locks(&config.repos_dir(), &mut lock_paths)?;
    }

    let mut stale_git_locks_removed = 0;
    let stale_git_locks_found: Vec<String> =
        lock_paths.iter().map(|p| p.display().to_string()).collect();
    if unclog {
        for lock in &lock_paths {
            if std::fs::remove_file(lock).is_ok() {
                stale_git_locks_removed += 1;
            }
        }
    }

    let remaining_issues = (stuck_runs.len() - stuck_runs_unclogged)
        + (stale_git_locks_found.len() - stale_git_locks_removed);

    Ok(PlungerReport {
        stuck_runs_found: stuck_runs.len(),
        stuck_runs_unclogged,
        stale_git_locks_found,
        stale_git_locks_removed,
        healthy: remaining_issues == 0,
    })
}

fn find_git_locks(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            find_git_locks(&path, out)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lock"))
        {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::models::{AuthProviderKind, RepoVisibility, UserRole};

    #[test]
    fn plunger_detects_and_unclogs_stuck_runs_and_stale_locks() {
        let dir = TempDir::new().expect("tempdir");
        let cfg = SkitConfig {
            data_dir: dir.path().to_path_buf(),
            ..SkitConfig::default()
        };
        let store = Store::open(&cfg.db_path()).expect("db");
        let user = store
            .create_user(
                "jonas",
                "Jonas",
                UserRole::Admin,
                AuthProviderKind::Local,
                None,
            )
            .expect("user");
        let repo = store
            .create_repository(
                user.id,
                "demo",
                "desc",
                "main",
                RepoVisibility::Tailnet,
                Some("Apache-2.0"),
            )
            .expect("repo");
        let exp = store
            .create_experiment(
                repo.id,
                "stuck-exp",
                "Stuck",
                user.id,
                "refs/heads/main",
                None,
            )
            .expect("exp");
        store
            .create_experiment_run(exp.id, "abc123", "systemd", 128, 30)
            .expect("stuck run");

        let lock_file = cfg.repos_dir().join("jonas/demo.git/HEAD.lock");
        std::fs::create_dir_all(lock_file.parent().unwrap()).expect("mkdir");
        std::fs::write(&lock_file, b"").expect("lock");

        // Dry inspect
        let diag = run_plunger(&cfg, &store, false).expect("diag");
        assert!(!diag.healthy);
        assert_eq!(diag.stuck_runs_found, 1);
        assert_eq!(diag.stuck_runs_unclogged, 0);
        assert_eq!(diag.stale_git_locks_found.len(), 1);
        assert!(lock_file.exists());

        // Unclog
        let fixed = run_plunger(&cfg, &store, true).expect("unclog");
        assert!(fixed.healthy);
        assert_eq!(fixed.stuck_runs_unclogged, 1);
        assert_eq!(fixed.stale_git_locks_removed, 1);
        assert!(!lock_file.exists());
    }
}
