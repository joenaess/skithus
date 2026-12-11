use std::collections::BTreeMap;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::config::DEFAULT_LICENSE_SPDX;
use crate::error::{Result, SkitError};
use crate::git::validate_slug;

/// Default Apache-2.0 license text embedded from the repository root.
pub const APACHE_2_LICENSE_TEXT: &str = include_str!("../../../LICENSE");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RepoStack {
    #[default]
    Python,
    Rust,
    PythonRust,
    Generic,
}

impl RepoStack {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Rust => "rust",
            Self::PythonRust => "python-rust",
            Self::Generic => "generic",
        }
    }

    pub fn default_include_pixi(self) -> bool {
        matches!(self, Self::PythonRust | Self::Rust | Self::Generic)
    }

    pub fn has_python(self) -> bool {
        matches!(self, Self::Python | Self::PythonRust)
    }

    pub fn has_rust(self) -> bool {
        matches!(self, Self::Rust | Self::PythonRust)
    }
}

impl FromStr for RepoStack {
    type Err = SkitError;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "python" | "py" => Ok(Self::Python),
            "rust" | "rs" => Ok(Self::Rust),
            "python-rust" | "rust-python" | "hybrid" => Ok(Self::PythonRust),
            "generic" | "docs" | "minimal" => Ok(Self::Generic),
            other => Err(SkitError::Config(format!(
                "unsupported repo stack '{other}'; expected python, rust, python-rust, or generic"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScaffoldOptions {
    pub repo_name: String,
    pub owner: String,
    pub description: String,
    pub default_branch: String,
    pub stack: RepoStack,
    pub include_pixi: Option<bool>,
    pub license_spdx: String,
}

impl ScaffoldOptions {
    pub fn new(owner: impl Into<String>, repo_name: impl Into<String>, stack: RepoStack) -> Self {
        Self {
            repo_name: repo_name.into(),
            owner: owner.into(),
            description: "Created with SkitHus".to_string(),
            default_branch: "main".to_string(),
            stack,
            include_pixi: None,
            license_spdx: DEFAULT_LICENSE_SPDX.to_string(),
        }
    }

    pub fn use_pixi(&self) -> bool {
        self.include_pixi
            .unwrap_or_else(|| self.stack.default_include_pixi())
    }
}

/// Render the full starter file tree for a newly created repository, including:
/// - `Apache-2.0` license (by default)
/// - Hierarchical agent & skill Markdown layout (`AGENTS.md`, `CLAUDE.md`, `docs/agents/skills/*/SKILL.md`)
/// - Language-appropriate `uv` and/or `pixi` config, linting (`ruff` / `clippy` + `rustfmt`), and starter tests.
pub fn render_repo_scaffold(opts: &ScaffoldOptions) -> Result<BTreeMap<String, String>> {
    validate_slug(&opts.owner)?;
    validate_slug(&opts.repo_name)?;
    validate_slug(&opts.default_branch)?;

    let use_pixi = opts.use_pixi();
    let py_pkg = opts.repo_name.replace('-', "_");
    let mut files = BTreeMap::new();

    files.insert("LICENSE".to_string(), render_license(&opts.license_spdx));
    files.insert("NOTICE".to_string(), render_notice(&opts.repo_name));
    files.insert(
        ".gitignore".to_string(),
        render_gitignore(opts.stack, use_pixi),
    );
    files.insert(
        ".env.example".to_string(),
        render_env_example(&opts.repo_name),
    );
    files.insert("README.md".to_string(), render_readme(opts, use_pixi));

    // Token-saving hierarchical agent & skill Markdown layout (vendor-neutral: no CLAUDE.md)
    files.insert("AGENTS.md".to_string(), render_agents_md(opts, use_pixi));
    files.insert("SKILLS.md".to_string(), render_root_skills_md(opts.stack));
    files.insert(
        "docs/glossary.md".to_string(),
        render_glossary(&opts.repo_name),
    );
    files.insert(
        "docs/adr/0001-initial-stack.md".to_string(),
        render_initial_adr(opts, use_pixi),
    );
    files.insert("docs/agents/README.md".to_string(), render_agents_index());
    files.insert("docs/agents/workflow.md".to_string(), render_workflow_md());
    files.insert(
        "docs/agents/linting.md".to_string(),
        render_linting_md(opts.stack, use_pixi),
    );
    files.insert(
        "docs/agents/specs/0001-bootstrap.md".to_string(),
        render_bootstrap_spec(opts),
    );
    files.insert(
        "docs/agents/retro/retro-log.md".to_string(),
        render_retro_log(&opts.repo_name),
    );
    files.insert(
        "docs/agents/skills/README.md".to_string(),
        render_skills_index(),
    );
    files.insert(
        "docs/agents/skills/continuous-testing/SKILL.md".to_string(),
        render_skill_continuous_testing(opts.stack, use_pixi),
    );
    files.insert(
        "docs/agents/skills/lint-and-quality/SKILL.md".to_string(),
        render_skill_lint_and_quality(opts.stack, use_pixi),
    );
    files.insert(
        "docs/agents/skills/slice-and-retro/SKILL.md".to_string(),
        render_skill_slice_and_retro(),
    );

    // Language, toolchain & module-scoped agent guides
    if opts.stack.has_python() || opts.stack.has_rust() {
        files.insert(
            "src/AGENTS.md".to_string(),
            render_src_module_agents(opts.stack),
        );
    }
    if opts.stack.has_python() {
        files.insert(
            "pyproject.toml".to_string(),
            render_pyproject(opts, &py_pkg),
        );
        files.insert(
            format!("src/{py_pkg}/__init__.py"),
            render_python_init(&opts.repo_name),
        );
        files.insert("tests/AGENTS.md".to_string(), render_tests_module_agents());
        files.insert("tests/__init__.py".to_string(), String::new());
        files.insert(
            "tests/test_smoke.py".to_string(),
            render_python_smoke_test(&py_pkg),
        );
    }

    if opts.stack.has_rust() {
        files.insert("Cargo.toml".to_string(), render_cargo_toml(opts));
        files.insert("src/lib.rs".to_string(), render_rust_lib(&opts.repo_name));
    }

    if use_pixi {
        files.insert("pixi.toml".to_string(), render_pixi_toml(opts));
    }

    Ok(files)
}

fn render_license(spdx: &str) -> String {
    if spdx.eq_ignore_ascii_case("Apache-2.0") {
        APACHE_2_LICENSE_TEXT.to_string()
    } else {
        format!("SPDX-License-Identifier: {spdx}\n")
    }
}

fn render_notice(repo_name: &str) -> String {
    format!(
        "{repo_name}\n\
         Copyright 2026 Jonas Lind, HejAI AB (Sweden)\n\n\
         Scaffolded with SkitHus (Jonas Lind / HejAI AB).\n"
    )
}

fn render_gitignore(stack: RepoStack, use_pixi: bool) -> String {
    let mut lines = vec![
        "# Secrets & local state",
        ".env",
        ".env.*",
        "!.env.example",
        "",
    ];
    if stack.has_python() {
        lines.extend([
            "# Python / uv / ruff / pytest",
            ".venv/",
            "__pycache__/",
            "*.py[cod]",
            ".pytest_cache/",
            ".ruff_cache/",
            "",
        ]);
    }
    if stack.has_rust() {
        lines.extend(["# Rust", "/target/", "**/*.rs.bk", ""]);
    }
    if use_pixi {
        lines.extend(["# Pixi", ".pixi/", ""]);
    }
    lines.extend(["# OS / editor", ".DS_Store", "*.swp", ""]);
    lines.join("\n")
}

fn render_env_example(repo_name: &str) -> String {
    format!(
        "# Environment variables for {repo_name} (copy to .env locally; never commit .env)\nAPP_ENV=development\n"
    )
}

fn primary_check_cmd(stack: RepoStack, use_pixi: bool) -> &'static str {
    if use_pixi {
        return "pixi run check-all";
    }
    match stack {
        RepoStack::Python => "uv run ruff check . && uv run ruff format --check . && uv run pytest",
        RepoStack::Rust => {
            "cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test"
        }
        RepoStack::PythonRust => {
            "cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && uv run ruff check . && uv run pytest"
        }
        RepoStack::Generic => "pixi run check-all",
    }
}

fn render_readme(opts: &ScaffoldOptions, use_pixi: bool) -> String {
    let check_cmd = primary_check_cmd(opts.stack, use_pixi);
    format!(
        "# {name}\n\n\
         {desc}\n\n\
         ## Stack & Tooling\n\
         - **Stack**: `{stack}`\n\
         - **Environment**: {env_desc}\n\
         - **License**: `{license}` (see [LICENSE](LICENSE))\n\n\
         ## Quick Verification\n\
         ```bash\n\
         {check_cmd}\n\
         ```\n\n\
         ## Agentic Development Docs\n\
         - Root steering & skill router: [AGENTS.md](AGENTS.md) and [SKILLS.md](SKILLS.md)\n\
         - Agent hierarchy & skills: [docs/agents/README.md](docs/agents/README.md)\n\
         - Architecture decisions: [docs/adr/0001-initial-stack.md](docs/adr/0001-initial-stack.md)\n",
        name = opts.repo_name,
        desc = opts.description,
        stack = opts.stack.as_str(),
        env_desc = match (opts.stack.has_python(), opts.stack.has_rust(), use_pixi) {
            (true, true, _) => "`pixi` + `uv` + Cargo (`ruff`, `pytest`, `clippy`, `rustfmt`)",
            (true, false, true) => "`pixi` + `uv` (`ruff`, `pytest`)",
            (true, false, false) => "`uv` (`ruff`, `pytest`)",
            (false, true, true) => "`pixi` + Cargo (`clippy`, `rustfmt`, `cargo test`)",
            (false, true, false) => "Cargo (`clippy`, `rustfmt`, `cargo test`)",
            (false, false, _) => "`pixi`",
        },
        license = opts.license_spdx,
    )
}

fn render_agents_md(opts: &ScaffoldOptions, use_pixi: bool) -> String {
    let check_cmd = primary_check_cmd(opts.stack, use_pixi);
    format!(
        "# AGENTS.md — {name}\n\n\
         - **Verify everything**: `{check_cmd}`\n\
         - **License**: `{license}` · **Stack**: `{stack}`\n\n\
         ## Rules\n\
         1. Branch per change (`feat/<name>`, `fix/<name>`). Keep `{branch}` green.\n\
         2. Test as you build — happy paths, edge cases, errors. See [continuous-testing](docs/agents/skills/continuous-testing/SKILL.md).\n\
         3. Lint & format before handoff (zero warnings). See [lint-and-quality](docs/agents/skills/lint-and-quality/SKILL.md).\n\
         4. Never commit `.env`, secrets, or runtime state.\n\n\
         ## Docs (Load Only What You Need)\n\
         - [SKILLS.md](SKILLS.md) · [docs/agents/README.md](docs/agents/README.md) · [docs/agents/linting.md](docs/agents/linting.md) · [docs/glossary.md](docs/glossary.md)\n",
        name = opts.repo_name,
        license = opts.license_spdx,
        stack = opts.stack.as_str(),
        branch = opts.default_branch,
    )
}

fn render_root_skills_md(stack: RepoStack) -> String {
    let mut modules = Vec::new();
    if stack.has_python() || stack.has_rust() {
        modules.push("- Source code rules → [src/AGENTS.md](src/AGENTS.md)");
    }
    if stack.has_python() {
        modules.push("- Test suite rules → [tests/AGENTS.md](tests/AGENTS.md)");
    }
    let module_block = if modules.is_empty() {
        String::new()
    } else {
        format!("\n## Module Guides\n{}\n", modules.join("\n"))
    };

    format!(
        "# SKILLS.md — Skill Index\n\n\
         Load only the skill needed for your current edit to save tokens.\n\n\
         ## Default Skills\n\
         - `continuous-testing` → [docs/agents/skills/continuous-testing/SKILL.md](docs/agents/skills/continuous-testing/SKILL.md)\n\
         - `lint-and-quality` → [docs/agents/skills/lint-and-quality/SKILL.md](docs/agents/skills/lint-and-quality/SKILL.md)\n\
         - `slice-and-retro` → [docs/agents/skills/slice-and-retro/SKILL.md](docs/agents/skills/slice-and-retro/SKILL.md)\n\
         {module_block}"
    )
}

fn render_src_module_agents(stack: RepoStack) -> String {
    let mut rules = vec![
        "# src/ — Module Agent Guide",
        "",
        "- Keep functions small, typed, and well-tested.",
    ];
    if stack.has_python() {
        rules.push("- Python: follow `ruff` rules (`uv run ruff check src`).");
    }
    if stack.has_rust() {
        rules.push("- Rust: `unsafe_code = \"forbid\"`, clean `cargo clippy -- -D warnings`.");
    }
    rules.push("- Skill: `docs/agents/skills/lint-and-quality/SKILL.md`.");
    rules.push("");
    rules.join("\n")
}

fn render_tests_module_agents() -> String {
    "\
# tests/ — Module Agent Guide

- Cover happy paths, edge cases, and error paths for every new feature.
- Use isolated temp dirs and ephemeral ports; assert tests actually ran.
- Run: `uv run pytest -v` · Skill: `docs/agents/skills/continuous-testing/SKILL.md`.
"
    .to_string()
}

fn render_glossary(repo_name: &str) -> String {
    format!(
        "# Domain Glossary — {repo_name}\n\n\
         Record domain concepts here so humans and agents share exact terminology.\n\n\
         | Term | Meaning | Code / Module |\n\
         | :--- | :--- | :--- |\n\
         | `petri` | Experiment branch (`refs/petri/<slug>`) | SkitHus forge |\n\
         | `nudge` | Proposed change (`refs/nudges/<id>`) | SkitHus forge |\n"
    )
}

fn render_initial_adr(opts: &ScaffoldOptions, use_pixi: bool) -> String {
    format!(
        "# ADR-0001: Initial Stack, Linting, Testing, and License Defaults\n\n\
         - **Status**: Accepted\n\
         - **Repository**: `{owner}/{repo}`\n\n\
         ## Decision\n\
         - **License**: `{license}`\n\
         - **Stack**: `{stack}` (Pixi enabled: `{use_pixi}`)\n\
         - **Linting**: Primary linter is `ruff` for Python and `cargo clippy -- -D warnings` + `cargo fmt --check` for Rust.\n\
         - **Testing**: Continuous unit + integration testing enforced via `docs/agents/skills/continuous-testing/SKILL.md`.\n\
         - **Agentic layout**: Token-saving root `AGENTS.md` + `SKILLS.md`, module-scoped `AGENTS.md`, and focused skills under `docs/agents/skills/`.\n",
        owner = opts.owner,
        repo = opts.repo_name,
        license = opts.license_spdx,
        stack = opts.stack.as_str(),
    )
}

fn render_agents_index() -> String {
    "\
# Agentic Development Layout (`docs/agents/`)

```text
AGENTS.md                          # Short top-level steering (vendor-neutral)
SKILLS.md                          # Short skill & module router (saves tokens)
src/AGENTS.md                      # Module-local source rules
tests/AGENTS.md                    # Module-local test rules
docs/
├── glossary.md                    # Shared domain vocabulary
├── adr/                           # Architecture Decision Records
└── agents/
    ├── README.md                  # This index
    ├── workflow.md                # Branching, slicing, verification, retro
    ├── linting.md                 # Repo linting & formatting rules
    ├── specs/                     # Small milestone specs
    ├── retro/                     # Post-session retro log
    └── skills/                    # Focused skills loaded on demand
        ├── continuous-testing/SKILL.md
        ├── lint-and-quality/SKILL.md
        └── slice-and-retro/SKILL.md
```
"
    .to_string()
}

fn render_workflow_md() -> String {
    "\
# Workflow

1. Write a short spec in `docs/agents/specs/`.
2. Branch: `feat/<slice>` or `fix/<issue>`.
3. Build + test continuously (`continuous-testing`).
4. Lint cleanly (`lint-and-quality`).
5. Log 2–3 retro bullets in `docs/agents/retro/retro-log.md`.
"
    .to_string()
}

fn render_linting_md(stack: RepoStack, use_pixi: bool) -> String {
    let mut out = String::from("# Linting & Formatting Standards\n\n");
    if stack.has_python() {
        out.push_str(
            "## Python (`ruff` via `uv`)\n\
             - Lint: `uv run ruff check .`\n\
             - Format check: `uv run ruff format --check .`\n\
             - Auto-fix: `uv run ruff check --fix . && uv run ruff format .`\n\
             - Configuration lives in `pyproject.toml` (`[tool.ruff]`). Do not use legacy `flake8`, `black`, or `isort`.\n\n",
        );
    }
    if stack.has_rust() {
        out.push_str(
            "## Rust (`rustfmt` & `clippy`)\n\
             - Format check: `cargo fmt --all -- --check`\n\
             - Lint: `cargo clippy --all-targets -- -D warnings`\n\
             - `unsafe_code = \"forbid\"` and pedantic clippy lints are enabled in `Cargo.toml`.\n\n",
        );
    }
    if use_pixi {
        out.push_str("## Combined Pixi Gate\n- Run `pixi run check-all` to execute all lint, format, and test checks in one command.\n");
    }
    out
}

fn render_bootstrap_spec(opts: &ScaffoldOptions) -> String {
    format!(
        "# Spec 0001: Bootstrap `{name}`\n\n\
         - **Status**: Ready\n\
         - **Stack**: `{stack}`\n\n\
         ## Acceptance Criteria\n\
         - All starter lint, format, and smoke tests pass out of the box.\n\
         - First feature slice is specified here or in `0002-*.md` before writing production code.\n",
        name = opts.repo_name,
        stack = opts.stack.as_str(),
    )
}

fn render_retro_log(repo_name: &str) -> String {
    format!(
        "# Retro Log — {repo_name}\n\n\
         After each meaningful slice or session, record:\n\
         1. What worked smoothly\n\
         2. What slowed us down or surprised us\n\
         3. Concrete updates to `AGENTS.md`, `docs/agents/skills/`, or automated checks\n"
    )
}

fn render_skills_index() -> String {
    "\
# Default Agent Skills (`docs/agents/skills/`)

Each skill lives in its own subdirectory with a `SKILL.md` entry point:

- [`continuous-testing`](continuous-testing/SKILL.md) — Mandatory thorough unit & integration testing throughout development.
- [`lint-and-quality`](lint-and-quality/SKILL.md) — Mandatory `ruff` / `clippy` / `rustfmt` zero-warning verification gate.
- [`slice-and-retro`](slice-and-retro/SKILL.md) — Small vertical branch slices, ADRs, and post-session retro improvements.
"
    .to_string()
}

fn render_skill_continuous_testing(stack: RepoStack, use_pixi: bool) -> String {
    let mut cmds = Vec::new();
    if stack.has_python() {
        cmds.push("- Python tests: `uv run pytest -v`");
    }
    if stack.has_rust() {
        cmds.push("- Rust tests: `cargo test --all-targets`");
    }
    if use_pixi {
        cmds.push("- Full suite: `pixi run check-all`");
    }
    if cmds.is_empty() {
        cmds.push("- Verification: `pixi run check-all`");
    }

    format!(
        "---\n\
         name: continuous-testing\n\
         description: Write and run unit and integration tests continuously on every change.\n\
         ---\n\n\
         # Continuous Thorough Testing\n\n\
         1. Test every change as you write it (happy path, edge cases, errors).\n\
         2. Run tests after each small step — never wait until the end.\n\
         3. Confirm expected test counts actually ran (no silent 0-test passes).\n\
         4. Keep tests isolated (`127.0.0.1:0`, temp dirs).\n\n\
         ## Run\n\
         {cmds}\n",
        cmds = cmds.join("\n")
    )
}

fn render_skill_lint_and_quality(stack: RepoStack, use_pixi: bool) -> String {
    let mut cmds = Vec::new();
    if stack.has_python() {
        cmds.push("- `uv run ruff check .`");
        cmds.push("- `uv run ruff format --check .`");
    }
    if stack.has_rust() {
        cmds.push("- `cargo fmt --all -- --check`");
        cmds.push("- `cargo clippy --all-targets -- -D warnings`");
    }
    if use_pixi {
        cmds.push("- `pixi run check-all`");
    }
    if cmds.is_empty() {
        cmds.push("- `pixi run check-all`");
    }

    format!(
        "---\n\
         name: lint-and-quality\n\
         description: Zero-warning lint and format gate (ruff for Python, clippy + rustfmt for Rust).\n\
         ---\n\n\
         # Lint & Quality Gate\n\n\
         1. Run lint and format checks before committing.\n\
         2. Fix root causes instead of silencing warnings.\n\
         3. Commit lockfiles (`uv.lock`, `Cargo.lock`, `pixi.lock`).\n\n\
         ## Run\n\
         {cmds}\n",
        cmds = cmds.join("\n")
    )
}

fn render_skill_slice_and_retro() -> String {
    "\
---
name: slice-and-retro
description: Small branch slices, quick ADRs, and short post-session retros.
---

# Slice & Retro

1. Keep each branch small and focused (`feat/<slice>`).
2. Record big choices in `docs/adr/`.
3. After finishing, add 2–3 retro bullets to `docs/agents/retro/retro-log.md`.
"
    .to_string()
}

fn render_pyproject(opts: &ScaffoldOptions, py_pkg: &str) -> String {
    format!(
        "[project]\n\
         name = \"{name}\"\n\
         version = \"0.1.0\"\n\
         description = \"{desc}\"\n\
         readme = \"README.md\"\n\
         requires-python = \">=3.12\"\n\
         license = {{ text = \"{license}\" }}\n\
         dependencies = []\n\n\
         [dependency-groups]\n\
         dev = [\n\
             \"pytest>=8.3.5\",\n\
             \"ruff>=0.11.0\",\n\
         ]\n\n\
         [tool.ruff]\n\
         line-length = 100\n\
         target-version = \"py312\"\n\
         src = [\"src\", \"tests\"]\n\n\
         [tool.ruff.lint]\n\
         select = [\"E\", \"F\", \"I\", \"UP\", \"B\", \"SIM\"]\n\n\
         [tool.pytest.ini_options]\n\
         pythonpath = [\"src\"]\n\
         testpaths = [\"tests\"]\n\
         addopts = \"-ra --strict-markers\"\n\n\
         # Starter package: src/{py_pkg}\n",
        name = opts.repo_name,
        desc = opts.description.replace('"', "'"),
        license = opts.license_spdx,
    )
}

fn render_python_init(repo_name: &str) -> String {
    format!(
        "\"\"\"Starter package for {repo_name}.\"\"\"\n\n\n\
         def greet(name: str) -> str:\n\
         \x20   \"\"\"Return a friendly greeting for a non-empty name.\"\"\"\n\
         \x20   cleaned = name.strip()\n\
         \x20   if not cleaned:\n\
         \x20       raise ValueError(\"name must not be empty\")\n\
         \x20   return f\"Hello, {{cleaned}}!\"\n"
    )
}

fn render_python_smoke_test(py_pkg: &str) -> String {
    format!(
        "\"\"\"Starter smoke tests verifying happy paths and error handling.\"\"\"\n\n\
         import pytest\n\n\
         from {py_pkg} import greet\n\n\n\
         def test_greet_happy_path() -> None:\n\
         \x20   assert greet(\"SkitHus\") == \"Hello, SkitHus!\"\n\n\n\
         def test_greet_rejects_blank_name() -> None:\n\
         \x20   with pytest.raises(ValueError, match=\"must not be empty\"):\n\
         \x20       greet(\"   \")\n"
    )
}

fn render_cargo_toml(opts: &ScaffoldOptions) -> String {
    format!(
        "[package]\n\
         name = \"{name}\"\n\
         version = \"0.1.0\"\n\
         edition = \"2024\"\n\
         license = \"{license}\"\n\
         description = \"{desc}\"\n\n\
         [lints.rust]\n\
         unsafe_code = \"forbid\"\n\n\
         [lints.clippy]\n\
         all = {{ level = \"warn\", priority = -1 }}\n\
         pedantic = {{ level = \"warn\", priority = -1 }}\n\
         missing_errors_doc = \"allow\"\n\
         missing_panics_doc = \"allow\"\n\
         must_use_candidate = \"allow\"\n",
        name = opts.repo_name,
        license = opts.license_spdx,
        desc = opts.description.replace('"', "'"),
    )
}

fn render_rust_lib(repo_name: &str) -> String {
    format!(
        "//! Starter library for `{repo_name}`.\n\n\
         pub fn greet(name: &str) -> Result<String, &'static str> {{\n\
         \x20   let cleaned = name.trim();\n\
         \x20   if cleaned.is_empty() {{\n\
         \x20       return Err(\"name must not be empty\");\n\
         \x20   }}\n\
         \x20   Ok(format!(\"Hello, {{cleaned}}!\"))\n\
         }}\n\n\
         #[cfg(test)]\n\
         mod tests {{\n\
         \x20   use super::*;\n\n\
         \x20   #[test]\n\
         \x20   fn greet_happy_path() {{\n\
         \x20       assert_eq!(greet(\"SkitHus\"), Ok(\"Hello, SkitHus!\".to_string()));\n\
         \x20   }}\n\n\
         \x20   #[test]\n\
         \x20   fn greet_rejects_blank_name() {{\n\
         \x20       assert!(greet(\"   \").is_err());\n\
         \x20   }}\n\
         }}\n"
    )
}

fn render_pixi_toml(opts: &ScaffoldOptions) -> String {
    let mut tasks = Vec::new();
    let mut check_deps = Vec::new();

    if opts.stack.has_rust() {
        tasks.push("fmt = \"cargo fmt --all -- --check\"");
        tasks.push("clippy = \"cargo clippy --all-targets -- -D warnings\"");
        tasks.push("test-rust = \"cargo test --all-targets\"");
        check_deps.extend(["\"fmt\"", "\"clippy\"", "\"test-rust\""]);
    }
    if opts.stack.has_python() {
        tasks.push("lint-py = \"uv run ruff check . && uv run ruff format --check .\"");
        tasks.push("test-py = \"uv run pytest -v\"");
        check_deps.extend(["\"lint-py\"", "\"test-py\""]);
    }
    if check_deps.is_empty() {
        tasks.push("check-docs = \"test -f AGENTS.md && test -f LICENSE\"");
        check_deps.push("\"check-docs\"");
    }

    format!(
        "[workspace]\n\
         name = \"{name}\"\n\
         version = \"0.1.0\"\n\
         description = \"{desc}\"\n\
         channels = [\"conda-forge\"]\n\
         platforms = [\"linux-aarch64\", \"linux-64\"]\n\n\
         [dependencies]\n\n\
         [tasks]\n\
         {tasks}\n\
         check-all = {{ depends-on = [{deps}] }}\n",
        name = opts.repo_name,
        desc = opts.description.replace('"', "'"),
        tasks = tasks.join("\n"),
        deps = check_deps.join(", "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_stack_defaults_to_uv_ruff_pytest_and_hierarchical_agent_skills() {
        let opts = ScaffoldOptions::new("jonas", "cool-lab", RepoStack::Python);
        let files = render_repo_scaffold(&opts).expect("render scaffold");

        assert!(files.contains_key("LICENSE"));
        assert!(files["LICENSE"].contains("Apache License"));
        assert!(files.contains_key("NOTICE"));
        assert!(files.contains_key("AGENTS.md"));
        assert!(files.contains_key("SKILLS.md"));
        assert!(!files.contains_key("CLAUDE.md"));
        assert!(files.contains_key("src/AGENTS.md"));
        assert!(files.contains_key("tests/AGENTS.md"));
        assert!(files.contains_key("docs/agents/README.md"));
        assert!(files.contains_key("docs/agents/linting.md"));
        assert!(files.contains_key("docs/agents/skills/continuous-testing/SKILL.md"));
        assert!(files.contains_key("docs/agents/skills/lint-and-quality/SKILL.md"));
        assert!(files.contains_key("docs/agents/skills/slice-and-retro/SKILL.md"));
        assert!(files.contains_key("pyproject.toml"));
        assert!(files["pyproject.toml"].contains("ruff"));
        assert!(files["pyproject.toml"].contains("pytest"));
        assert!(files["pyproject.toml"].contains("Apache-2.0"));
        assert!(files.contains_key("src/cool_lab/__init__.py"));
        assert!(files.contains_key("tests/test_smoke.py"));
        assert!(!files.contains_key("pixi.toml"));
        assert!(!files.contains_key("Cargo.toml"));
    }

    #[test]
    fn python_rust_stack_includes_pixi_uv_cargo_and_skills() {
        let opts = ScaffoldOptions::new("jonas", "hybrid-app", RepoStack::PythonRust);
        let files = render_repo_scaffold(&opts).expect("render hybrid scaffold");

        assert!(files.contains_key("pixi.toml"));
        assert!(files["pixi.toml"].contains("ruff"));
        assert!(files["pixi.toml"].contains("clippy"));
        assert!(files.contains_key("pyproject.toml"));
        assert!(files.contains_key("Cargo.toml"));
        assert!(files["Cargo.toml"].contains("license = \"Apache-2.0\""));
        assert!(files.contains_key("src/lib.rs"));
        assert!(files.contains_key("src/hybrid_app/__init__.py"));
        assert!(files.contains_key("tests/test_smoke.py"));
        assert!(files.contains_key("docs/agents/skills/continuous-testing/SKILL.md"));
    }

    #[test]
    fn python_stack_can_opt_into_pixi() {
        let mut opts = ScaffoldOptions::new("jonas", "py-pixi", RepoStack::Python);
        opts.include_pixi = Some(true);
        let files = render_repo_scaffold(&opts).expect("render scaffold");
        assert!(files.contains_key("pixi.toml"));
        assert!(files.contains_key("pyproject.toml"));
    }
}
