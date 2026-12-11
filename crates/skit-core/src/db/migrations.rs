use chrono::Utc;
use rusqlite::{Connection, params};

use crate::error::Result;

struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_initial_schema",
        sql: r"
CREATE TABLE users (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    username         TEXT    NOT NULL UNIQUE,
    display_name     TEXT    NOT NULL,
    role             TEXT    NOT NULL CHECK (role IN ('admin', 'member')),
    auth_provider    TEXT    NOT NULL CHECK (auth_provider IN ('local', 'google_oidc')),
    external_subject TEXT,
    password_hash    TEXT,
    created_at       TEXT    NOT NULL,
    disabled_at      TEXT
);

CREATE TABLE invites (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    code_hash   TEXT    NOT NULL UNIQUE,
    created_by  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    max_uses    INTEGER NOT NULL DEFAULT 1 CHECK (max_uses > 0),
    uses        INTEGER NOT NULL DEFAULT 0 CHECK (uses >= 0),
    expires_at  TEXT,
    created_at  TEXT    NOT NULL
);

CREATE TABLE api_tokens (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name         TEXT    NOT NULL,
    token_hash   TEXT    NOT NULL UNIQUE,
    scopes       TEXT    NOT NULL DEFAULT 'read,write',
    last_used_at TEXT,
    expires_at   TEXT,
    created_at   TEXT    NOT NULL
);

CREATE TABLE ssh_keys (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title       TEXT    NOT NULL,
    public_key  TEXT    NOT NULL,
    fingerprint TEXT    NOT NULL UNIQUE,
    created_at  TEXT    NOT NULL
);

CREATE TABLE repositories (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name           TEXT    NOT NULL,
    description    TEXT    NOT NULL DEFAULT '',
    default_branch TEXT    NOT NULL DEFAULT 'main',
    visibility     TEXT    NOT NULL CHECK (visibility IN ('private', 'tailnet')),
    license_spdx   TEXT,
    created_at     TEXT    NOT NULL,
    updated_at     TEXT    NOT NULL,
    UNIQUE(owner_id, name)
);

CREATE TABLE experiments (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    repo_id     INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    slug        TEXT    NOT NULL,
    title       TEXT    NOT NULL,
    author_id   INTEGER NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    base_ref    TEXT    NOT NULL,
    petri_ref   TEXT    NOT NULL,
    status      TEXT    NOT NULL CHECK (status IN ('active', 'welded', 'flushed')),
    harness_cmd TEXT,
    created_at  TEXT    NOT NULL,
    updated_at  TEXT    NOT NULL,
    UNIQUE(repo_id, slug)
);

CREATE TABLE experiment_runs (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    experiment_id   INTEGER NOT NULL REFERENCES experiments(id) ON DELETE CASCADE,
    commit_oid      TEXT    NOT NULL,
    runner_kind     TEXT    NOT NULL CHECK (runner_kind IN ('bwrap', 'kubernetes')),
    status          TEXT    NOT NULL CHECK (status IN ('queued', 'running', 'passed', 'failed', 'timed_out', 'cancelled')),
    exit_code       INTEGER,
    stdout_excerpt  TEXT    NOT NULL DEFAULT '',
    stderr_excerpt  TEXT    NOT NULL DEFAULT '',
    duration_ms     INTEGER,
    memory_limit_mb INTEGER NOT NULL,
    timeout_secs    INTEGER NOT NULL,
    started_at      TEXT    NOT NULL,
    finished_at     TEXT
);

CREATE TABLE nudges (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    repo_id           INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    number            INTEGER NOT NULL CHECK (number > 0),
    title             TEXT    NOT NULL,
    body_md           TEXT    NOT NULL DEFAULT '',
    author_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    source_ref        TEXT    NOT NULL,
    target_branch     TEXT    NOT NULL,
    status            TEXT    NOT NULL CHECK (status IN ('open', 'welded', 'closed', 'flushed')),
    welded_commit_oid TEXT,
    created_at        TEXT    NOT NULL,
    updated_at        TEXT    NOT NULL,
    UNIQUE(repo_id, number)
);

CREATE TABLE license_audits (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    repo_id       INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    commit_oid    TEXT    NOT NULL,
    declared_spdx TEXT,
    status        TEXT    NOT NULL CHECK (status IN ('pass', 'warn', 'fail')),
    findings_json TEXT    NOT NULL DEFAULT '[]',
    checked_at    TEXT    NOT NULL
);

CREATE TABLE blobs (
    sha256        TEXT    PRIMARY KEY,
    repo_id       INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    logical_path  TEXT    NOT NULL,
    size_bytes    INTEGER NOT NULL CHECK (size_bytes >= 0),
    media_type    TEXT    NOT NULL DEFAULT 'application/octet-stream',
    remote_target TEXT,
    uploaded_at   TEXT    NOT NULL
);

CREATE TABLE snapshots (
    id            TEXT    PRIMARY KEY,
    target_name   TEXT    NOT NULL,
    snapshot_path TEXT    NOT NULL,
    db_sha256     TEXT    NOT NULL,
    bundle_count  INTEGER NOT NULL CHECK (bundle_count >= 0),
    status        TEXT    NOT NULL CHECK (status IN ('created', 'synced', 'verified', 'failed')),
    created_at    TEXT    NOT NULL,
    synced_at     TEXT
);

CREATE INDEX idx_repositories_owner ON repositories(owner_id);
CREATE INDEX idx_experiments_repo ON experiments(repo_id);
CREATE INDEX idx_experiment_runs_exp ON experiment_runs(experiment_id);
CREATE INDEX idx_nudges_repo_status ON nudges(repo_id, status);
CREATE INDEX idx_license_audits_repo ON license_audits(repo_id, checked_at);
CREATE INDEX idx_blobs_repo ON blobs(repo_id);
",
    },
    Migration {
        version: 2,
        name: "0002_allow_systemd_runner",
        sql: r"
CREATE TABLE experiment_runs_new (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    experiment_id   INTEGER NOT NULL REFERENCES experiments(id) ON DELETE CASCADE,
    commit_oid      TEXT    NOT NULL,
    runner_kind     TEXT    NOT NULL CHECK (runner_kind IN ('systemd', 'bwrap', 'kubernetes')),
    status          TEXT    NOT NULL CHECK (status IN ('queued', 'running', 'passed', 'failed', 'timed_out', 'cancelled')),
    exit_code       INTEGER,
    stdout_excerpt  TEXT    NOT NULL DEFAULT '',
    stderr_excerpt  TEXT    NOT NULL DEFAULT '',
    duration_ms     INTEGER,
    memory_limit_mb INTEGER NOT NULL,
    timeout_secs    INTEGER NOT NULL,
    started_at      TEXT    NOT NULL,
    finished_at     TEXT
);
INSERT INTO experiment_runs_new SELECT * FROM experiment_runs;
DROP TABLE experiment_runs;
ALTER TABLE experiment_runs_new RENAME TO experiment_runs;
CREATE INDEX idx_experiment_runs_exp ON experiment_runs(experiment_id);
",
    },
    Migration {
        version: 3,
        name: "0003_user_drive_backups",
        sql: r"
CREATE TABLE user_backup_configs (
    user_id             INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    provider            TEXT    NOT NULL CHECK (provider IN ('google_drive', 'rclone', 'rsync')),
    drive_folder_name   TEXT    NOT NULL DEFAULT 'SkitHus-Backups',
    remote_target       TEXT,
    auto_backup_enabled INTEGER NOT NULL DEFAULT 1 CHECK (auto_backup_enabled IN (0, 1)),
    last_backup_at      TEXT,
    updated_at          TEXT    NOT NULL
);

CREATE INDEX idx_users_external_subject ON users(auth_provider, external_subject);
",
    },
];

pub fn apply_migrations(conn: &mut Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            name       TEXT    NOT NULL,
            applied_at TEXT    NOT NULL
        );",
    )?;

    let current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;

    for migration in MIGRATIONS {
        if migration.version <= current {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(migration.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![migration.version, migration.name, Utc::now().to_rfc3339()],
        )?;
        tx.commit()?;
    }

    Ok(())
}

pub fn latest_schema_version() -> i64 {
    MIGRATIONS.last().map_or(0, |m| m.version)
}
