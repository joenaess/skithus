use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use skit_core::{DEFAULT_BIND_ADDR, GoogleOidcSettings, RunnerKind, SkitConfig};
use skit_daemon::{bind_server, bootstrap};

#[derive(Debug, Parser)]
#[command(
    name = "skitd",
    version,
    about = "SkitHus self-hosted Git forge daemon"
)]
#[allow(clippy::struct_excessive_bools)]
struct Args {
    /// Address to bind (defaults to 127.0.0.1:7470 for tailscale funnel/serve, or pass your tailnet IP)
    #[arg(long, env = "SKITHUS_BIND_ADDR", default_value_t = DEFAULT_BIND_ADDR)]
    bind: SocketAddr,

    /// Explicit opt-in required to bind 0.0.0.0 or ::
    #[arg(long, env = "SKITHUS_ALLOW_PUBLIC_BIND", default_value_t = false)]
    allow_public_bind: bool,

    /// Public external URL (e.g. `<https://skithus.example.ts.net>`)
    #[arg(long, env = "SKITHUS_PUBLIC_URL")]
    public_url: Option<String>,

    /// Maximum concurrent sandboxed petri harness runs (protects shared hosts from overload)
    #[arg(long, env = "SKITHUS_MAX_CONCURRENT_RUNS", default_value_t = 2)]
    max_concurrent_runs: usize,

    /// Require authentication before showing repo listings on the HTML dashboard (recommended for Funnel)
    #[arg(long, env = "SKITHUS_REQUIRE_AUTH_FOR_UI", default_value_t = false)]
    require_auth_for_ui: bool,

    /// Runtime data directory (kept outside the source tree)
    #[arg(long, env = "SKITHUS_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Sandbox backend for test harnesses: systemd, bwrap, or kubernetes
    #[arg(long, env = "SKITHUS_RUNNER", default_value = "systemd")]
    runner: String,

    /// Google Workspace / Cloud `OAuth2` Client ID (enables Sign in with Google + personal Drive backup)
    #[arg(long, env = "SKITHUS_GOOGLE_OIDC_CLIENT_ID")]
    google_client_id: Option<String>,

    /// Google Workspace / Cloud `OAuth2` Client Secret
    #[arg(long, env = "SKITHUS_GOOGLE_OIDC_CLIENT_SECRET")]
    google_client_secret: Option<String>,

    /// OAuth redirect URI (defaults to `<public_url>/auth/google/callback`)
    #[arg(long, env = "SKITHUS_GOOGLE_OIDC_REDIRECT_URI")]
    google_redirect_uri: Option<String>,

    /// Comma-separated allowed Google Workspace domains (default: hejai.se)
    #[arg(
        long,
        env = "SKITHUS_GOOGLE_ALLOWED_DOMAINS",
        default_value = "hejai.se"
    )]
    google_allowed_domains: String,

    /// Comma-separated allowed invited friend emails (e.g. `friend@gmail.com`)
    #[arg(long, env = "SKITHUS_GOOGLE_ALLOWED_EMAILS", default_value = "")]
    google_allowed_emails: String,

    /// Optional override for OIDC auth endpoint (for testing)
    #[arg(long, env = "SKITHUS_GOOGLE_AUTH_ENDPOINT")]
    google_auth_endpoint: Option<String>,

    /// Optional override for OIDC token endpoint (for testing)
    #[arg(long, env = "SKITHUS_GOOGLE_TOKEN_ENDPOINT")]
    google_token_endpoint: Option<String>,

    /// Optional override for OIDC userinfo endpoint (for testing)
    #[arg(long, env = "SKITHUS_GOOGLE_USERINFO_ENDPOINT")]
    google_userinfo_endpoint: Option<String>,

    /// Validate config, initialize SQLite & directories, then exit cleanly
    #[arg(long, default_value_t = false)]
    check_config: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let args = Args::parse();
    let runner = match args.runner.as_str() {
        "systemd" => RunnerKind::Systemd,
        "bwrap" => RunnerKind::Bwrap,
        "kubernetes" | "k8s" => RunnerKind::Kubernetes,
        other => anyhow::bail!(
            "unsupported runner '{other}'; expected 'systemd', 'bwrap', or 'kubernetes'"
        ),
    };

    let google_oidc = build_oidc_settings(&args);

    let mut cfg = SkitConfig {
        bind_addr: args.bind,
        allow_public_bind: args.allow_public_bind,
        public_url: args.public_url,
        require_auth_for_ui: args.require_auth_for_ui,
        runner,
        google_oidc,
        max_concurrent_runs: args.max_concurrent_runs.max(1),
        ..SkitConfig::default()
    };
    if let Some(dir) = args.data_dir {
        cfg.data_dir = dir;
    }

    if args.check_config {
        let store = bootstrap(&cfg)?;
        let version = store.schema_version()?;
        println!(
            "skitd ready: bind={} data_dir={} runner={:?} schema_v={version}",
            cfg.bind_addr,
            cfg.data_dir.display(),
            cfg.runner
        );
        return Ok(());
    }

    let (local_addr, listener, router) = bind_server(cfg.clone()).await?;
    println!("SKITHUS_LISTENING=http://{local_addr}");
    tracing::info!(
        bind = %local_addr,
        data_dir = %cfg.data_dir.display(),
        runner = ?cfg.runner,
        oidc_enabled = cfg.google_oidc.is_some(),
        "skitd listening"
    );

    axum::serve(listener, router).await?;
    Ok(())
}

fn build_oidc_settings(args: &Args) -> Option<GoogleOidcSettings> {
    let (Some(client_id), Some(client_secret)) = (
        args.google_client_id.as_deref().filter(|s| !s.is_empty()),
        args.google_client_secret
            .as_deref()
            .filter(|s| !s.is_empty()),
    ) else {
        return None;
    };

    let redirect_uri = args.google_redirect_uri.clone().unwrap_or_else(|| {
        let base = args
            .public_url
            .as_deref()
            .unwrap_or("https://skithus.hejai.se")
            .trim_end_matches('/');
        format!("{base}/auth/google/callback")
    });

    let mut settings = GoogleOidcSettings::google_defaults(client_id, client_secret, redirect_uri);
    settings.allowed_domains = split_csv(&args.google_allowed_domains);
    settings.allowed_emails = split_csv(&args.google_allowed_emails);
    if let Some(ep) = &args.google_auth_endpoint {
        settings.auth_endpoint.clone_from(ep);
    }
    if let Some(ep) = &args.google_token_endpoint {
        settings.token_endpoint.clone_from(ep);
    }
    if let Some(ep) = &args.google_userinfo_endpoint {
        settings.userinfo_endpoint.clone_from(ep);
    }
    Some(settings)
}

fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}
