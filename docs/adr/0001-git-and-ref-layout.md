# ADR-0001: Standard Git Plumbing and Literal Ref Namespaces

- **Status**: Accepted
- **Date**: 2026-12-11

## Context
SkitHus must interoperate seamlessly with standard `git clone`, `git push`, `git pull`, IDEs, diff tools, and existing Git hosting/tooling without fragile custom packfile or wire-protocol implementations.

## Decision
1. Store every repository as a standard bare Git repository at `<data_dir>/repos/<owner>/<repo>.git`.
2. Wrap the system `git` binary (`git init --bare`, `git rev-parse`, `git update-ref`, `git for-each-ref`, `git bundle`, `git-http-backend`) behind `skit_core::git::BareRepo`.
3. Use literal, predictable ref namespaces:
   - `refs/heads/*` — standard branches
   - `refs/tags/*` — standard tags
   - `refs/petri/<slug>` — experiment snapshots (`petri`)
   - `refs/nudges/<id>` — proposed suggestions (`nudge`)
4. Validate owner, repo, slug, and ref segment names strictly to block path traversal (`..`), control characters, and malformed Git refs (`git check-ref-format` rules).

## Consequences
- Any standard Git client works out of the box over Smart HTTP (and later SSH).
- Git repositories remain inspectable and recoverable even if `skitd` is stopped or uninstalled.
- We depend on a standard system `git` executable (verified present on GB10: `git 2.43.0` + `/usr/lib/git-core/git-http-backend`).
