pub mod migrations;

use std::path::Path;

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Result, SkitError};
use crate::git::{nudge_ref_name, petri_ref_name, validate_slug};
use crate::models::{
    AuditStatus, AuthProviderKind, Experiment, ExperimentRun, ExperimentStatus, LicenseAudit,
    Nudge, NudgeStatus, RepoVisibility, Repository, SnapshotRecord, User, UserBackupConfig,
    UserRole,
};

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open (or create) a file-backed SQLite store in WAL mode with foreign keys enabled.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000_i64)?;
        migrations::apply_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// Open an isolated in-memory SQLite store for unit tests.
    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrations::apply_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    pub fn schema_version(&self) -> Result<i64> {
        let version = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        Ok(version)
    }

    /// Create an atomic, consistent point-in-time SQLite copy via `VACUUM INTO`.
    /// Never overwrites an existing destination file.
    pub fn vacuum_into(&self, dest: &Path) -> Result<()> {
        if dest.exists() {
            return Err(SkitError::Backup(format!(
                "refusing to overwrite existing snapshot file: {}",
                dest.display()
            )));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let dest_str = dest.to_str().ok_or_else(|| {
            SkitError::Backup("snapshot destination path is not valid UTF-8".to_string())
        })?;
        self.conn.execute("VACUUM INTO ?1", params![dest_str])?;
        Ok(())
    }

    pub fn create_user(
        &self,
        username: &str,
        display_name: &str,
        role: UserRole,
        auth_provider: AuthProviderKind,
        password_hash: Option<&str>,
    ) -> Result<User> {
        validate_slug(username)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO users (username, display_name, role, auth_provider, password_hash, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                username,
                display_name,
                role.as_str(),
                auth_provider.as_str(),
                password_hash,
                now
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(User {
            id,
            username: username.to_string(),
            display_name: display_name.to_string(),
            role,
            auth_provider,
            external_subject: None,
            created_at: now,
            disabled_at: None,
        })
    }

    pub fn count_users(&self) -> Result<i64> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
        Ok(count)
    }

    pub fn get_user_by_id(&self, user_id: i64) -> Result<Option<User>> {
        let user = self
            .conn
            .query_row(
                "SELECT id, username, display_name, role, auth_provider, external_subject, created_at, disabled_at
                 FROM users WHERE id = ?1",
                params![user_id],
                row_to_user,
            )
            .optional()?;
        Ok(user)
    }

    pub fn get_user_by_username(&self, username: &str) -> Result<Option<User>> {
        let user = self
            .conn
            .query_row(
                "SELECT id, username, display_name, role, auth_provider, external_subject, created_at, disabled_at
                 FROM users WHERE username = ?1",
                params![username],
                row_to_user,
            )
            .optional()?;
        Ok(user)
    }

    pub fn get_user_with_password_hash(
        &self,
        username: &str,
    ) -> Result<Option<(User, Option<String>)>> {
        let row = self
            .conn
            .query_row(
                "SELECT id, username, display_name, role, auth_provider, external_subject, created_at, disabled_at, password_hash
                 FROM users WHERE username = ?1",
                params![username],
                |row| {
                    let user = row_to_user(row)?;
                    let pw_hash: Option<String> = row.get(8)?;
                    Ok((user, pw_hash))
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn create_invite(
        &self,
        code_hash: &str,
        created_by: i64,
        max_uses: i64,
        expires_at: Option<&str>,
    ) -> Result<i64> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO invites (code_hash, created_by, max_uses, uses, expires_at, created_at)
             VALUES (?1, ?2, ?3, 0, ?4, ?5)",
            params![code_hash, created_by, max_uses, expires_at, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn redeem_invite(&self, code_hash: &str) -> Result<()> {
        let updated = self.conn.execute(
            "UPDATE invites
             SET uses = uses + 1
             WHERE code_hash = ?1
               AND uses < max_uses
               AND (expires_at IS NULL OR expires_at > ?2)",
            params![code_hash, Utc::now().to_rfc3339()],
        )?;
        if updated == 0 {
            return Err(SkitError::Auth(
                "invite code is invalid, exhausted, or expired".to_string(),
            ));
        }
        Ok(())
    }

    pub fn create_api_token(
        &self,
        user_id: i64,
        name: &str,
        token_hash: &str,
        scopes: &str,
    ) -> Result<i64> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO api_tokens (user_id, name, token_hash, scopes, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![user_id, name, token_hash, scopes, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn find_user_by_token_hash(&self, token_hash: &str) -> Result<Option<User>> {
        let user = self
            .conn
            .query_row(
                "SELECT u.id, u.username, u.display_name, u.role, u.auth_provider, u.external_subject, u.created_at, u.disabled_at
                 FROM api_tokens t
                 JOIN users u ON u.id = t.user_id
                 WHERE t.token_hash = ?1
                   AND (t.expires_at IS NULL OR t.expires_at > ?2)",
                params![token_hash, Utc::now().to_rfc3339()],
                row_to_user,
            )
            .optional()?;
        if user.is_some() {
            let _ = self.conn.execute(
                "UPDATE api_tokens SET last_used_at = ?1 WHERE token_hash = ?2",
                params![Utc::now().to_rfc3339(), token_hash],
            );
        }
        Ok(user)
    }

    pub fn find_user_by_ssh_fingerprint(&self, fingerprint: &str) -> Result<Option<User>> {
        let user = self
            .conn
            .query_row(
                "SELECT u.id, u.username, u.display_name, u.role, u.auth_provider, u.external_subject, u.created_at, u.disabled_at
                 FROM ssh_keys k
                 JOIN users u ON u.id = k.user_id
                 WHERE k.fingerprint = ?1",
                params![fingerprint],
                row_to_user,
            )
            .optional()?;
        Ok(user)
    }

    pub fn create_repository(
        &self,
        owner_id: i64,
        name: &str,
        description: &str,
        default_branch: &str,
        visibility: RepoVisibility,
        license_spdx: Option<&str>,
    ) -> Result<Repository> {
        validate_slug(name)?;
        validate_slug(default_branch)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO repositories (owner_id, name, description, default_branch, visibility, license_spdx, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                owner_id,
                name,
                description,
                default_branch,
                visibility.as_str(),
                license_spdx,
                now,
                now
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(Repository {
            id,
            owner_id,
            name: name.to_string(),
            description: description.to_string(),
            default_branch: default_branch.to_string(),
            visibility,
            license_spdx: license_spdx.map(str::to_string),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn get_repository_by_owner_and_name(
        &self,
        owner_username: &str,
        repo_name: &str,
    ) -> Result<Option<Repository>> {
        let repo = self
            .conn
            .query_row(
                "SELECT r.id, r.owner_id, r.name, r.description, r.default_branch, r.visibility, r.license_spdx, r.created_at, r.updated_at
                 FROM repositories r
                 JOIN users u ON u.id = r.owner_id
                 WHERE u.username = ?1 AND r.name = ?2",
                params![owner_username, repo_name],
                row_to_repo,
            )
            .optional()?;
        Ok(repo)
    }

    pub fn list_repositories_with_owners(&self) -> Result<Vec<(String, Repository)>> {
        let mut stmt = self.conn.prepare(
            "SELECT u.username, r.id, r.owner_id, r.name, r.description, r.default_branch, r.visibility, r.license_spdx, r.created_at, r.updated_at
             FROM repositories r
             JOIN users u ON u.id = r.owner_id
             ORDER BY r.id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let owner: String = row.get(0)?;
            let vis_raw: String = row.get(6)?;
            Ok((
                owner,
                Repository {
                    id: row.get(1)?,
                    owner_id: row.get(2)?,
                    name: row.get(3)?,
                    description: row.get(4)?,
                    default_branch: row.get(5)?,
                    visibility: parse_visibility(&vis_raw),
                    license_spdx: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                },
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_repositories(&self) -> Result<Vec<Repository>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, owner_id, name, description, default_branch, visibility, license_spdx, created_at, updated_at
             FROM repositories ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], row_to_repo)?;
        let mut repos = Vec::new();
        for row in rows {
            repos.push(row?);
        }
        Ok(repos)
    }

    pub fn delete_repository(&self, repo_id: i64) -> Result<bool> {
        let deleted = self
            .conn
            .execute("DELETE FROM repositories WHERE id = ?1", params![repo_id])?;
        Ok(deleted > 0)
    }

    pub fn create_experiment(
        &self,
        repo_id: i64,
        slug: &str,
        title: &str,
        author_id: i64,
        base_ref: &str,
        harness_cmd: Option<&str>,
    ) -> Result<Experiment> {
        let petri_ref = petri_ref_name(slug)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO experiments (repo_id, slug, title, author_id, base_ref, petri_ref, status, harness_cmd, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                repo_id,
                slug,
                title,
                author_id,
                base_ref,
                petri_ref,
                ExperimentStatus::Active.as_str(),
                harness_cmd,
                now,
                now
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(Experiment {
            id,
            repo_id,
            slug: slug.to_string(),
            title: title.to_string(),
            author_id,
            base_ref: base_ref.to_string(),
            petri_ref,
            status: ExperimentStatus::Active,
            harness_cmd: harness_cmd.map(str::to_string),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn create_nudge(
        &self,
        repo_id: i64,
        title: &str,
        body_md: &str,
        author_id: i64,
        target_branch: &str,
    ) -> Result<Nudge> {
        validate_slug(target_branch)?;
        let next_number: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(number), 0) + 1 FROM nudges WHERE repo_id = ?1",
            params![repo_id],
            |row| row.get(0),
        )?;
        let source_ref = nudge_ref_name(next_number)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO nudges (repo_id, number, title, body_md, author_id, source_ref, target_branch, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                repo_id,
                next_number,
                title,
                body_md,
                author_id,
                source_ref,
                target_branch,
                NudgeStatus::Open.as_str(),
                now,
                now
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(Nudge {
            id,
            repo_id,
            number: next_number,
            title: title.to_string(),
            body_md: body_md.to_string(),
            author_id,
            source_ref,
            target_branch: target_branch.to_string(),
            status: NudgeStatus::Open,
            welded_commit_oid: None,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn list_experiments(&self, repo_id: i64) -> Result<Vec<Experiment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, repo_id, slug, title, author_id, base_ref, petri_ref, status, harness_cmd, created_at, updated_at
             FROM experiments WHERE repo_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![repo_id], row_to_experiment)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_experiment_by_slug(&self, repo_id: i64, slug: &str) -> Result<Option<Experiment>> {
        let exp = self
            .conn
            .query_row(
                "SELECT id, repo_id, slug, title, author_id, base_ref, petri_ref, status, harness_cmd, created_at, updated_at
                 FROM experiments WHERE repo_id = ?1 AND slug = ?2",
                params![repo_id, slug],
                row_to_experiment,
            )
            .optional()?;
        Ok(exp)
    }

    pub fn mark_experiment_flushed(&self, repo_id: i64, slug: &str) -> Result<bool> {
        let updated = self.conn.execute(
            "UPDATE experiments SET status = 'flushed', updated_at = ?1 WHERE repo_id = ?2 AND slug = ?3",
            params![Utc::now().to_rfc3339(), repo_id, slug],
        )?;
        Ok(updated > 0)
    }

    pub fn list_nudges(&self, repo_id: i64) -> Result<Vec<Nudge>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, repo_id, number, title, body_md, author_id, source_ref, target_branch, status, welded_commit_oid, created_at, updated_at
             FROM nudges WHERE repo_id = ?1 ORDER BY number ASC",
        )?;
        let rows = stmt.query_map(params![repo_id], row_to_nudge)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_nudge_by_number(&self, repo_id: i64, number: i64) -> Result<Option<Nudge>> {
        let nudge = self
            .conn
            .query_row(
                "SELECT id, repo_id, number, title, body_md, author_id, source_ref, target_branch, status, welded_commit_oid, created_at, updated_at
                 FROM nudges WHERE repo_id = ?1 AND number = ?2",
                params![repo_id, number],
                row_to_nudge,
            )
            .optional()?;
        Ok(nudge)
    }

    pub fn mark_nudge_welded(&self, repo_id: i64, number: i64, commit_oid: &str) -> Result<bool> {
        let updated = self.conn.execute(
            "UPDATE nudges SET status = 'welded', welded_commit_oid = ?1, updated_at = ?2 WHERE repo_id = ?3 AND number = ?4",
            params![commit_oid, Utc::now().to_rfc3339(), repo_id, number],
        )?;
        Ok(updated > 0)
    }

    pub fn mark_nudge_flushed(&self, repo_id: i64, number: i64) -> Result<bool> {
        let updated = self.conn.execute(
            "UPDATE nudges SET status = 'flushed', updated_at = ?1 WHERE repo_id = ?2 AND number = ?3",
            params![Utc::now().to_rfc3339(), repo_id, number],
        )?;
        Ok(updated > 0)
    }

    pub fn create_experiment_run(
        &self,
        experiment_id: i64,
        commit_oid: &str,
        runner_kind: &str,
        memory_limit_mb: i64,
        timeout_secs: i64,
    ) -> Result<i64> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO experiment_runs (experiment_id, commit_oid, runner_kind, status, memory_limit_mb, timeout_secs, started_at)
             VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6)",
            params![
                experiment_id,
                commit_oid,
                runner_kind,
                memory_limit_mb,
                timeout_secs,
                now
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish_experiment_run(
        &self,
        run_id: i64,
        status: &str,
        exit_code: Option<i32>,
        stdout_excerpt: &str,
        stderr_excerpt: &str,
        duration_ms: i64,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "UPDATE experiment_runs
             SET status = ?1, exit_code = ?2, stdout_excerpt = ?3, stderr_excerpt = ?4, duration_ms = ?5, finished_at = ?6
             WHERE id = ?7",
            params![
                status,
                exit_code,
                stdout_excerpt,
                stderr_excerpt,
                duration_ms,
                now,
                run_id
            ],
        )?;
        Ok(())
    }

    pub fn list_experiment_runs(&self, experiment_id: i64) -> Result<Vec<ExperimentRun>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, experiment_id, commit_oid, runner_kind, status, exit_code, stdout_excerpt, stderr_excerpt, duration_ms, memory_limit_mb, timeout_secs, started_at, finished_at
             FROM experiment_runs WHERE experiment_id = ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![experiment_id], |row| {
            Ok(ExperimentRun {
                id: row.get(0)?,
                experiment_id: row.get(1)?,
                commit_oid: row.get(2)?,
                runner_kind: row.get(3)?,
                status: row.get(4)?,
                exit_code: row.get(5)?,
                stdout_excerpt: row.get(6)?,
                stderr_excerpt: row.get(7)?,
                duration_ms: row.get(8)?,
                memory_limit_mb: row.get(9)?,
                timeout_secs: row.get(10)?,
                started_at: row.get(11)?,
                finished_at: row.get(12)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn find_stuck_experiment_runs(&self) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM experiment_runs WHERE status = 'running'")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn mark_experiment_run_timed_out(&self, run_id: i64) -> Result<bool> {
        let updated = self.conn.execute(
            "UPDATE experiment_runs
             SET status = 'timed_out', stderr_excerpt = 'marked timed_out by plunger', finished_at = ?1
             WHERE id = ?2 AND status = 'running'",
            params![Utc::now().to_rfc3339(), run_id],
        )?;
        Ok(updated > 0)
    }

    pub fn record_license_audit(
        &self,
        repo_id: i64,
        commit_oid: &str,
        declared_spdx: Option<&str>,
        status: AuditStatus,
        findings_json: &str,
    ) -> Result<LicenseAudit> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO license_audits (repo_id, commit_oid, declared_spdx, status, findings_json, checked_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                repo_id,
                commit_oid,
                declared_spdx,
                status.as_str(),
                findings_json,
                now
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(LicenseAudit {
            id,
            repo_id,
            commit_oid: commit_oid.to_string(),
            declared_spdx: declared_spdx.map(str::to_string),
            status,
            findings_json: findings_json.to_string(),
            checked_at: now,
        })
    }

    pub fn latest_license_audit(&self, repo_id: i64) -> Result<Option<LicenseAudit>> {
        let audit = self
            .conn
            .query_row(
                "SELECT id, repo_id, commit_oid, declared_spdx, status, findings_json, checked_at
                 FROM license_audits WHERE repo_id = ?1 ORDER BY id DESC LIMIT 1",
                params![repo_id],
                |row| {
                    let status_raw: String = row.get(4)?;
                    Ok(LicenseAudit {
                        id: row.get(0)?,
                        repo_id: row.get(1)?,
                        commit_oid: row.get(2)?,
                        declared_spdx: row.get(3)?,
                        status: parse_audit_status(&status_raw),
                        findings_json: row.get(5)?,
                        checked_at: row.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(audit)
    }

    pub fn count_blobs(&self) -> Result<i64> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM blobs", [], |row| row.get(0))?;
        Ok(count)
    }

    pub fn record_snapshot(
        &self,
        id: &str,
        target_name: &str,
        snapshot_path: &str,
        db_sha256: &str,
        bundle_count: i64,
        status: &str,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO snapshots (id, target_name, snapshot_path, db_sha256, bundle_count, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                target_name,
                snapshot_path,
                db_sha256,
                bundle_count,
                status,
                now
            ],
        )?;
        Ok(())
    }

    pub fn list_snapshots(&self) -> Result<Vec<SnapshotRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, target_name, snapshot_path, db_sha256, bundle_count, status, created_at, synced_at
             FROM snapshots ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SnapshotRecord {
                id: row.get(0)?,
                target_name: row.get(1)?,
                snapshot_path: row.get(2)?,
                db_sha256: row.get(3)?,
                bundle_count: row.get(4)?,
                status: row.get(5)?,
                created_at: row.get(6)?,
                synced_at: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn upsert_oidc_user(
        &self,
        external_subject: &str,
        preferred_username: &str,
        display_name: &str,
        role: UserRole,
    ) -> Result<User> {
        if let Some(existing) = self
            .conn
            .query_row(
                "SELECT id, username, display_name, role, auth_provider, external_subject, created_at, disabled_at
                 FROM users WHERE auth_provider = 'google_oidc' AND external_subject = ?1",
                params![external_subject],
                row_to_user,
            )
            .optional()?
        {
            return Ok(existing);
        }

        // Ensure unique username slug
        let mut candidate = preferred_username.to_string();
        let mut suffix = 2_u32;
        while self.get_user_by_username(&candidate)?.is_some() {
            candidate = format!("{preferred_username}-{suffix}");
            suffix += 1;
        }
        validate_slug(&candidate)?;

        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO users (username, display_name, role, auth_provider, external_subject, created_at)
             VALUES (?1, ?2, ?3, 'google_oidc', ?4, ?5)",
            params![candidate, display_name, role.as_str(), external_subject, now],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(User {
            id,
            username: candidate,
            display_name: display_name.to_string(),
            role,
            auth_provider: AuthProviderKind::GoogleOidc,
            external_subject: Some(external_subject.to_string()),
            created_at: now,
            disabled_at: None,
        })
    }

    pub fn upsert_user_backup_config(
        &self,
        user_id: i64,
        provider: &str,
        drive_folder_name: &str,
        remote_target: Option<&str>,
        auto_backup_enabled: bool,
    ) -> Result<UserBackupConfig> {
        let now = Utc::now().to_rfc3339();
        let enabled_int: i64 = i64::from(auto_backup_enabled);
        self.conn.execute(
            "INSERT INTO user_backup_configs (user_id, provider, drive_folder_name, remote_target, auto_backup_enabled, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(user_id) DO UPDATE SET
               provider = excluded.provider,
               drive_folder_name = excluded.drive_folder_name,
               remote_target = excluded.remote_target,
               auto_backup_enabled = excluded.auto_backup_enabled,
               updated_at = excluded.updated_at",
            params![
                user_id,
                provider,
                drive_folder_name,
                remote_target,
                enabled_int,
                now
            ],
        )?;
        Ok(UserBackupConfig {
            user_id,
            provider: provider.to_string(),
            drive_folder_name: drive_folder_name.to_string(),
            remote_target: remote_target.map(str::to_string),
            auto_backup_enabled,
            last_backup_at: None,
            updated_at: now,
        })
    }

    pub fn get_user_backup_config(&self, user_id: i64) -> Result<Option<UserBackupConfig>> {
        let cfg = self
            .conn
            .query_row(
                "SELECT user_id, provider, drive_folder_name, remote_target, auto_backup_enabled, last_backup_at, updated_at
                 FROM user_backup_configs WHERE user_id = ?1",
                params![user_id],
                |row| {
                    let enabled: i64 = row.get(4)?;
                    Ok(UserBackupConfig {
                        user_id: row.get(0)?,
                        provider: row.get(1)?,
                        drive_folder_name: row.get(2)?,
                        remote_target: row.get(3)?,
                        auto_backup_enabled: enabled != 0,
                        last_backup_at: row.get(5)?,
                        updated_at: row.get(6)?,
                    })
                },
            )
            .optional()?;
        Ok(cfg)
    }
}

fn parse_audit_status(raw: &str) -> AuditStatus {
    match raw {
        "pass" => AuditStatus::Pass,
        "warn" => AuditStatus::Warn,
        _ => AuditStatus::Fail,
    }
}

fn row_to_user(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    let role_raw: String = row.get(3)?;
    let provider_raw: String = row.get(4)?;
    Ok(User {
        id: row.get(0)?,
        username: row.get(1)?,
        display_name: row.get(2)?,
        role: parse_user_role(&role_raw),
        auth_provider: parse_auth_provider(&provider_raw),
        external_subject: row.get(5)?,
        created_at: row.get(6)?,
        disabled_at: row.get(7)?,
    })
}

fn row_to_repo(row: &rusqlite::Row<'_>) -> rusqlite::Result<Repository> {
    let vis_raw: String = row.get(5)?;
    Ok(Repository {
        id: row.get(0)?,
        owner_id: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        default_branch: row.get(4)?,
        visibility: parse_visibility(&vis_raw),
        license_spdx: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn row_to_experiment(row: &rusqlite::Row<'_>) -> rusqlite::Result<Experiment> {
    let status_raw: String = row.get(7)?;
    Ok(Experiment {
        id: row.get(0)?,
        repo_id: row.get(1)?,
        slug: row.get(2)?,
        title: row.get(3)?,
        author_id: row.get(4)?,
        base_ref: row.get(5)?,
        petri_ref: row.get(6)?,
        status: parse_experiment_status(&status_raw),
        harness_cmd: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

fn row_to_nudge(row: &rusqlite::Row<'_>) -> rusqlite::Result<Nudge> {
    let status_raw: String = row.get(8)?;
    Ok(Nudge {
        id: row.get(0)?,
        repo_id: row.get(1)?,
        number: row.get(2)?,
        title: row.get(3)?,
        body_md: row.get(4)?,
        author_id: row.get(5)?,
        source_ref: row.get(6)?,
        target_branch: row.get(7)?,
        status: parse_nudge_status(&status_raw),
        welded_commit_oid: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn parse_experiment_status(raw: &str) -> ExperimentStatus {
    match raw {
        "welded" => ExperimentStatus::Welded,
        "flushed" => ExperimentStatus::Flushed,
        _ => ExperimentStatus::Active,
    }
}

fn parse_nudge_status(raw: &str) -> NudgeStatus {
    match raw {
        "welded" => NudgeStatus::Welded,
        "closed" => NudgeStatus::Closed,
        "flushed" => NudgeStatus::Flushed,
        _ => NudgeStatus::Open,
    }
}

fn parse_user_role(raw: &str) -> UserRole {
    match raw {
        "admin" => UserRole::Admin,
        _ => UserRole::Member,
    }
}

fn parse_auth_provider(raw: &str) -> AuthProviderKind {
    match raw {
        "google_oidc" => AuthProviderKind::GoogleOidc,
        _ => AuthProviderKind::Local,
    }
}

fn parse_visibility(raw: &str) -> RepoVisibility {
    match raw {
        "tailnet" => RepoVisibility::Tailnet,
        _ => RepoVisibility::Private,
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn migrations_apply_idempotently_and_reach_latest_version() {
        let dir = TempDir::new().expect("tempdir");
        let db_path = dir.path().join("skithus.db");

        let store = Store::open(&db_path).expect("first open");
        assert_eq!(
            store.schema_version().expect("version"),
            migrations::latest_schema_version()
        );
        drop(store);

        let reopened = Store::open(&db_path).expect("second open");
        assert_eq!(
            reopened.schema_version().expect("version"),
            migrations::latest_schema_version()
        );
    }

    #[test]
    fn creates_user_repo_experiment_and_nudge_with_literal_refs() {
        let store = Store::open_in_memory().expect("in-memory store");
        let user = store
            .create_user(
                "jonas",
                "Jonas",
                UserRole::Admin,
                AuthProviderKind::Local,
                None,
            )
            .expect("create user");
        let fetched = store
            .get_user_by_username("jonas")
            .expect("query user")
            .expect("user exists");
        assert_eq!(fetched.id, user.id);

        let repo = store
            .create_repository(
                user.id,
                "skithus",
                "Personal forge",
                "main",
                RepoVisibility::Tailnet,
                Some(crate::DEFAULT_LICENSE_SPDX),
            )
            .expect("create repo");
        assert_eq!(store.list_repositories().expect("list repos").len(), 1);

        let exp = store
            .create_experiment(
                repo.id,
                "try-k8s-runner",
                "Test K8s harness",
                user.id,
                "refs/heads/main",
                Some("pytest -q"),
            )
            .expect("create experiment");
        assert_eq!(exp.petri_ref, "refs/petri/try-k8s-runner");

        let n1 = store
            .create_nudge(repo.id, "Fix docs", "Small typo fix", user.id, "main")
            .expect("nudge 1");
        let n2 = store
            .create_nudge(repo.id, "Add metric", "Counts runs", user.id, "main")
            .expect("nudge 2");
        assert_eq!(n1.number, 1);
        assert_eq!(n1.source_ref, "refs/nudges/1");
        assert_eq!(n2.number, 2);
        assert_eq!(n2.source_ref, "refs/nudges/2");
    }

    #[test]
    fn vacuum_into_produces_valid_independent_snapshot() {
        let dir = TempDir::new().expect("tempdir");
        let live_path = dir.path().join("live").join("skithus.db");
        let snap_path = dir.path().join("snapshots").join("snap-001.db");

        let store = Store::open(&live_path).expect("open live db");
        store
            .create_user(
                "alice",
                "Alice",
                UserRole::Member,
                AuthProviderKind::Local,
                None,
            )
            .expect("insert user");

        store.vacuum_into(&snap_path).expect("vacuum into snapshot");
        assert!(snap_path.exists());

        // Refuses accidental overwrite
        assert!(store.vacuum_into(&snap_path).is_err());

        // Snapshot opens cleanly and preserves committed data
        let restored = Store::open(&snap_path).expect("open snapshot");
        let alice = restored
            .get_user_by_username("alice")
            .expect("query snapshot")
            .expect("alice present");
        assert_eq!(alice.display_name, "Alice");
    }
}
