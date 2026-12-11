use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::error::{Result, SkitError};

/// Validate a safe literal identifier (username, repo name, petri slug, branch segment).
pub fn validate_slug(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 64 {
        return Err(SkitError::InvalidIdentifier {
            value: value.to_string(),
            reason: "must be between 1 and 64 characters".to_string(),
        });
    }
    if value.starts_with('-') || value.starts_with('.') || value.contains("..") {
        return Err(SkitError::InvalidIdentifier {
            value: value.to_string(),
            reason: "cannot start with '-' or '.' or contain '..'".to_string(),
        });
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(SkitError::InvalidIdentifier {
            value: value.to_string(),
            reason: "only lowercase ASCII letters, digits, '-' and '_' are allowed".to_string(),
        });
    }
    Ok(())
}

pub fn branch_ref_name(branch: &str) -> Result<String> {
    validate_slug(branch)?;
    Ok(format!("refs/heads/{branch}"))
}

pub fn petri_ref_name(slug: &str) -> Result<String> {
    validate_slug(slug)?;
    Ok(format!("refs/petri/{slug}"))
}

pub fn nudge_ref_name(number: i64) -> Result<String> {
    if number <= 0 {
        return Err(SkitError::InvalidRef {
            reference: format!("refs/nudges/{number}"),
            reason: "nudge number must be positive".to_string(),
        });
    }
    Ok(format!("refs/nudges/{number}"))
}

/// Thin wrapper around a standard bare Git repository using system `git` plumbing.
#[derive(Debug, Clone)]
pub struct BareRepo {
    path: PathBuf,
}

impl BareRepo {
    pub fn init(path: &Path, default_branch: &str) -> Result<Self> {
        validate_slug(default_branch)?;
        if path.exists() {
            return Err(SkitError::Git(format!(
                "refusing to initialize over existing path: {}",
                path.display()
            )));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        run_git(
            None,
            &[
                "init",
                "--bare",
                &format!("--initial-branch={default_branch}"),
                path_str(path)?,
            ],
        )?;
        // Enable Smart HTTP push (skitd enforces authentication before invoking git-http-backend).
        run_git(Some(path), &["config", "http.receivepack", "true"])?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }

    pub fn open(path: &Path) -> Result<Self> {
        if !path.join("HEAD").is_file() || !path.join("objects").is_dir() {
            return Err(SkitError::NotFound(format!(
                "not a bare git repository: {}",
                path.display()
            )));
        }
        Ok(Self {
            path: path.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn resolve_ref(&self, reference: &str) -> Result<Option<String>> {
        validate_allowed_ref(reference)?;
        let output = Command::new("git")
            .arg("--git-dir")
            .arg(&self.path)
            .args(["rev-parse", "--verify", "--quiet", reference])
            .output()?;
        if !output.status.success() {
            return Ok(None);
        }
        let oid = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if oid.is_empty() {
            Ok(None)
        } else {
            Ok(Some(oid))
        }
    }

    pub fn update_ref(&self, reference: &str, commit_oid: &str) -> Result<()> {
        validate_allowed_ref(reference)?;
        validate_oid(commit_oid)?;
        run_git(Some(&self.path), &["update-ref", reference, commit_oid])?;
        Ok(())
    }

    pub fn delete_ref(&self, reference: &str) -> Result<()> {
        validate_allowed_ref(reference)?;
        run_git(Some(&self.path), &["update-ref", "-d", reference])?;
        Ok(())
    }

    pub fn list_refs(&self, prefix: Option<&str>) -> Result<Vec<(String, String)>> {
        let mut args = vec!["for-each-ref", "--format=%(refname) %(objectname)"];
        if let Some(pfx) = prefix {
            args.push(pfx);
        }
        let stdout = run_git(Some(&self.path), &args)?;
        let mut refs = Vec::new();
        for line in stdout.lines() {
            if let Some((name, oid)) = line.split_once(' ') {
                refs.push((name.to_string(), oid.to_string()));
            }
        }
        Ok(refs)
    }

    /// Create a portable `git bundle` containing all refs for atomic off-site backups.
    pub fn create_bundle(&self, bundle_path: &Path) -> Result<()> {
        if let Some(parent) = bundle_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        run_git(
            Some(&self.path),
            &["bundle", "create", path_str(bundle_path)?, "--all"],
        )?;
        Ok(())
    }

    /// Verify that a `git bundle` archive is readable and structurally valid.
    pub fn verify_bundle(bundle_path: &Path) -> Result<()> {
        if !bundle_path.is_file() {
            return Err(SkitError::NotFound(format!(
                "bundle not found: {}",
                bundle_path.display()
            )));
        }
        run_git(None, &["bundle", "list-heads", path_str(bundle_path)?])?;
        Ok(())
    }

    /// Seed a newly initialized bare repository with an initial commit of files
    /// (for example, the default agent/skill Markdown hierarchy, `uv`/`pixi` setup, and `LICENSE`).
    pub fn seed_initial_commit(
        &self,
        default_branch: &str,
        author_name: &str,
        author_email: &str,
        files: &BTreeMap<String, String>,
    ) -> Result<String> {
        validate_slug(default_branch)?;
        let temp = TempDir::new()?;
        let work = temp.path();

        run_git_worktree(
            work,
            author_name,
            author_email,
            &["init", "-b", default_branch],
        )?;
        write_file_map(work, files)?;
        run_git_worktree(work, author_name, author_email, &["add", "-A"])?;
        run_git_worktree(
            work,
            author_name,
            author_email,
            &[
                "commit",
                "-m",
                "chore: initialize repository with SkitHus agent/skill & tooling scaffold",
            ],
        )?;
        let oid = run_git_worktree(work, author_name, author_email, &["rev-parse", "HEAD"])?;
        run_git_worktree(
            work,
            author_name,
            author_email,
            &["remote", "add", "origin", path_str(&self.path)?],
        )?;
        run_git_worktree(
            work,
            author_name,
            author_email,
            &["push", "origin", &format!("refs/heads/{default_branch}")],
        )?;
        Ok(oid.trim().to_string())
    }

    /// Read a UTF-8 file from the bare repository at a given ref (used by Markdown UI & `bajs-check`).
    pub fn read_file_at_ref(&self, reference: &str, rel_path: &str) -> Result<Option<String>> {
        validate_allowed_ref(reference)?;
        validate_rel_path(rel_path)?;
        let spec = format!("{reference}:{rel_path}");
        let output = Command::new("git")
            .arg("--git-dir")
            .arg(&self.path)
            .args(["show", &spec])
            .output()?;
        if !output.status.success() {
            return Ok(None);
        }
        Ok(Some(String::from_utf8_lossy(&output.stdout).to_string()))
    }

    /// List all file paths in the tree at a given ref.
    pub fn list_tree(&self, reference: &str) -> Result<Vec<String>> {
        validate_allowed_ref(reference)?;
        let output = Command::new("git")
            .arg("--git-dir")
            .arg(&self.path)
            .args(["ls-tree", "-r", "--name-only", reference])
            .output()?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// Merge (fast-forward if possible, else merge commit) `source_ref` into `refs/heads/<target_branch>`.
    pub fn weld_ref(
        &self,
        source_ref: &str,
        target_branch: &str,
        author_name: &str,
        author_email: &str,
        message: &str,
    ) -> Result<String> {
        validate_allowed_ref(source_ref)?;
        validate_slug(target_branch)?;
        let target_ref = branch_ref_name(target_branch)?;
        if self.resolve_ref(source_ref)?.is_none() {
            return Err(SkitError::NotFound(format!(
                "source ref '{source_ref}' does not exist in repository"
            )));
        }
        if self.resolve_ref(&target_ref)?.is_none() {
            return Err(SkitError::NotFound(format!(
                "target branch '{target_ref}' does not exist in repository"
            )));
        }

        let temp = TempDir::new()?;
        let work = temp.path();
        run_git_worktree(
            work,
            author_name,
            author_email,
            &[
                "clone",
                "--branch",
                target_branch,
                path_str(&self.path)?,
                ".",
            ],
        )?;
        run_git_worktree(
            work,
            author_name,
            author_email,
            &["fetch", "origin", source_ref],
        )?;
        run_git_worktree(
            work,
            author_name,
            author_email,
            &["merge", "--no-edit", "-m", message, "FETCH_HEAD"],
        )?;
        let oid = run_git_worktree(work, author_name, author_email, &["rev-parse", "HEAD"])?;
        run_git_worktree(
            work,
            author_name,
            author_email,
            &["push", "origin", &format!("HEAD:{target_ref}")],
        )?;
        Ok(oid.trim().to_string())
    }

    /// Export the files at `reference` into a clean detached directory for sandboxed harness execution.
    pub fn checkout_ref_to_dir(&self, reference: &str, dest: &Path) -> Result<String> {
        validate_allowed_ref(reference)?;
        let oid = self.resolve_ref(reference)?.ok_or_else(|| {
            SkitError::NotFound(format!("ref '{reference}' not found in bare repo"))
        })?;
        std::fs::create_dir_all(dest)?;
        let output = Command::new("git")
            .arg("--git-dir")
            .arg(&self.path)
            .arg("--work-tree")
            .arg(dest)
            .args(["checkout", "--force", &oid, "--", "."])
            .output()?;
        if !output.status.success() {
            return Err(SkitError::Git(format!(
                "git checkout {oid} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(oid)
    }

    /// Import an external Git repository (e.g. GitHub `https://...`) into a brand-new bare repo.
    ///
    /// Copies all `refs/heads/*` and `refs/tags/*`, detects the upstream default branch, and
    /// never persists `source_token` or upstream URLs in the bare repo's `config`.
    pub fn import_from_url(
        dest_bare_path: &Path,
        source_url: &str,
        source_token: Option<&str>,
    ) -> Result<(Self, String)> {
        validate_import_url(source_url)?;
        if dest_bare_path.exists() {
            return Err(SkitError::Git(format!(
                "refusing to import over existing path: {}",
                dest_bare_path.display()
            )));
        }
        if let Some(parent) = dest_bare_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let clone_url = match source_token.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tok) => inject_http_token(source_url, tok)?,
            None => source_url.to_string(),
        };

        let output = Command::new("git")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["clone", "--bare", &clone_url, path_str(dest_bare_path)?])
            .output()?;
        if !output.status.success() {
            let _ = std::fs::remove_dir_all(dest_bare_path);
            // Redact token from any git stderr message before returning
            let mut stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if let Some(tok) = source_token
                && !tok.is_empty()
            {
                stderr = stderr.replace(tok, "***");
            }
            return Err(SkitError::Git(format!("git clone --bare failed: {stderr}")));
        }

        // Remove the temporary upstream `origin` remote so credentials are never stored on disk.
        let _ = Command::new("git")
            .arg("--git-dir")
            .arg(dest_bare_path)
            .args(["remote", "remove", "origin"])
            .output();

        // Enable Smart HTTP push on the newly imported bare repo.
        run_git(
            Some(dest_bare_path),
            &["config", "http.receivepack", "true"],
        )?;

        // Detect default branch from HEAD (fallback to "main").
        let head_out = Command::new("git")
            .arg("--git-dir")
            .arg(dest_bare_path)
            .args(["symbolic-ref", "--short", "HEAD"])
            .output()?;
        let default_branch = if head_out.status.success() {
            let raw = String::from_utf8_lossy(&head_out.stdout).trim().to_string();
            if validate_slug(&raw).is_ok() {
                raw
            } else {
                "main".to_string()
            }
        } else {
            "main".to_string()
        };

        Ok((
            Self {
                path: dest_bare_path.to_path_buf(),
            },
            default_branch,
        ))
    }
}

/// Strictly allow only `http://` and `https://` import URLs (blocks `file://`, `ext::`, `ssh://`).
pub fn validate_import_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return Err(SkitError::InvalidIdentifier {
            value: url.to_string(),
            reason: "import URL must not be empty or contain whitespace".to_string(),
        });
    }
    let has_http = trimmed.starts_with("https://") || trimmed.starts_with("http://");
    if !has_http {
        return Err(SkitError::InvalidIdentifier {
            value: url.to_string(),
            reason: "only https:// or http:// Git URLs are allowed for server-side import"
                .to_string(),
        });
    }
    Ok(())
}

/// Derive a clean `SkitHus` repository slug from an upstream Git URL (e.g. GitHub URL).
pub fn derive_repo_name_from_url(url: &str) -> Result<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or("");
    let stem = last.strip_suffix(".git").unwrap_or(last);
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in stem.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || lower == '_' {
            slug.push(lower);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 64 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    validate_slug(&slug)?;
    Ok(slug)
}

fn inject_http_token(url: &str, token: &str) -> Result<String> {
    let Some((scheme, rest)) = url.trim().split_once("://") else {
        return Err(SkitError::InvalidIdentifier {
            value: url.to_string(),
            reason: "malformed URL".to_string(),
        });
    };
    let clean_rest = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
    Ok(format!("{scheme}://x-access-token:{token}@{clean_rest}"))
}

/// Write a map of relative paths to disk safely (rejecting path traversal).
pub fn write_file_map(root: &Path, files: &BTreeMap<String, String>) -> Result<()> {
    for (rel, contents) in files {
        validate_rel_path(rel)?;
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&full, contents)?;
    }
    Ok(())
}

/// Initialize a local (non-bare) Git repository seeded with `files`.
pub fn init_local_repo_with_files(
    dest: &Path,
    default_branch: &str,
    author_name: &str,
    author_email: &str,
    files: &BTreeMap<String, String>,
) -> Result<String> {
    validate_slug(default_branch)?;
    if dest.exists() && std::fs::read_dir(dest)?.next().is_some() {
        return Err(SkitError::Git(format!(
            "refusing to initialize into non-empty directory: {}",
            dest.display()
        )));
    }
    std::fs::create_dir_all(dest)?;
    run_git_worktree(
        dest,
        author_name,
        author_email,
        &["init", "-b", default_branch],
    )?;
    write_file_map(dest, files)?;
    run_git_worktree(dest, author_name, author_email, &["add", "-A"])?;
    run_git_worktree(
        dest,
        author_name,
        author_email,
        &[
            "commit",
            "-m",
            "chore: initialize repository with SkitHus agent/skill & tooling scaffold",
        ],
    )?;
    let oid = run_git_worktree(dest, author_name, author_email, &["rev-parse", "HEAD"])?;
    Ok(oid.trim().to_string())
}

fn validate_rel_path(rel: &str) -> Result<()> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains("..")
        || rel.contains('\\')
        || rel.contains('\0')
    {
        return Err(SkitError::InvalidIdentifier {
            value: rel.to_string(),
            reason: "relative path must not be empty, absolute, or contain '..'".to_string(),
        });
    }
    Ok(())
}

fn run_git_worktree(
    cwd: &Path,
    author_name: &str,
    author_email: &str,
    args: &[&str],
) -> Result<String> {
    let output = Command::new("git")
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", author_name)
        .env("GIT_AUTHOR_EMAIL", author_email)
        .env("GIT_COMMITTER_NAME", author_name)
        .env("GIT_COMMITTER_EMAIL", author_email)
        .args(args)
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(SkitError::Git(format!(
            "git {} exited with {}: {}",
            args.join(" "),
            output.status,
            stderr
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn validate_allowed_ref(reference: &str) -> Result<()> {
    let allowed = reference.starts_with("refs/heads/")
        || reference.starts_with("refs/tags/")
        || reference.starts_with("refs/petri/")
        || reference.starts_with("refs/nudges/");
    if !allowed || reference.contains("..") || reference.contains(' ') {
        return Err(SkitError::InvalidRef {
            reference: reference.to_string(),
            reason:
                "ref must stay within refs/heads/*, refs/tags/*, refs/petri/*, or refs/nudges/*"
                    .to_string(),
        });
    }
    Ok(())
}

fn validate_oid(oid: &str) -> Result<()> {
    if !(oid.len() == 40 || oid.len() == 64) || !oid.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(SkitError::InvalidIdentifier {
            value: oid.to_string(),
            reason: "expected 40-char SHA-1 or 64-char SHA-256 hex object id".to_string(),
        });
    }
    Ok(())
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| SkitError::Git("path is not valid UTF-8".to_string()))
}

fn run_git(git_dir: Option<&Path>, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    if let Some(dir) = git_dir {
        cmd.arg("--git-dir").arg(dir);
    }
    let output = cmd.args(args).output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(SkitError::Git(format!(
            "git {} exited with {}: {}",
            args.join(" "),
            output.status,
            stderr
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Skit Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@skithus.local")
            .env("GIT_COMMITTER_NAME", "Skit Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@skithus.local")
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn validates_slugs_and_ref_namespaces() {
        assert!(validate_slug("my-repo_1").is_ok());
        assert!(validate_slug("../evil").is_err());
        assert!(validate_slug("UpperCase").is_err());
        assert!(validate_slug("-leading-dash").is_err());

        assert_eq!(petri_ref_name("exp-1").expect("petri"), "refs/petri/exp-1");
        assert_eq!(nudge_ref_name(3).expect("nudge"), "refs/nudges/3");
        assert!(nudge_ref_name(0).is_err());
    }

    #[test]
    fn bare_repo_supports_standard_push_petri_nudge_refs_and_bundle_restore() {
        let dir = TempDir::new().expect("tempdir");
        let bare_path = dir.path().join("repos/jonas/demo.git");
        let work_path = dir.path().join("work");
        let bundle_path = dir.path().join("backups/demo.bundle");
        let restored_path = dir.path().join("restored");

        let bare = BareRepo::init(&bare_path, "main").expect("init bare");

        std::fs::create_dir_all(&work_path).expect("mkdir work");
        git_in(&work_path, &["init", "-b", "main"]);
        std::fs::write(work_path.join("README.md"), "# Demo\n").expect("write readme");
        git_in(&work_path, &["add", "README.md"]);
        git_in(&work_path, &["commit", "-m", "initial commit"]);
        let head_oid = git_in(&work_path, &["rev-parse", "HEAD"]);
        git_in(
            &work_path,
            &["remote", "add", "origin", bare_path.to_str().unwrap()],
        );
        git_in(&work_path, &["push", "origin", "main"]);

        assert_eq!(
            bare.resolve_ref("refs/heads/main").expect("resolve main"),
            Some(head_oid.clone())
        );

        // Create petri and nudge refs
        let petri = petri_ref_name("exp-alpha").expect("petri ref");
        let nudge = nudge_ref_name(1).expect("nudge ref");
        bare.update_ref(&petri, &head_oid).expect("set petri ref");
        bare.update_ref(&nudge, &head_oid).expect("set nudge ref");

        let petri_refs = bare.list_refs(Some("refs/petri")).expect("list petri");
        assert_eq!(petri_refs, vec![(petri.clone(), head_oid.clone())]);

        // Atomic git bundle backup & restore into fresh clone
        bare.create_bundle(&bundle_path).expect("create bundle");
        BareRepo::verify_bundle(&bundle_path).expect("verify bundle");

        git_in(
            dir.path(),
            &[
                "clone",
                bundle_path.to_str().unwrap(),
                restored_path.to_str().unwrap(),
            ],
        );
        assert_eq!(
            std::fs::read_to_string(restored_path.join("README.md")).expect("read restored"),
            "# Demo\n"
        );

        // Clean up petri ref
        bare.delete_ref(&petri).expect("delete petri ref");
        assert_eq!(bare.resolve_ref(&petri).expect("resolve deleted"), None);
    }

    #[test]
    fn seed_initial_commit_and_weld_nudge_ref_work_end_to_end() {
        let dir = TempDir::new().expect("tempdir");
        let bare_path = dir.path().join("repos/jonas/seeded.git");
        let bare = BareRepo::init(&bare_path, "main").expect("init bare");

        let opts = crate::scaffold::ScaffoldOptions::new(
            "jonas",
            "seeded",
            crate::scaffold::RepoStack::Python,
        );
        let files = crate::scaffold::render_repo_scaffold(&opts).expect("scaffold");
        let initial_oid = bare
            .seed_initial_commit("main", "Jonas", "jonas@skithus.local", &files)
            .expect("seed commit");
        assert_eq!(
            bare.resolve_ref("refs/heads/main").expect("resolve main"),
            Some(initial_oid)
        );

        let agents = bare
            .read_file_at_ref("refs/heads/main", "AGENTS.md")
            .expect("read AGENTS.md")
            .expect("AGENTS.md exists");
        assert!(agents.contains("continuous-testing"));

        let tree = bare.list_tree("refs/heads/main").expect("list tree");
        assert!(
            tree.iter()
                .any(|p| p == "docs/agents/skills/continuous-testing/SKILL.md")
        );

        // Clone, add a file, push to refs/nudges/1, then weld into main
        let clone_dir = dir.path().join("clone");
        git_in(
            dir.path(),
            &[
                "clone",
                bare_path.to_str().unwrap(),
                clone_dir.to_str().unwrap(),
            ],
        );
        std::fs::write(clone_dir.join("notes.md"), "# Welded!\n").expect("write note");
        git_in(&clone_dir, &["add", "notes.md"]);
        git_in(&clone_dir, &["commit", "-m", "add notes"]);
        git_in(&clone_dir, &["push", "origin", "HEAD:refs/nudges/1"]);

        let welded_oid = bare
            .weld_ref(
                "refs/nudges/1",
                "main",
                "Jonas",
                "jonas@skithus.local",
                "weld nudge #1",
            )
            .expect("weld");
        assert_eq!(
            bare.resolve_ref("refs/heads/main")
                .expect("main after weld"),
            Some(welded_oid)
        );
        let notes = bare
            .read_file_at_ref("refs/heads/main", "notes.md")
            .expect("read notes")
            .expect("notes welded");
        assert_eq!(notes, "# Welded!\n");
    }

    #[test]
    fn validates_import_urls_and_derives_clean_repo_slugs() {
        assert!(validate_import_url("https://github.com/joenaess/skithus.git").is_ok());
        assert!(validate_import_url("http://127.0.0.1:8080/a/b.git").is_ok());
        assert!(validate_import_url("file:///etc/passwd").is_err());
        assert!(validate_import_url("ssh://git@github.com/a/b.git").is_err());
        assert!(validate_import_url("ext::sh -c id").is_err());

        assert_eq!(
            derive_repo_name_from_url("https://github.com/joenaess/My.Cool_Repo.git")
                .expect("slug"),
            "my-cool_repo"
        );
        assert_eq!(
            derive_repo_name_from_url("https://github.com/joenaess/skithus/").expect("slug"),
            "skithus"
        );
    }
}
