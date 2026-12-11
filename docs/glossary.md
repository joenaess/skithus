# SkitHus Domain Glossary

SkitHus intentionally separates **boring, literal internals** (SQLite tables, JSON keys, Git ref namespaces, Rust structs) from **playful toilet / Swedish `bajs` surface vocabulary** (CLI subcommands, web UI labels, status prose).

| Surface Term (CLI / UI) | Literal Internal Concept | Git Ref / SQLite Table |
| :--- | :--- | :--- |
| `skit` | Command-line client | Binary `skit` (`crates/skit-cli`) |
| `skitd` | Forge HTTP + Smart Git daemon | Binary `skitd` (`crates/skit-daemon`) |
| `petri` | Experiment branch & harness run record | `refs/petri/<slug>`, tables `experiments` & `experiment_runs` |
| `nudge` | Suggestion / proposed patchset (PR equivalent) | `refs/nudges/<id>`, table `nudges` |
| `weld` | Merge / fast-forward an accepted suggestion into a target branch | Updates `refs/heads/<target>`, sets `nudges.welded_commit_oid` |
| `flush` | **Guarded** cleanup/discard of stale experiments, temp artifacts, or rejected nudges | Requires explicit target + `--dry-run` or `--force` (`FlushGuard`) |
| `plunger` | Diagnostics & recovery for stuck harness runs, stale locks, or orphan refs | Reads `experiment_runs` & Git locks |
| `bajs-check` | License, SPDX header, and provenance hygiene check | Table `license_audits` |
| `deed` | Repository license declaration & provenance summary | `repositories.license_spdx`, `license_audits` |
| `septiktank` | Atomic off-site snapshot & large-blob sync (`VACUUM INTO` + `git bundle` + `rclone`/`rsync`) | Tables `snapshots`, `blobs` |
