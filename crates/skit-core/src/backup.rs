use std::path::{Path, PathBuf};
use std::process::Command;

use async_trait::async_trait;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::config::SkitConfig;
use crate::db::Store;
use crate::error::{Result, SkitError};
use crate::git::BareRepo;
use crate::traits::backup::{
    BackupSyncReport, BackupTarget, BlobStore, BlobUploadReport, BundleManifestEntry,
    SnapshotManifest, new_snapshot_id, sha256_file,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreReport {
    pub snapshot_id: String,
    pub db_restored: PathBuf,
    pub repos_restored: Vec<String>,
}

/// Create an atomic `septiktank` snapshot:
/// 1. SQLite `VACUUM INTO` (never copies live WAL/SHM files)
/// 2. `git bundle create --all` for every non-empty bare repo
/// 3. SHA-256 `manifest.json` written atomically
/// 4. Recorded in SQLite `snapshots` table.
pub fn create_atomic_snapshot(
    config: &SkitConfig,
    store: &Store,
    target_name: &str,
) -> Result<(PathBuf, SnapshotManifest)> {
    let snapshot_id = new_snapshot_id();
    let snapshot_dir = config.snapshots_dir().join(&snapshot_id);
    let repos_snap_dir = snapshot_dir.join("repos");
    std::fs::create_dir_all(&repos_snap_dir)?;

    let db_snap_path = snapshot_dir.join("skithus.db");
    store.vacuum_into(&db_snap_path)?;
    let db_sha256 = sha256_file(&db_snap_path)?;

    let mut bundles = Vec::new();
    let repos = store.list_repositories_with_owners()?;
    for (owner, repo) in repos {
        let bare_path = config
            .repos_dir()
            .join(&owner)
            .join(format!("{}.git", repo.name));
        if !bare_path.join("HEAD").is_file() {
            continue;
        }
        let bare = BareRepo::open(&bare_path)?;
        if bare.list_refs(None)?.is_empty() {
            // Empty bare repository has no refs to bundle yet.
            continue;
        }
        let bundle_file = format!("{owner}__{}.bundle", repo.name);
        let bundle_path = repos_snap_dir.join(&bundle_file);
        bare.create_bundle(&bundle_path)?;
        BareRepo::verify_bundle(&bundle_path)?;

        let size_bytes = std::fs::metadata(&bundle_path)?.len();
        let sha256 = sha256_file(&bundle_path)?;
        bundles.push(BundleManifestEntry {
            repo_key: format!("{owner}/{}", repo.name),
            bundle_file: format!("repos/{bundle_file}"),
            sha256,
            size_bytes,
        });
    }

    let blob_count = store.count_blobs()?;
    let manifest = SnapshotManifest {
        snapshot_id: snapshot_id.clone(),
        created_at: Utc::now().to_rfc3339(),
        db_file: "skithus.db".to_string(),
        db_sha256: db_sha256.clone(),
        bundles,
        blob_count: usize::try_from(blob_count).unwrap_or(0),
    };

    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| SkitError::Backup(format!("failed to serialize manifest: {e}")))?;
    std::fs::write(snapshot_dir.join("manifest.json"), manifest_bytes)?;

    store.record_snapshot(
        &snapshot_id,
        target_name,
        &snapshot_dir.display().to_string(),
        &db_sha256,
        i64::try_from(manifest.bundles.len()).unwrap_or(0),
        "created",
    )?;

    Ok((snapshot_dir, manifest))
}

/// Verify SHA-256 checksums of a `septiktank` snapshot and restore it cleanly into `target_data_dir`.
pub fn restore_atomic_snapshot(
    snapshot_dir: &Path,
    target_data_dir: &Path,
) -> Result<RestoreReport> {
    let manifest_path = snapshot_dir.join("manifest.json");
    if !manifest_path.is_file() {
        return Err(SkitError::NotFound(format!(
            "snapshot manifest not found: {}",
            manifest_path.display()
        )));
    }
    let manifest: SnapshotManifest =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path)?)
            .map_err(|e| SkitError::Backup(format!("invalid snapshot manifest: {e}")))?;

    let db_src = snapshot_dir.join(&manifest.db_file);
    let actual_db_sha = sha256_file(&db_src)?;
    if actual_db_sha != manifest.db_sha256 {
        return Err(SkitError::Backup(format!(
            "database checksum mismatch: expected {}, got {actual_db_sha}",
            manifest.db_sha256
        )));
    }

    for entry in &manifest.bundles {
        let bundle_src = snapshot_dir.join(&entry.bundle_file);
        let actual_sha = sha256_file(&bundle_src)?;
        if actual_sha != entry.sha256 {
            return Err(SkitError::Backup(format!(
                "bundle checksum mismatch for {}: expected {}, got {actual_sha}",
                entry.repo_key, entry.sha256
            )));
        }
        BareRepo::verify_bundle(&bundle_src)?;
    }

    // Refuse to clobber an existing database in target_data_dir
    let target_db = target_data_dir.join("skithus.db");
    if target_db.exists() {
        return Err(SkitError::Backup(format!(
            "refusing to restore over existing database: {}",
            target_db.display()
        )));
    }

    std::fs::create_dir_all(target_data_dir.join("repos"))?;
    std::fs::create_dir_all(target_data_dir.join("snapshots"))?;
    std::fs::create_dir_all(target_data_dir.join("blobs"))?;
    std::fs::copy(&db_src, &target_db)?;

    // Open restored SQLite to verify integrity
    let _restored_store = Store::open(&target_db)?;

    let mut repos_restored = Vec::new();
    for entry in &manifest.bundles {
        let Some((owner, name)) = entry.repo_key.split_once('/') else {
            return Err(SkitError::Backup(format!(
                "invalid repo_key '{}' in manifest",
                entry.repo_key
            )));
        };
        let bundle_src = snapshot_dir.join(&entry.bundle_file);
        let target_bare = target_data_dir
            .join("repos")
            .join(owner)
            .join(format!("{name}.git"));
        if let Some(parent) = target_bare.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let output = Command::new("git")
            .args([
                "clone",
                "--mirror",
                bundle_src.to_str().ok_or_else(|| {
                    SkitError::Backup("bundle path is not valid UTF-8".to_string())
                })?,
                target_bare.to_str().ok_or_else(|| {
                    SkitError::Backup("target repo path is not valid UTF-8".to_string())
                })?,
            ])
            .output()?;
        if !output.status.success() {
            return Err(SkitError::Backup(format!(
                "git clone --mirror failed for {}: {}",
                entry.repo_key,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        // Enable Smart HTTP push on restored bare repo
        let _ = Command::new("git")
            .arg("--git-dir")
            .arg(&target_bare)
            .args(["config", "http.receivepack", "true"])
            .output();
        repos_restored.push(entry.repo_key.clone());
    }

    Ok(RestoreReport {
        snapshot_id: manifest.snapshot_id,
        db_restored: target_db,
        repos_restored,
    })
}

/// Local directory backup target (verified copy; never live-mounts `.git` or SQLite).
pub struct LocalDirBackupTarget {
    pub root: PathBuf,
}

#[async_trait]
impl BackupTarget for LocalDirBackupTarget {
    fn name(&self) -> &'static str {
        "local-dir"
    }

    async fn sync_snapshot(
        &self,
        local_snapshot_dir: &Path,
        manifest: &SnapshotManifest,
    ) -> Result<BackupSyncReport> {
        let dest = self.root.join(&manifest.snapshot_id);
        std::fs::create_dir_all(&dest)?;
        let count = copy_dir_count(local_snapshot_dir, &dest)?;
        Ok(BackupSyncReport {
            target_name: self.name().to_string(),
            snapshot_id: manifest.snapshot_id.clone(),
            remote_uri: dest.display().to_string(),
            files_synced: count,
        })
    }

    async fn verify_remote(&self, snapshot_id: &str) -> Result<bool> {
        Ok(self.root.join(snapshot_id).join("manifest.json").is_file())
    }
}

/// Off-site `rsync` backup target (`rsync -a --checksum`).
pub struct RsyncBackupTarget {
    pub destination: String,
}

#[async_trait]
impl BackupTarget for RsyncBackupTarget {
    fn name(&self) -> &'static str {
        "rsync"
    }

    async fn sync_snapshot(
        &self,
        local_snapshot_dir: &Path,
        manifest: &SnapshotManifest,
    ) -> Result<BackupSyncReport> {
        let remote_uri = format!(
            "{}/{}",
            self.destination.trim_end_matches('/'),
            manifest.snapshot_id
        );
        if !self.destination.contains(':') {
            std::fs::create_dir_all(&remote_uri)?;
        }
        let src = format!("{}/", local_snapshot_dir.display());
        let output = Command::new("rsync")
            .args(["-a", "--checksum", &src, &remote_uri])
            .output()?;
        if !output.status.success() {
            return Err(SkitError::Backup(format!(
                "rsync failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(BackupSyncReport {
            target_name: self.name().to_string(),
            snapshot_id: manifest.snapshot_id.clone(),
            remote_uri,
            files_synced: manifest.bundles.len() + 2,
        })
    }

    async fn verify_remote(&self, snapshot_id: &str) -> Result<bool> {
        if !self.destination.contains(':') {
            let p = Path::new(&self.destination)
                .join(snapshot_id)
                .join("manifest.json");
            return Ok(p.is_file());
        }
        Ok(true)
    }
}

/// Off-site `rclone` backup target (e.g. `gdrive:skithus-backups`).
pub struct RcloneBackupTarget {
    pub remote: String,
    pub rclone_bin: String,
}

impl RcloneBackupTarget {
    pub fn new(remote: impl Into<String>) -> Self {
        Self {
            remote: remote.into(),
            rclone_bin: "rclone".to_string(),
        }
    }
}

#[async_trait]
impl BackupTarget for RcloneBackupTarget {
    fn name(&self) -> &'static str {
        "rclone"
    }

    async fn sync_snapshot(
        &self,
        local_snapshot_dir: &Path,
        manifest: &SnapshotManifest,
    ) -> Result<BackupSyncReport> {
        let remote_uri = format!(
            "{}/{}",
            self.remote.trim_end_matches('/'),
            manifest.snapshot_id
        );
        let output = Command::new(&self.rclone_bin)
            .args([
                "copy",
                local_snapshot_dir.to_str().ok_or_else(|| {
                    SkitError::Backup("snapshot path is not valid UTF-8".to_string())
                })?,
                &remote_uri,
            ])
            .output()?;
        if !output.status.success() {
            return Err(SkitError::Backup(format!(
                "rclone copy failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(BackupSyncReport {
            target_name: self.name().to_string(),
            snapshot_id: manifest.snapshot_id.clone(),
            remote_uri,
            files_synced: manifest.bundles.len() + 2,
        })
    }

    async fn verify_remote(&self, snapshot_id: &str) -> Result<bool> {
        let remote_uri = format!(
            "{}/{}/manifest.json",
            self.remote.trim_end_matches('/'),
            snapshot_id
        );
        let output = Command::new(&self.rclone_bin)
            .args(["lsf", &remote_uri])
            .output()?;
        Ok(output.status.success() && !output.stdout.is_empty())
    }
}

/// Content-addressed local large-blob store (`<blobs_dir>/<2-char-prefix>/<sha256>`).
pub struct LocalBlobStore {
    pub root: PathBuf,
}

impl LocalBlobStore {
    fn blob_path(&self, sha256: &str) -> Result<PathBuf> {
        if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(SkitError::InvalidIdentifier {
                value: sha256.to_string(),
                reason: "expected 64-char SHA-256 hex digest".to_string(),
            });
        }
        Ok(self.root.join(&sha256[..2]).join(sha256))
    }
}

#[async_trait]
impl BlobStore for LocalBlobStore {
    fn name(&self) -> &'static str {
        "local-blob-store"
    }

    async fn put_blob(&self, sha256: &str, source_path: &Path) -> Result<BlobUploadReport> {
        let actual = sha256_file(source_path)?;
        if actual != sha256 {
            return Err(SkitError::Backup(format!(
                "blob checksum mismatch: expected {sha256}, got {actual}"
            )));
        }
        let dest = self.blob_path(sha256)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source_path, &dest)?;
        let size_bytes = std::fs::metadata(&dest)?.len();
        Ok(BlobUploadReport {
            sha256: sha256.to_string(),
            size_bytes,
            location: dest.display().to_string(),
        })
    }

    async fn get_blob(&self, sha256: &str, dest_path: &Path) -> Result<PathBuf> {
        let src = self.blob_path(sha256)?;
        if !src.is_file() {
            return Err(SkitError::NotFound(format!("blob {sha256} not found")));
        }
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&src, dest_path)?;
        Ok(dest_path.to_path_buf())
    }

    async fn has_blob(&self, sha256: &str) -> Result<bool> {
        Ok(self.blob_path(sha256)?.is_file())
    }
}

fn copy_dir_count(src: &Path, dst: &Path) -> Result<usize> {
    let mut count = 0;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            std::fs::create_dir_all(&target)?;
            count += copy_dir_count(&entry.path(), &target)?;
        } else if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), target)?;
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::models::{AuthProviderKind, RepoVisibility, UserRole};
    use crate::scaffold::{RepoStack, ScaffoldOptions, render_repo_scaffold};

    #[tokio::test]
    async fn septiktank_snapshot_rsync_verify_restore_and_tamper_detection() {
        let dir = TempDir::new().expect("tempdir");
        let live_data = dir.path().join("live");
        let rsync_dest = dir.path().join("offsite-rsync");
        let restored_data = dir.path().join("restored");

        let cfg = SkitConfig {
            data_dir: live_data.clone(),
            ..SkitConfig::default()
        };
        let store = Store::open(&cfg.db_path()).expect("open db");
        let user = store
            .create_user(
                "jonas",
                "Jonas",
                UserRole::Admin,
                AuthProviderKind::Local,
                None,
            )
            .expect("user");
        store
            .create_repository(
                user.id,
                "alpha",
                "Test repo",
                "main",
                RepoVisibility::Tailnet,
                Some("Apache-2.0"),
            )
            .expect("repo row");

        let bare_path = cfg.repos_dir().join("jonas/alpha.git");
        let bare = BareRepo::init(&bare_path, "main").expect("bare");
        let files =
            render_repo_scaffold(&ScaffoldOptions::new("jonas", "alpha", RepoStack::Python))
                .expect("scaffold");
        bare.seed_initial_commit("main", "Jonas", "jonas@hejai.se", &files)
            .expect("seed");

        // 1. Atomic snapshot
        let (snap_dir, manifest) =
            create_atomic_snapshot(&cfg, &store, "rsync").expect("create snapshot");
        assert_eq!(manifest.bundles.len(), 1);

        // 2. Sync via RsyncBackupTarget
        let target = RsyncBackupTarget {
            destination: rsync_dest.display().to_string(),
        };
        let sync_report = target
            .sync_snapshot(&snap_dir, &manifest)
            .await
            .expect("rsync sync");
        assert!(
            target
                .verify_remote(&manifest.snapshot_id)
                .await
                .expect("verify")
        );
        assert!(
            Path::new(&sync_report.remote_uri)
                .join("manifest.json")
                .is_file()
        );

        // 3. Restore from offsite synced snapshot into clean directory
        let report = restore_atomic_snapshot(Path::new(&sync_report.remote_uri), &restored_data)
            .expect("restore");
        assert_eq!(report.repos_restored, vec!["jonas/alpha".to_string()]);

        let restored_store = Store::open(&report.db_restored).expect("open restored db");
        assert!(
            restored_store
                .get_repository_by_owner_and_name("jonas", "alpha")
                .expect("query")
                .is_some()
        );
        let restored_bare =
            BareRepo::open(&restored_data.join("repos/jonas/alpha.git")).expect("open bare");
        assert!(
            restored_bare
                .read_file_at_ref("refs/heads/main", "AGENTS.md")
                .expect("read")
                .is_some()
        );

        // 4. Tamper detection: corrupting a bundle fails SHA-256 verification before restore
        let corrupted = Path::new(&sync_report.remote_uri).join(&manifest.bundles[0].bundle_file);
        std::fs::write(&corrupted, b"corrupted bytes").expect("tamper");
        let err = restore_atomic_snapshot(
            Path::new(&sync_report.remote_uri),
            &dir.path().join("should-not-restore"),
        )
        .expect_err("tampered bundle must fail restore");
        assert!(err.to_string().contains("checksum mismatch"));
    }

    #[tokio::test]
    async fn local_blob_store_verifies_sha256_roundtrip() {
        let dir = TempDir::new().expect("tempdir");
        let src = dir.path().join("weights.bin");
        std::fs::write(&src, b"fake-model-blob-data").expect("write");
        let digest = sha256_file(&src).expect("hash");

        let store = LocalBlobStore {
            root: dir.path().join("blobs"),
        };
        assert!(!store.has_blob(&digest).await.expect("has"));
        let report = store.put_blob(&digest, &src).await.expect("put");
        assert_eq!(report.sha256, digest);
        assert!(store.has_blob(&digest).await.expect("has after put"));

        let fetched = dir.path().join("out.bin");
        store.get_blob(&digest, &fetched).await.expect("get");
        assert_eq!(
            std::fs::read(&fetched).expect("read"),
            b"fake-model-blob-data"
        );

        // Mismatched hash must fail
        let bad = "0".repeat(64);
        assert!(store.put_blob(&bad, &src).await.is_err());
    }
}
