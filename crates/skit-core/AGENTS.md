# crates/skit-core — Module Guide

- Pure library crate (`unsafe_code = "forbid"`, clippy `pedantic`).
- Keep external boundaries behind traits in `src/traits/` (`AuthProvider`, `BackupTarget`, `BlobStore`, `HarnessRunner`).
- Bundled SQLite (`rusqlite`): WAL mode, `foreign_keys = ON`, atomic snapshots via `VACUUM INTO`.
- Test fast: `CARGO_BUILD_JOBS=4 cargo test -p skit-core && cargo clippy -p skit-core --all-targets -- -D warnings`.
