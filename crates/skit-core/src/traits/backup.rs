use std::io::Read;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::Result;

/// Generate a unique snapshot identifier for `septiktank` backups.
pub fn new_snapshot_id() -> String {
    format!("snap-{}", Uuid::new_v4())
}

/// Stream-hash a file on disk using SHA-256 and return lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 8192];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleManifestEntry {
    pub repo_key: String,
    pub bundle_file: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub snapshot_id: String,
    pub created_at: String,
    pub db_file: String,
    pub db_sha256: String,
    pub bundles: Vec<BundleManifestEntry>,
    pub blob_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSyncReport {
    pub target_name: String,
    pub snapshot_id: String,
    pub remote_uri: String,
    pub files_synced: usize,
}

/// Off-site backup target (`septiktank`): server-side `rclone` / `rsync` / local now,
/// with room for a future per-user Google Drive target.
#[async_trait]
pub trait BackupTarget: Send + Sync {
    fn name(&self) -> &str;

    async fn sync_snapshot(
        &self,
        local_snapshot_dir: &Path,
        manifest: &SnapshotManifest,
    ) -> Result<BackupSyncReport>;

    async fn verify_remote(&self, snapshot_id: &str) -> Result<bool>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobUploadReport {
    pub sha256: String,
    pub size_bytes: u64,
    pub location: String,
}

/// Content-addressed large-blob store synced separately from live `.git` trees.
#[async_trait]
pub trait BlobStore: Send + Sync {
    fn name(&self) -> &str;

    async fn put_blob(&self, sha256: &str, source_path: &Path) -> Result<BlobUploadReport>;

    async fn get_blob(&self, sha256: &str, dest_path: &Path) -> Result<PathBuf>;

    async fn has_blob(&self, sha256: &str) -> Result<bool>;
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn sha256_file_hashes_known_content_and_snapshot_ids_are_unique() {
        let dir = TempDir::new().expect("tempdir");
        let file = dir.path().join("hello.txt");
        std::fs::write(&file, b"skithus\n").expect("write");

        let digest = sha256_file(&file).expect("hash");
        assert_eq!(digest.len(), 64);
        assert_eq!(digest, sha256_file(&file).expect("deterministic hash"));

        let id1 = new_snapshot_id();
        let id2 = new_snapshot_id();
        assert!(id1.starts_with("snap-"));
        assert_ne!(id1, id2);
    }
}
