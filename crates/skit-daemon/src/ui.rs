use std::fmt::Write as _;
use std::str::FromStr;

use axum::Form;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use pulldown_cmark::{Options, Parser, html};
use serde::Deserialize;
use skit_core::models::{RepoVisibility, UserRole};
use skit_core::traits::auth::{AuthOutcome, AuthRequest};
use skit_core::{
    BareRepo, DEFAULT_LICENSE_SPDX, RepoStack, ScaffoldOptions, audit_bare_repo,
    derive_repo_name_from_url, render_repo_scaffold, validate_import_url, validate_slug,
};

use crate::state::{ApiError, AppState};

const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../skithus_logo.png");

pub async fn logo_png() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        LOGO_PNG_BYTES,
    )
        .into_response()
}

pub async fn dashboard(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Html<String>, ApiError> {
    if state.config.require_auth_for_ui && state.authenticate_headers(&headers).await.is_err() {
        return Ok(Html(funnel_login_gate(state.oidc.is_some())));
    }

    let repos = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.list_repositories_with_owners()?
    };

    let mut rows = String::new();
    if repos.is_empty() {
        rows.push_str(
            "<p>The outhouse is spotless — no repos yet. \
             <a href=\"/ui/new\">Start your first repo</a> or read the <a href=\"/ui/start\">30-second Quick Start</a>.</p>",
        );
    } else {
        rows.push_str(
            "<table><thead><tr><th>Repo</th><th>About</th><th>Deed</th></tr></thead><tbody>",
        );
        for (owner, repo) in repos {
            let license = repo.license_spdx.as_deref().unwrap_or("Apache-2.0");
            let _ = write!(
                rows,
                "<tr><td><a href=\"/ui/{o}/{n}\"><strong>{o}/{n}</strong></a></td>\
                 <td>{d}</td><td><code>{lic}</code></td></tr>",
                o = escape_html(&owner),
                n = escape_html(&repo.name),
                d = escape_html(&repo.description),
                lic = escape_html(license),
            );
        }
        rows.push_str("</tbody></table>");
    }

    let google_btn = if state.oidc.is_some() {
        "<a class=\"btn-outline\" href=\"/auth/google/login\">Sign in with Google</a> "
    } else {
        ""
    };

    Ok(Html(page_shell(
        "SkitHus",
        &format!(
            "<div class=\"bar\"><a class=\"brand\" href=\"/\"><img class=\"logo\" src=\"/assets/logo.png\" alt=\"SkitHus\"/><h1>SkitHus</h1></a>\
             <div><a class=\"btn-outline\" href=\"/ui/start\">Quick Start</a> {google_btn}\
             <a class=\"btn-outline\" href=\"/ui/import\">Import GitHub</a> \
             <a class=\"btn\" href=\"/ui/new\">+ New Repo</a></div></div>\
             <p class=\"muted\">Drop your code, not your standards. Boring Git &amp; SQLite underneath.</p>\
             <h2>Repositories</h2>\
             {rows}"
        ),
    )))
}

pub async fn getting_started(State(state): State<AppState>) -> Html<String> {
    let google_link = if state.oidc.is_some() {
        "<p><a class=\"btn\" href=\"/auth/google/login\">Sign in with Google</a></p>"
    } else {
        "<p class=\"muted\"><em>Google sign-in activates once <code>SKITHUS_GOOGLE_OIDC_CLIENT_ID</code> is set on the GB10.</em></p>"
    };
    let public_url = state
        .config
        .public_url
        .as_deref()
        .unwrap_or("https://<your-skithus-url>");

    Html(page_shell(
        "Quick Start — SkitHus",
        &format!(
            "<p><a href=\"/\">&larr; Back to outhouse</a></p>\
             <h1>Quick Start</h1>\
             <p><strong>Need an account on this hosted instance?</strong> This server is invite-only — \
             email <a href=\"mailto:jonas@hejai.se\"><strong>jonas@hejai.se</strong></a> with your Google email \
             so Jonas can add you before you sign in.</p>\
             <ol>\
               <li><strong>Sign in with Google &amp; enable Drive backup</strong><br/>\
                   Sign in with your invited Google account. SkitHus asks only for <code>drive.file</code> so atomic snapshots back up to your own <code>SkitHus-Backups</code> folder — never touching your other Drive files.\
                   {google_link}</li>\
               <li><strong>Start your first repo (browser or local <code>skit</code> CLI)</strong><br/>\
                   Click <a href=\"/ui/new\"><strong>+ New Repo</strong></a> (standard default gives <code>Apache-2.0</code>, short <code>AGENTS.md</code> + <code>SKILLS.md</code>, <code>uv</code>/<code>pixi</code>, <code>ruff</code>, and tests — or pick <em>Blank</em>).<br/>\
                   Or install the optional <code>skit</code> CLI locally (works alongside normal <code>git</code>):\
                   <pre>cargo install --git https://github.com/joenaess/skithus skit-cli\n\
export SKITHUS_SERVER=\"{u}\"\n\
export SKITHUS_TOKEN=\"&lt;your-token&gt;\"\n\
skit init my-first-repo</pre>\
                   <em>No Rust installed?</em> Grab a prebuilt Linux binary from \
                   <a href=\"https://github.com/joenaess/skithus/releases\">GitHub Releases</a>.</li>\
               <li><strong>Clone &amp; push with standard <code>git</code></strong>\
                   <pre>git clone {u}/&lt;you&gt;/my-first-repo.git</pre></li>\
             </ol>\
             <p class=\"muted\">Want to run your own local SkitHus server instead? Follow the step-by-step guide in the \
             <a href=\"https://github.com/joenaess/skithus#run-your-own-local-instance-step-by-step\">README on GitHub</a>.</p>",
            u = escape_html(public_url)
        ),
    ))
}

fn funnel_login_gate(oidc_enabled: bool) -> String {
    let action = if oidc_enabled {
        "<p><a class=\"btn\" href=\"/auth/google/login\">Sign in with Google</a></p>"
    } else {
        "<p>Sign in with a Bearer token or configure Google OIDC on <code>skitd</code>.</p>"
    };
    page_shell(
        "Sign In — SkitHus",
        &format!(
            "<div class=\"gate\">\
             <img class=\"logo-lg\" src=\"/assets/logo.png\" alt=\"SkitHus logo\"/>\
             <h1>SkitHus</h1>\
             <p class=\"muted\">Private outhouse forge by Jonas Lind &amp; HejAI AB. Invited members only.</p>\
             {action}\
             <p><a href=\"/ui/start\">Quick Start &rarr;</a></p>\
             </div>"
        ),
    )
}

pub async fn new_repo_form(State(state): State<AppState>, headers: HeaderMap) -> Html<String> {
    let signed_in_user = state
        .authenticate_headers(&headers)
        .await
        .ok()
        .map(|s| s.username);

    let auth_field = if let Some(user) = signed_in_user {
        format!(
            "<p class=\"muted\">Signed in as <strong>{}</strong> — ready to plant!</p>",
            escape_html(&user)
        )
    } else {
        "<label>API token (or <a href=\"/auth/google/login\">Sign in with Google</a> first)<br/>\
           <input name=\"token\" type=\"password\" required placeholder=\"skit_...\"/>\
         </label>"
            .to_string()
    };

    Html(page_shell(
        "New Repo — SkitHus",
        &format!(
            "<p><a href=\"/\">&larr; Back to outhouse</a></p>\
             <h1>Plant a New Repo</h1>\
             <p class=\"muted\">Pick your standard default (<code>Apache-2.0</code>, short <code>AGENTS.md</code> + <code>SKILLS.md</code>, linting &amp; starter tests) or start blank.</p>\
             <form method=\"post\" action=\"/ui/new\" class=\"stack\">\
               <label>1. Repo name (lowercase slug)<br/>\
                 <input name=\"name\" required placeholder=\"my-lab\" pattern=\"[a-z0-9][a-z0-9_-]*\"/>\
               </label>\
               <label>2. Setup mode<br/>\
                 <select name=\"mode\">\
                   <option value=\"default\" selected>Standard default (recommended — agents, skills, lint &amp; tests)</option>\
                   <option value=\"blank\">Blank empty repo (choose your own / git push existing)</option>\
                 </select>\
               </label>\
               <label>3. Language stack (used for Standard default)<br/>\
                 <select name=\"stack\">\
                   <option value=\"python\" selected>Python — uv + ruff + pytest (default)</option>\
                   <option value=\"python-rust\">Python + Rust — pixi + uv + ruff + cargo clippy</option>\
                   <option value=\"rust\">Rust — pixi + cargo fmt/clippy/test</option>\
                   <option value=\"generic\">Generic — pixi + agent/skill docs</option>\
                 </select>\
               </label>\
               <label>4. Short description (optional)<br/>\
                 <input name=\"description\" placeholder=\"Small experiment that might work\"/>\
               </label>\
               {auth_field}\
               <button type=\"submit\" class=\"btn\">Create repo</button>\
             </form>"
        ),
    ))
}

#[derive(Debug, Deserialize)]
pub struct NewRepoForm {
    pub name: String,
    pub mode: Option<String>,
    pub stack: Option<String>,
    pub description: Option<String>,
    pub token: Option<String>,
}

pub async fn create_repo_from_form(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<NewRepoForm>,
) -> Result<Response, ApiError> {
    let subject = if let Some(tok) = form
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match state
            .auth
            .authenticate(&AuthRequest::BearerToken {
                token: tok.to_string(),
            })
            .await?
        {
            AuthOutcome::Authenticated(s) => s,
            AuthOutcome::Denied { reason } => return Err(ApiError::unauthorized(reason)),
        }
    } else {
        state.authenticate_headers(&headers).await?
    };

    let name = form.name.trim().to_string();
    validate_slug(&name)?;
    let is_blank = form.mode.as_deref() == Some("blank");
    let stack = form
        .stack
        .as_deref()
        .map(RepoStack::from_str)
        .transpose()?
        .unwrap_or(RepoStack::Python);
    let description = form
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Created on SkitHus")
        .to_string();

    let bare_path = state.bare_repo_path(&subject.username, &name);
    let bare = BareRepo::init(&bare_path, "main")?;

    if !is_blank {
        let mut opts = ScaffoldOptions::new(&subject.username, &name, stack);
        opts.description.clone_from(&description);
        let files = render_repo_scaffold(&opts)?;
        let email = format!("{}@skithus.local", subject.username);
        bare.seed_initial_commit("main", &subject.username, &email, &files)?;
    }

    {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.create_repository(
            subject.user_id,
            &name,
            &description,
            "main",
            RepoVisibility::Tailnet,
            Some(DEFAULT_LICENSE_SPDX),
        )?;
    }

    Ok(Redirect::to(&format!("/ui/{}/{name}", subject.username)).into_response())
}

pub async fn import_repo_form(State(state): State<AppState>, headers: HeaderMap) -> Html<String> {
    let signed_in_user = state
        .authenticate_headers(&headers)
        .await
        .ok()
        .map(|s| s.username);

    let auth_field = if let Some(user) = signed_in_user {
        format!(
            "<p class=\"muted\">Signed in as <strong>{}</strong> — ready to import!</p>",
            escape_html(&user)
        )
    } else {
        "<label>SkitHus API token (or <a href=\"/auth/google/login\">Sign in with Google</a> first)<br/>\
           <input name=\"token\" type=\"password\" required placeholder=\"skit_...\"/>\
         </label>"
            .to_string()
    };

    Html(page_shell(
        "Import from GitHub — SkitHus",
        &format!(
            "<p><a href=\"/\">&larr; Back to outhouse</a></p>\
             <h1>Import from GitHub (or any Git HTTPS URL)</h1>\
             <p class=\"muted\">Pulls all branches and tags into SkitHus. Private repo tokens are used once for cloning and never stored.</p>\
             <form method=\"post\" action=\"/ui/import\" class=\"stack\">\
               <label>GitHub / Git HTTPS URL<br/>\
                 <input name=\"source_url\" type=\"url\" required placeholder=\"https://github.com/owner/repo\"/>\
               </label>\
               <label>Repo name on SkitHus (optional — derived from URL if blank)<br/>\
                 <input name=\"name\" placeholder=\"my-repo\" pattern=\"[a-z0-9][a-z0-9_-]*\"/>\
               </label>\
               <label>Short description (optional)<br/>\
                 <input name=\"description\" placeholder=\"Imported from GitHub\"/>\
               </label>\
               <label>GitHub token (optional — only for private GitHub repos; never stored)<br/>\
                 <input name=\"source_token\" type=\"password\" placeholder=\"ghp_... or github_pat_...\"/>\
               </label>\
               {auth_field}\
               <button type=\"submit\" class=\"btn\">Import repo</button>\
             </form>"
        ),
    ))
}

#[derive(Debug, Deserialize)]
pub struct ImportRepoForm {
    pub source_url: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub source_token: Option<String>,
    pub token: Option<String>,
}

pub async fn import_repo_from_form(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<ImportRepoForm>,
) -> Result<Response, ApiError> {
    let subject = if let Some(tok) = form
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match state
            .auth
            .authenticate(&AuthRequest::BearerToken {
                token: tok.to_string(),
            })
            .await?
        {
            AuthOutcome::Authenticated(s) => s,
            AuthOutcome::Denied { reason } => return Err(ApiError::unauthorized(reason)),
        }
    } else {
        state.authenticate_headers(&headers).await?
    };

    let source_url = form.source_url.trim().to_string();
    validate_import_url(&source_url)?;

    let repo_name = match form
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(custom) => {
            validate_slug(custom)?;
            custom.to_string()
        }
        None => derive_repo_name_from_url(&source_url)?,
    };

    let bare_path = state.bare_repo_path(&subject.username, &repo_name);
    if bare_path.exists() {
        return Err(ApiError::conflict(format!(
            "repository '{}/{repo_name}' already exists",
            subject.username
        )));
    }

    let src_url_bg = source_url.clone();
    let src_tok_bg = form
        .source_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let bare_path_bg = bare_path.clone();
    let (bare, default_branch) = tokio::task::spawn_blocking(move || {
        BareRepo::import_from_url(&bare_path_bg, &src_url_bg, src_tok_bg.as_deref())
    })
    .await
    .map_err(|e| ApiError::internal(format!("import worker panicked: {e}")))??;

    let default_ref = format!("refs/heads/{default_branch}");
    let detected_spdx = bare
        .resolve_ref(&default_ref)?
        .and_then(|_| audit_bare_repo(&bare, &default_ref, None).ok())
        .and_then(|r| r.detected_license_spdx);

    let description = form
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("Imported from {source_url}"), str::to_string);

    {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.create_repository(
            subject.user_id,
            &repo_name,
            &description,
            &default_branch,
            RepoVisibility::Tailnet,
            detected_spdx.as_deref(),
        )?;
    }

    Ok(Redirect::to(&format!("/ui/{}/{repo_name}", subject.username)).into_response())
}

pub async fn repo_overview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Html<String>, ApiError> {
    if state.config.require_auth_for_ui && state.authenticate_headers(&headers).await.is_err() {
        return Ok(Html(funnel_login_gate(state.oidc.is_some())));
    }
    let (repo, experiments, nudges) = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        let experiments = store.list_experiments(repo.id)?;
        let nudges = store.list_nudges(repo.id)?;
        (repo, experiments, nudges)
    };

    let bare = BareRepo::open(&state.bare_repo_path(&owner, &name))?;
    let default_ref = format!("refs/heads/{}", repo.default_branch);
    let tree = bare.list_tree(&default_ref)?;
    let readme_md = bare
        .read_file_at_ref(&default_ref, "README.md")?
        .unwrap_or_else(|| "_No README.md yet._".to_string());
    let readme_html = render_markdown(&readme_md);

    let mut md_links = String::from("<ul>");
    for file in &tree {
        if file
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("md"))
        {
            let _ = write!(
                md_links,
                "<li><a href=\"/ui/{o}/{n}/doc/{f}\"><code>{f}</code></a></li>",
                o = escape_html(&owner),
                n = escape_html(&name),
                f = escape_html(file)
            );
        }
    }
    md_links.push_str("</ul>");

    let mut petri_list = String::from("<ul>");
    for exp in &experiments {
        let _ = write!(
            petri_list,
            "<li><code>{}</code> [{}] — {}</li>",
            escape_html(&exp.petri_ref),
            escape_html(exp.status.as_str()),
            escape_html(&exp.title)
        );
    }
    if experiments.is_empty() {
        petri_list.push_str("<li class=\"muted\">No petri dishes growing yet.</li>");
    }
    petri_list.push_str("</ul>");

    let mut nudge_list = String::from("<ul>");
    for n in &nudges {
        let _ = write!(
            nudge_list,
            "<li>#{} <code>{}</code> &rarr; <code>{}</code> [{}] — {}</li>",
            n.number,
            escape_html(&n.source_ref),
            escape_html(&n.target_branch),
            escape_html(n.status.as_str()),
            escape_html(&n.title)
        );
    }
    if nudges.is_empty() {
        nudge_list.push_str("<li class=\"muted\">No nudges waiting to weld.</li>");
    }
    nudge_list.push_str("</ul>");

    let deed = repo.license_spdx.as_deref().unwrap_or(DEFAULT_LICENSE_SPDX);
    let body = format!(
        "<p><a href=\"/\">&larr; All repos</a></p>\
         <h1>{o}/{n}</h1>\
         <p>{desc} &middot; Deed: <code>{deed}</code></p>\
         <pre>git clone http://&lt;user&gt;:&lt;token&gt;@&lt;host&gt;/{o}/{n}.git</pre>\
         <h2>Petri Dishes</h2>{petri_list}\
         <h2>Nudges</h2>{nudge_list}\
         <h2>Docs &amp; Agent Skills</h2>{md_links}\
         <hr/><article>{readme_html}</article>\
         <hr/>\
         <details><summary><strong>Danger Zone — Flush this repository</strong></summary>\
           <p class=\"muted\">Permanently removes <code>{o}/{n}</code> from SkitHus (DB + bare Git repo). Type <code>{n}</code> to confirm.</p>\
           <form method=\"post\" action=\"/ui/{o}/{n}/flush\" class=\"stack\">\
             <label>Confirm repo name<br/>\
               <input name=\"confirm_name\" required placeholder=\"{n}\"/>\
             </label>\
             <button type=\"submit\" class=\"btn-danger\">Flush repository</button>\
           </form>\
         </details>",
        o = escape_html(&owner),
        n = escape_html(&name),
        desc = escape_html(&repo.description),
        deed = escape_html(deed),
    );

    Ok(Html(page_shell(
        &format!("{owner}/{name} — SkitHus"),
        &body,
    )))
}

#[derive(Debug, Deserialize)]
pub struct FlushRepoForm {
    pub confirm_name: String,
    pub token: Option<String>,
}

pub async fn flush_repo_from_form(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Form(form): Form<FlushRepoForm>,
) -> Result<Response, ApiError> {
    let subject = if let Some(tok) = form
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match state
            .auth
            .authenticate(&AuthRequest::BearerToken {
                token: tok.to_string(),
            })
            .await?
        {
            AuthOutcome::Authenticated(s) => s,
            AuthOutcome::Denied { reason } => return Err(ApiError::unauthorized(reason)),
        }
    } else {
        state.authenticate_headers(&headers).await?
    };

    if form.confirm_name.trim() != name {
        return Err(ApiError::bad_request(format!(
            "confirmation mismatch: type '{name}' exactly to flush this repository"
        )));
    }

    let repo = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?
    };

    if subject.user_id != repo.owner_id && subject.role != UserRole::Admin {
        return Err(ApiError::forbidden(
            "only the repository owner or an admin can flush a repository",
        ));
    }

    {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        store.delete_repository(repo.id)?;
    }
    let bare_path = state.bare_repo_path(&owner, &name);
    if bare_path.exists() {
        std::fs::remove_dir_all(&bare_path)
            .map_err(|e| ApiError::internal(format!("failed removing bare repo: {e}")))?;
    }

    Ok(Redirect::to("/").into_response())
}

pub async fn repo_markdown_doc(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, name, doc_path)): Path<(String, String, String)>,
) -> Result<Html<String>, ApiError> {
    if state.config.require_auth_for_ui && state.authenticate_headers(&headers).await.is_err() {
        return Ok(Html(funnel_login_gate(state.oidc.is_some())));
    }
    let default_branch = {
        let store = state
            .store
            .lock()
            .map_err(|_| ApiError::internal("store lock poisoned"))?;
        let repo = store
            .get_repository_by_owner_and_name(&owner, &name)?
            .ok_or_else(|| ApiError::not_found(format!("repo '{owner}/{name}' not found")))?;
        repo.default_branch
    };

    let bare = BareRepo::open(&state.bare_repo_path(&owner, &name))?;
    let default_ref = format!("refs/heads/{default_branch}");
    let contents = bare
        .read_file_at_ref(&default_ref, &doc_path)?
        .ok_or_else(|| ApiError::not_found(format!("document '{doc_path}' not found")))?;

    let rendered = render_markdown(&contents);
    let body = format!(
        "<p><a href=\"/ui/{o}/{n}\">&larr; Back to {o}/{n}</a></p>\
         <p class=\"muted\"><code>{p}</code></p>\
         <article>{rendered}</article>",
        o = escape_html(&owner),
        n = escape_html(&name),
        p = escape_html(&doc_path),
    );
    Ok(Html(page_shell(
        &format!("{doc_path} — {owner}/{name}"),
        &body,
    )))
}

fn render_markdown(input: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(input, options);
    let mut out = String::new();
    html::push_html(&mut out, parser);
    out
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

fn page_shell(title: &str, body: &str) -> String {
    format!(
        "<!doctype html>\
         <html lang=\"en\">\
         <head><meta charset=\"utf-8\"/><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"/>\
         <link rel=\"icon\" type=\"image/png\" href=\"/assets/logo.png\"/>\
         <title>{t}</title>\
         <style>\
         body{{font-family:ui-sans-serif,system-ui,sans-serif;max-width:52rem;margin:2rem auto;padding:0 1rem;line-height:1.55;color:#111;background:#fff}}\
         .bar{{display:flex;align-items:center;justify-content:space-between;gap:1rem;flex-wrap:wrap;border-bottom:2px solid #111;padding-bottom:.6rem}}\
         .brand{{display:inline-flex;align-items:center;gap:.65rem;text-decoration:none;color:#111}}\
         .brand h1{{margin:0}}\
         .logo{{width:44px;height:44px;object-fit:contain;border-radius:6px}}\
         .logo-lg{{width:128px;height:128px;object-fit:contain;border-radius:12px}}\
         .gate{{margin-top:1.5rem}}\
         .muted{{color:#555}}\
         .btn{{display:inline-block;padding:.4rem .8rem;border:1.5px solid #111;background:#111;color:#fff;text-decoration:none;font:inherit;cursor:pointer}}\
         .btn:hover{{background:#333}}\
         .btn-outline{{display:inline-block;padding:.4rem .8rem;border:1.5px solid #111;background:#fff;color:#111;text-decoration:none;font:inherit}}\
         .btn-outline:hover{{background:#f4f4f5}}\
         .btn-danger{{display:inline-block;padding:.4rem .8rem;border:1.5px solid #b91c1c;background:#b91c1c;color:#fff;font:inherit;cursor:pointer}}\
         .btn-danger:hover{{background:#991b1b}}\
         .stack{{display:flex;flex-direction:column;gap:.8rem;max-width:30rem}}\
         input,select{{width:100%;padding:.45rem;border:1px solid #999;font:inherit;box-sizing:border-box}}\
         table{{width:100%;border-collapse:collapse}}th,td{{text-align:left;padding:.45rem;border-bottom:1px solid #ddd}}\
         code,pre{{font-family:ui-monospace,monospace;background:#f4f4f5;padding:.1rem .3rem}}pre{{padding:.75rem;overflow-x:auto}}\
         a{{color:#0f5132}}hr{{border:0;border-top:1px solid #ddd;margin:1.5rem 0}}\
         footer{{margin-top:3rem;padding-top:.75rem;border-top:1px solid #ddd;font-size:.85rem;color:#555}}\
         </style></head>\
         <body>{body}\
         <footer>SkitHus &middot; Built by <strong>Jonas Lind</strong> &amp; <strong>HejAI AB</strong> (Sweden) &middot; Apache-2.0</footer>\
         </body></html>",
        t = escape_html(title)
    )
}
