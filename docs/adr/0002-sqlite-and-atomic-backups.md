# ADR-0002: Bundled SQLite Metadata and Atomic Snapshots (Never Live Google Drive)

- **Status**: Accepted
- **Date**: 2026-12-11

## Context
SkitHus targets personal use and ~10–20 invited friends on a single GB10 node with off-site backups to Google Drive via `rclone` or `rsync`. Putting live `.git` directories or active SQLite WAL databases directly on Google Drive or an `rclone` FUSE mount risks silent corruption, lock failures, and partial writes.

## Decision
1. Use SQLite via `rusqlite` with the **`bundled`** feature so builds require zero system `libsqlite3-dev` headers and always support WAL mode, `foreign_keys = ON`, and `VACUUM INTO`.
2. Store the active database locally at `<data_dir>/skithus.db` (outside the source tree; tests use per-test `TempDir`).
3. Perform off-site backups (`septiktank`) exclusively via immutable, atomic snapshot bundles:
   - `VACUUM INTO '<staging>/skithus.db'` for a transactionally consistent database copy.
   - `git bundle create '<staging>/repos/<owner>__<repo>.bundle' --all` for each bare repository.
   - SHA-256 manifest JSON covering the database snapshot, bundles, and content-addressed large blobs (`blobs` table).
   - Sync the completed snapshot directory with `rclone` or `rsync` via the `BackupTarget` trait.
4. Keep `BackupTarget` and `BlobStore` trait-based so a future per-user Google Drive target can be added without modifying core storage logic.

## Consequences
- Backups are consistent, verifiable by SHA-256, and fully restorable into a clean data directory.
- Live Git and SQLite I/O stay on fast local NVMe.
