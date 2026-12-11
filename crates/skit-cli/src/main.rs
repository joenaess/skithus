use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use skit_core::traits::harness::{
    HarnessLimits, HarnessRequest, build_kubernetes_deny_egress_policy,
    build_kubernetes_job_manifest,
};
use skit_core::{
    DEFAULT_LICENSE_SPDX, FlushDecision, FlushRequest, FlushTarget, KubernetesRunnerConfig,
    RepoStack, ScaffoldOptions, audit_local_dir, derive_repo_name_from_url, evaluate_flush_guard,
    init_local_repo_with_files, render_repo_scaffold, restore_atomic_snapshot,
};

#[derive(Debug, Parser)]
#[command(
    name = "skit",
    version,
    about = "SkitHus forge CLI (Jonas Lind / HejAI AB)"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
struct InitArgs {
    /// Repository name (lowercase slug)
    name: String,

    /// Create an empty blank repository with no starter scaffold
    #[arg(long, default_value_t = false)]
    blank: bool,

    /// Skip automatic local `git clone` when creating a remote repo with --server
    #[arg(long, default_value_t = false)]
    no_clone: bool,

    /// Run short step-by-step setup prompts (default vs blank, stack, pixi, license)
    #[arg(short, long, default_value_t = false)]
    interactive: bool,

    /// Language stack preset: python, rust, python-rust, or generic
    #[arg(long, default_value = "python")]
    stack: String,

    /// Force-include pixi.toml even for single-language stacks
    #[arg(long, conflicts_with = "no_pixi")]
    pixi: bool,

    /// Omit pixi.toml even when the stack enables it by default
    #[arg(long, conflicts_with = "pixi")]
    no_pixi: bool,

    /// SPDX license identifier (defaults to Apache-2.0)
    #[arg(long, default_value = DEFAULT_LICENSE_SPDX)]
    license: String,

    /// Repository description
    #[arg(long, default_value = "Created with SkitHus")]
    description: String,

    /// Owner username for local scaffolds
    #[arg(long, default_value = "local")]
    owner: String,

    /// Target directory for local initialization (defaults to ./<name>)
    #[arg(long)]
    dir: Option<PathBuf>,

    /// Remote skitd server URL (e.g. `<https://your-host.tailnet.ts.net>`)
    #[arg(long, env = "SKITHUS_SERVER")]
    server: Option<String>,

    /// Bearer API token for remote skitd calls
    #[arg(long, env = "SKITHUS_TOKEN")]
    token: Option<String>,
}

#[derive(Debug, Args)]
struct ImportArgs {
    /// GitHub / Git HTTPS URL (e.g. `<https://github.com/owner/repo>`) OR path to a local Git repo (e.g. `.` or `~/Projects/my-app`)
    source: String,

    /// Optional repo slug on `SkitHus` (derived from URL or directory name if omitted)
    #[arg(long)]
    name: Option<String>,

    /// Optional repository description
    #[arg(long)]
    description: Option<String>,

    /// Optional GitHub PAT for importing private GitHub repos (never stored on server)
    #[arg(long, env = "GITHUB_TOKEN")]
    github_token: Option<String>,

    /// Remote name to add when transferring a local repo directory (keeps your existing `origin`)
    #[arg(long, default_value = "skithus")]
    remote: String,

    /// Local directory to clone into when importing from a URL (defaults to `./<name>`)
    #[arg(long)]
    dir: Option<PathBuf>,

    /// Skip automatic local `git clone` after importing from a URL
    #[arg(long, default_value_t = false)]
    no_clone: bool,

    #[arg(long, env = "SKITHUS_SERVER")]
    server: String,

    #[arg(long, env = "SKITHUS_TOKEN")]
    token: String,
}

#[derive(Debug, Args)]
struct FlushArgs {
    /// Flush a specific petri experiment slug
    #[arg(long, conflicts_with = "nudge")]
    petri: Option<String>,

    /// Flush a specific nudge number
    #[arg(long, conflicts_with = "petri")]
    nudge: Option<i64>,

    /// Preview what would be flushed without modifying anything
    #[arg(long, default_value_t = false)]
    dry_run: bool,

    /// Confirm destructive execution
    #[arg(long, default_value_t = false)]
    force: bool,

    /// Target repo as owner/name (required when calling remote skitd)
    #[arg(long)]
    repo: Option<String>,

    #[arg(long, env = "SKITHUS_SERVER")]
    server: Option<String>,

    #[arg(long, env = "SKITHUS_TOKEN")]
    token: Option<String>,
}

#[derive(Debug, Args)]
struct K8sPreviewArgs {
    #[arg(long, default_value = "demo-run")]
    run_id: String,

    #[arg(long, default_value = "demo-repo")]
    repo: String,

    #[arg(long, default_value = "skithus-runners")]
    namespace: String,

    #[arg(long, default_value = "debian:bookworm-slim")]
    image: String,

    #[arg(long, default_value_t = 60)]
    timeout_secs: u64,

    #[arg(long, default_value_t = 256)]
    memory_mb: u64,

    /// Command tokens to run inside the sandboxed pod
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Start a new repo with standard defaults (or --blank / -i step-by-step)
    Init(InitArgs),

    /// Import a repo from GitHub (HTTPS URL) OR transfer an existing local Git folder to `SkitHus`
    Import(ImportArgs),

    /// Manage and run petri experiments
    Petri {
        #[command(subcommand)]
        action: PetriAction,
    },

    /// Manage nudge suggestions
    Nudge {
        #[command(subcommand)]
        action: NudgeAction,
    },

    /// Weld an open nudge into its target branch on skitd
    Weld {
        number: i64,
        #[arg(long)]
        repo: String,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
    },

    /// Safely discard a named experiment or nudge (requires explicit target + --dry-run or --force)
    Flush(FlushArgs),

    /// Run license & provenance check locally or against a remote repo
    BajsCheck {
        /// Local directory to audit (when --server is not given)
        #[arg(long, default_value = ".")]
        path: PathBuf,
        #[arg(long, default_value = DEFAULT_LICENSE_SPDX)]
        expected: String,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: Option<String>,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: Option<String>,
    },

    /// Show repository license deed and latest bajs-check audit
    Deed {
        #[arg(long)]
        repo: String,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
    },

    /// Diagnose or unclog stuck runs and stale Git locks on skitd
    Plunger {
        #[arg(long, default_value_t = false)]
        unclog: bool,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
    },

    /// Atomic SQLite + git bundle backup and restore (`septiktank`)
    Septiktank {
        #[command(subcommand)]
        action: SeptiktankAction,
    },

    /// Render a hardened Kubernetes `batch/v1` Job + `NetworkPolicy` manifest for a petri harness
    K8sPreview(K8sPreviewArgs),
}

#[derive(Debug, Subcommand)]
enum PetriAction {
    Create {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        slug: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        harness_cmd: Option<String>,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
    },
    List {
        #[arg(long)]
        repo: String,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
    },
    Run {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        slug: String,
        #[arg(long)]
        timeout_secs: Option<u64>,
        #[arg(long)]
        memory_mb: Option<u64>,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
        /// Optional command tokens overriding petri's default `harness_cmd`
        #[arg(last = true)]
        command: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
enum NudgeAction {
    Create {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long, default_value = "main")]
        target: String,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
    },
    List {
        #[arg(long)]
        repo: String,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
    },
}

#[derive(Debug, Subcommand)]
enum SeptiktankAction {
    Snapshot {
        #[arg(long)]
        target_kind: Option<String>,
        #[arg(long)]
        destination: Option<String>,
        #[arg(long, env = "SKITHUS_SERVER")]
        server: String,
        #[arg(long, env = "SKITHUS_TOKEN")]
        token: String,
    },
    Restore {
        snapshot_dir: PathBuf,
        #[arg(long)]
        target_dir: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Init(args) => handle_init(args).await,
        Commands::Import(args) => handle_import(args).await,
        Commands::Petri { action } => handle_petri(action).await,
        Commands::Nudge { action } => handle_nudge(action).await,
        Commands::Weld {
            number,
            repo,
            server,
            token,
        } => {
            let (owner, name) = split_repo(&repo)?;
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}/nudges/{number}/weld",
                server.trim_end_matches('/')
            );
            let resp = post_json(&url, &token, &json!({})).await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        Commands::Flush(args) => handle_flush(args).await,
        Commands::BajsCheck {
            path,
            expected,
            repo,
            server,
            token,
        } => handle_bajs_check(path, expected, repo, server, token).await,
        Commands::Deed {
            repo,
            server,
            token,
        } => {
            let (owner, name) = split_repo(&repo)?;
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}/deed",
                server.trim_end_matches('/')
            );
            let resp = get_json(&url, &token).await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        Commands::Plunger {
            unclog,
            server,
            token,
        } => {
            let url = format!("{}/api/v1/plunger", server.trim_end_matches('/'));
            let resp = post_json(&url, &token, &json!({ "unclog": unclog })).await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        Commands::Septiktank { action } => handle_septiktank(action).await,
        Commands::K8sPreview(args) => handle_k8s_preview(args),
    }
}

async fn handle_init(mut args: InitArgs) -> Result<()> {
    let mut include_pixi = if args.pixi {
        Some(true)
    } else if args.no_pixi {
        Some(false)
    } else {
        None
    };

    if args.interactive {
        let mode = prompt_line("1/4 Setup mode [default/blank] (default): ")?;
        if mode.eq_ignore_ascii_case("blank") {
            args.blank = true;
        } else {
            let stack_in = prompt_line("2/4 Stack [python/rust/python-rust/generic] (python): ")?;
            if !stack_in.is_empty() {
                args.stack = stack_in;
            }
            let pixi_in = prompt_line("3/4 Include pixi.toml? [auto/y/n] (auto): ")?;
            if pixi_in.eq_ignore_ascii_case("y") || pixi_in.eq_ignore_ascii_case("yes") {
                include_pixi = Some(true);
            } else if pixi_in.eq_ignore_ascii_case("n") || pixi_in.eq_ignore_ascii_case("no") {
                include_pixi = Some(false);
            }
            let lic_in = prompt_line("4/4 License SPDX (Apache-2.0): ")?;
            if !lic_in.is_empty() {
                args.license = lic_in;
            }
        }
    }

    let parsed_stack = RepoStack::from_str(&args.stack)?;

    if let Some(server_url) = args.server {
        let tok = args
            .token
            .context("--token (or SKITHUS_TOKEN) is required when using --server")?;
        let base_url = server_url.trim_end_matches('/');
        let url = format!("{base_url}/api/v1/repos");
        let payload = json!({
            "name": args.name,
            "description": args.description,
            "license_spdx": args.license,
            "stack": parsed_stack,
            "include_pixi": include_pixi,
            "seed_scaffold": !args.blank
        });
        let mut resp = post_json(&url, &tok, &payload).await?;
        if !args.no_clone {
            let target_dir = args.dir.unwrap_or_else(|| PathBuf::from(&args.name));
            auto_clone_remote_repo(
                base_url,
                &tok,
                &args.owner,
                &args.name,
                &target_dir,
                &mut resp,
            )?;
        }

        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    let target_dir = args.dir.unwrap_or_else(|| PathBuf::from(&args.name));
    if args.blank {
        std::fs::create_dir_all(&target_dir)?;
        let status = Command::new("git")
            .current_dir(&target_dir)
            .args(["init", "-b", "main"])
            .status()?;
        if !status.success() {
            bail!("git init failed for blank repository");
        }
        println!("Initialized blank Git repo at {}", target_dir.display());
        return Ok(());
    }

    let mut opts = ScaffoldOptions::new(&args.owner, &args.name, parsed_stack);
    opts.description = args.description;
    opts.license_spdx = args.license;
    opts.include_pixi = include_pixi;
    let files = render_repo_scaffold(&opts)?;
    let email = format!("{}@skithus.local", args.owner);
    let oid = init_local_repo_with_files(
        &target_dir,
        &opts.default_branch,
        &args.owner,
        &email,
        &files,
    )?;
    println!(
        "Initialized {} (stack={}, files={}, commit={})",
        target_dir.display(),
        parsed_stack.as_str(),
        files.len(),
        &oid[..8.min(oid.len())]
    );
    Ok(())
}

fn prompt_line(prompt: &str) -> Result<String> {
    print!("{prompt}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

async fn handle_petri(action: PetriAction) -> Result<()> {
    match action {
        PetriAction::Create {
            repo,
            slug,
            title,
            harness_cmd,
            server,
            token,
        } => {
            let (owner, name) = split_repo(&repo)?;
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}/petri",
                server.trim_end_matches('/')
            );
            let resp = post_json(
                &url,
                &token,
                &json!({ "slug": slug, "title": title, "harness_cmd": harness_cmd }),
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        PetriAction::List {
            repo,
            server,
            token,
        } => {
            let (owner, name) = split_repo(&repo)?;
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}/petri",
                server.trim_end_matches('/')
            );
            let resp = get_json(&url, &token).await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        PetriAction::Run {
            repo,
            slug,
            timeout_secs,
            memory_mb,
            server,
            token,
            command,
        } => {
            let (owner, name) = split_repo(&repo)?;
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}/petri/{slug}/run",
                server.trim_end_matches('/')
            );
            let cmd_val = if command.is_empty() {
                Value::Null
            } else {
                json!(command)
            };
            let resp = post_json(
                &url,
                &token,
                &json!({
                    "command": cmd_val,
                    "timeout_secs": timeout_secs,
                    "memory_limit_mb": memory_mb
                }),
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
    }
    Ok(())
}

async fn handle_nudge(action: NudgeAction) -> Result<()> {
    match action {
        NudgeAction::Create {
            repo,
            title,
            body,
            target,
            server,
            token,
        } => {
            let (owner, name) = split_repo(&repo)?;
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}/nudges",
                server.trim_end_matches('/')
            );
            let resp = post_json(
                &url,
                &token,
                &json!({ "title": title, "body_md": body, "target_branch": target }),
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        NudgeAction::List {
            repo,
            server,
            token,
        } => {
            let (owner, name) = split_repo(&repo)?;
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}/nudges",
                server.trim_end_matches('/')
            );
            let resp = get_json(&url, &token).await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
    }
    Ok(())
}

async fn handle_flush(args: FlushArgs) -> Result<()> {
    let is_repo_only = args.petri.is_none() && args.nudge.is_none() && args.repo.is_some();

    let target = if let Some(slug) = args.petri.clone() {
        Some(FlushTarget::Petri { slug })
    } else if let Some(number) = args.nudge {
        Some(FlushTarget::Nudge { number })
    } else if let Some(repo_slug) = args.repo.as_deref() {
        let (owner, name) = split_repo(repo_slug)?;
        Some(FlushTarget::Repo {
            owner: owner.to_string(),
            name: name.to_string(),
        })
    } else {
        None
    };

    let decision = evaluate_flush_guard(&FlushRequest {
        target,
        dry_run: args.dry_run,
        force: args.force,
    })?;

    if let Some(server_url) = args.server {
        let tok = args
            .token
            .context("--token (or SKITHUS_TOKEN) is required when using --server")?;
        let repo_slug = args
            .repo
            .context("--repo owner/name is required with --server")?;
        let (owner, name) = split_repo(&repo_slug)?;
        let resp = if is_repo_only {
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}?dry_run={}&force={}",
                server_url.trim_end_matches('/'),
                args.dry_run,
                args.force
            );
            delete_json(&url, &tok).await?
        } else {
            let url = format!(
                "{}/api/v1/repos/{owner}/{name}/flush",
                server_url.trim_end_matches('/')
            );
            post_json(
                &url,
                &tok,
                &json!({
                    "petri": args.petri,
                    "nudge": args.nudge,
                    "dry_run": args.dry_run,
                    "force": args.force
                }),
            )
            .await?
        };
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    match decision {
        FlushDecision::DryRunPreview { target_description } => {
            println!("[dry-run] Would flush {target_description}. Nothing was modified.");
        }
        FlushDecision::Proceed { target_description } => {
            println!(
                "Safety guard passed for {target_description} (pass --server & --repo to execute on skitd)."
            );
        }
    }
    Ok(())
}

async fn handle_bajs_check(
    path: PathBuf,
    expected: String,
    repo: Option<String>,
    server: Option<String>,
    token: Option<String>,
) -> Result<()> {
    if let Some(server_url) = server {
        let tok = token.context("--token required with --server")?;
        let repo_slug = repo.context("--repo owner/name required with --server")?;
        let (owner, name) = split_repo(&repo_slug)?;
        let url = format!(
            "{}/api/v1/repos/{owner}/{name}/bajs-check",
            server_url.trim_end_matches('/')
        );
        let resp = post_json(&url, &tok, &json!({})).await?;
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    let report = audit_local_dir(&path, Some(&expected))?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if report.status == skit_core::models::AuditStatus::Fail {
        bail!(
            "bajs-check failed with {} finding(s)",
            report.findings.len()
        );
    }
    Ok(())
}

async fn handle_septiktank(action: SeptiktankAction) -> Result<()> {
    match action {
        SeptiktankAction::Snapshot {
            target_kind,
            destination,
            server,
            token,
        } => {
            let url = format!(
                "{}/api/v1/septiktank/snapshot",
                server.trim_end_matches('/')
            );
            let resp = post_json(
                &url,
                &token,
                &json!({ "target_kind": target_kind, "destination": destination }),
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        SeptiktankAction::Restore {
            snapshot_dir,
            target_dir,
        } => {
            let report = restore_atomic_snapshot(&snapshot_dir, &target_dir)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
    }
    Ok(())
}

fn handle_k8s_preview(args: K8sPreviewArgs) -> Result<()> {
    let cfg = KubernetesRunnerConfig {
        namespace: args.namespace.clone(),
        image: args.image,
        ..KubernetesRunnerConfig::default()
    };
    let req = HarnessRequest {
        run_id: args.run_id,
        repo_name: args.repo,
        commit_oid: "0000000000000000000000000000000000000000".to_string(),
        workspace_dir: PathBuf::from("/work"),
        command: args.command,
        env: vec![],
        limits: HarnessLimits {
            timeout_secs: args.timeout_secs,
            memory_limit_mb: args.memory_mb,
            ..HarnessLimits::default()
        },
    };
    let job = build_kubernetes_job_manifest(&req, &cfg)?;
    let policy = build_kubernetes_deny_egress_policy(&args.namespace);
    let output = json!({
        "job": job,
        "network_policy": policy
    });
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

async fn handle_import(args: ImportArgs) -> Result<()> {
    if args.source.starts_with("https://") || args.source.starts_with("http://") {
        import_from_url_cli(args).await
    } else {
        transfer_local_dir_cli(args).await
    }
}

async fn import_from_url_cli(args: ImportArgs) -> Result<()> {
    let base_url = args.server.trim_end_matches('/');
    let url = format!("{base_url}/api/v1/repos/import");
    let payload = json!({
        "source_url": args.source,
        "name": args.name,
        "description": args.description,
        "source_token": args.github_token
    });
    let mut resp = post_json(&url, &args.token, &payload).await?;
    if !args.no_clone {
        let repo_name = resp["repository"]["name"].as_str().map_or_else(
            || derive_repo_name_from_url(&args.source).unwrap_or_else(|_| "repo".to_string()),
            str::to_string,
        );
        let target_dir = args.dir.unwrap_or_else(|| PathBuf::from(&repo_name));
        auto_clone_remote_repo(
            base_url,
            &args.token,
            "user",
            &repo_name,
            &target_dir,
            &mut resp,
        )?;
    }
    println!("{}", serde_json::to_string_pretty(&resp)?);
    Ok(())
}

async fn transfer_local_dir_cli(args: ImportArgs) -> Result<()> {
    let base_url = args.server.trim_end_matches('/');
    let local_path = PathBuf::from(&args.source);
    let canonical = local_path
        .canonicalize()
        .with_context(|| format!("local path '{}' does not exist", args.source))?;
    if !canonical.join(".git").exists() {
        bail!(
            "'{}' is not a Git repository (no .git directory found). Pass an https:// GitHub URL or a local Git folder.",
            canonical.display()
        );
    }

    let derived_name = canonical.file_name().and_then(|n| n.to_str()).map_or_else(
        || "imported-repo".to_string(),
        |s| derive_repo_name_from_url(s).unwrap_or_else(|_| "imported-repo".to_string()),
    );
    let repo_name = args.name.unwrap_or(derived_name);

    let branch_out = Command::new("git")
        .current_dir(&canonical)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()?;
    let default_branch = if branch_out.status.success() {
        let raw = String::from_utf8_lossy(&branch_out.stdout)
            .trim()
            .to_string();
        if raw.is_empty() {
            "main".to_string()
        } else {
            raw
        }
    } else {
        "main".to_string()
    };

    let create_url = format!("{base_url}/api/v1/repos");
    let mut created = post_json(
        &create_url,
        &args.token,
        &json!({
            "name": repo_name,
            "description": args.description.unwrap_or_else(|| format!("Transferred from {}", canonical.display())),
            "default_branch": default_branch,
            "seed_scaffold": false
        }),
    )
    .await?;

    let owner = created["owner"].as_str().unwrap_or("user").to_string();
    let clone_path = created["clone_path"].as_str().unwrap_or("").to_string();
    let push_url = build_authed_clone_url(base_url, &owner, &args.token, &clone_path)?;

    let has_remote = Command::new("git")
        .current_dir(&canonical)
        .args(["remote", "get-url", &args.remote])
        .output()?
        .status
        .success();
    let remote_args = if has_remote {
        ["remote", "set-url", &args.remote, &push_url]
    } else {
        ["remote", "add", &args.remote, &push_url]
    };
    if !Command::new("git")
        .current_dir(&canonical)
        .args(remote_args)
        .status()?
        .success()
    {
        bail!("failed to configure git remote '{}'", args.remote);
    }

    for push_flag in ["--all", "--tags"] {
        let ok = Command::new("git")
            .current_dir(&canonical)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["push", &args.remote, push_flag])
            .status()?
            .success();
        if !ok {
            bail!("git push {} {push_flag} failed", args.remote);
        }
    }

    if let Some(obj) = created.as_object_mut() {
        obj.insert(
            "transferred_from".to_string(),
            Value::String(canonical.display().to_string()),
        );
        obj.insert(
            "remote_added".to_string(),
            Value::String(args.remote.clone()),
        );
    }
    eprintln!(
        "Transferred {} to {owner}/{repo_name} (remote '{}' added, all branches & tags pushed)",
        canonical.display(),
        args.remote
    );
    println!("{}", serde_json::to_string_pretty(&created)?);
    Ok(())
}

fn auto_clone_remote_repo(
    base_url: &str,
    token: &str,
    fallback_owner: &str,
    repo_name: &str,
    target_dir: &std::path::Path,
    resp: &mut Value,
) -> Result<()> {
    let owner = resp["owner"].as_str().unwrap_or(fallback_owner).to_string();
    let clone_path = resp["clone_path"].as_str().unwrap_or("").to_string();
    if clone_path.is_empty() {
        return Ok(());
    }
    let clone_url = build_authed_clone_url(base_url, &owner, token, &clone_path)?;
    let status = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["clone", "--quiet", &clone_url])
        .arg(target_dir)
        .status()
        .context("failed to invoke git clone")?;
    if !status.success() {
        bail!(
            "remote repo '{owner}/{repo_name}' was created, but local `git clone` into {} failed",
            target_dir.display()
        );
    }
    if let Some(obj) = resp.as_object_mut() {
        obj.insert(
            "local_dir".to_string(),
            Value::String(target_dir.display().to_string()),
        );
    }
    eprintln!(
        "Created {owner}/{repo_name} on server and cloned into {}",
        target_dir.display()
    );
    Ok(())
}

fn build_authed_clone_url(
    base_url: &str,
    username: &str,
    token: &str,
    clone_path: &str,
) -> Result<String> {
    let Some((scheme, rest)) = base_url.split_once("://") else {
        bail!("invalid server URL '{base_url}'; expected http:// or https://");
    };
    Ok(format!("{scheme}://{username}:{token}@{rest}{clone_path}"))
}

fn split_repo(repo: &str) -> Result<(&str, &str)> {
    let Some((owner, name)) = repo.split_once('/') else {
        bail!("--repo must be in 'owner/name' format, got '{repo}'");
    };
    Ok((owner, name))
}

async fn post_json(url: &str, token: &str, body: &Value) -> Result<Value> {
    let client = reqwest::Client::new();
    let resp = client
        .post(url)
        .bearer_auth(token)
        .json(body)
        .send()
        .await
        .with_context(|| format!("POST {url} failed"))?;
    let status = resp.status();
    let val: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        bail!("HTTP {status} from POST {url}: {val}");
    }
    Ok(val)
}

async fn get_json(url: &str, token: &str) -> Result<Value> {
    let client = reqwest::Client::new();
    let resp = client
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;
    let status = resp.status();
    let val: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        bail!("HTTP {status} from GET {url}: {val}");
    }
    Ok(val)
}

async fn delete_json(url: &str, token: &str) -> Result<Value> {
    let client = reqwest::Client::new();
    let resp = client
        .delete(url)
        .bearer_auth(token)
        .send()
        .await
        .with_context(|| format!("DELETE {url} failed"))?;
    let status = resp.status();
    let val: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        bail!("HTTP {status} from DELETE {url}: {val}");
    }
    Ok(val)
}
