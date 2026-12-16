//! `farai login`/`logout`/`whoami`/`projects`/`sessions` for the farai
//! platform (ADR 0009). In the public build these are top-level commands; in
//! the default (local-harness) build the same entry points sit under
//! `farai platform <command>` so they do not collide with the local login.

use anyhow::Context as _;
use farai_platform_client::client::PlatformClient;
use farai_platform_client::credential_store::PlatformCredentialStore;
use farai_platform_client::credential_store::platform_credential_store;
use farai_platform_client::cloud::LoginOutcome;
use farai_platform_client::cloud::ensure_fresh_platform_token;
use farai_platform_client::cloud::perform_login;
use farai_platform_client::cloud::perform_logout;
use farai_platform_client::config::load_cloud_config;
use farai_platform_client::config::save_cloud_config;
use std::io::IsTerminal as _;

fn store() -> anyhow::Result<PlatformCredentialStore> {
    platform_credential_store()
}

fn keyring_unavailable_hint(err: &anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!("{err:#}")
}

/// Resolve the control-api URL: explicit `--cloud-url` wins, otherwise reuse
/// the one stored at login.
fn resolve_api_url(cloud_url: Option<&str>) -> anyhow::Result<String> {
    if let Some(url) = cloud_url {
        anyhow::ensure!(
            url.starts_with("http://") || url.starts_with("https://"),
            "--cloud-url must be an http(s) URL"
        );
        return Ok(url.trim_end_matches('/').to_string());
    }
    if let Some(config) = load_cloud_config()? {
        return Ok(config.api_url);
    }
    anyhow::bail!("no cloud URL known; pass --cloud-url <url> on first login");
}

pub async fn platform_login(cloud_url: Option<String>, org: Option<String>) -> anyhow::Result<()> {
    let api_url = resolve_api_url(cloud_url.as_deref())?;
    eprintln!("logging in to {api_url} …");
    let outcome = perform_login(&store()?, &api_url, org.as_deref(), |authorization| {
        eprintln!();
        eprintln!("open this URL in your browser to approve the login:");
        match &authorization.verification_uri_complete {
            Some(complete) => eprintln!("  {complete}"),
            None => eprintln!("  {}", authorization.verification_uri),
        }
        eprintln!("user code: {}", authorization.user_code);
        eprintln!("waiting for approval …");
    })
    .await
    .map_err(|err| keyring_unavailable_hint(&err))?;
    match outcome {
        LoginOutcome::LoggedIn { org_id, role } => {
            println!("logged in (org {org_id}, role {role})");
        }
        LoginOutcome::NeedsOrgSelection(memberships) => {
            eprintln!("you belong to several organizations:");
            for membership in &memberships {
                eprintln!(
                    "  {}  {}  ({})",
                    membership.org_id, membership.org_name, membership.role
                );
            }
            eprintln!("rerun login with --org <org-id>");
            std::process::exit(1);
        }
    }
    Ok(())
}

pub async fn platform_logout() -> anyhow::Result<()> {
    perform_logout(&store()?).await?;
    println!("logged out");
    Ok(())
}

async fn platform_client() -> anyhow::Result<PlatformClient> {
    let fresh = ensure_fresh_platform_token(&store()?).await?;
    Ok(PlatformClient::new(
        farai_platform_client::cloud::http_client(),
        &fresh.config.api_url,
        &fresh.access_token,
    ))
}

pub async fn platform_whoami() -> anyhow::Result<()> {
    let client = platform_client().await?;
    let me = client.me().await?;
    println!("user id: {}", me.user_id);
    println!("org: {} (role {})", me.org_id, me.role);
    if !me.memberships.is_empty() {
        println!("memberships:");
        for membership in &me.memberships {
            println!(
                "  {}  {}  ({})",
                membership.org_id, membership.org_name, membership.role
            );
        }
    }
    Ok(())
}

pub async fn platform_projects_list() -> anyhow::Result<()> {
    let client = platform_client().await?;
    let projects = client.list_projects().await?;
    if projects.is_empty() {
        println!("no projects yet; create one with `farai projects create <name>`");
    }
    for project in &projects {
        let state = if project.attested_at.is_some() {
            "attested"
        } else {
            "unattested"
        };
        println!("{}  {}  ({state})", project.id, project.name);
    }
    Ok(())
}

pub async fn platform_projects_create(name: &str) -> anyhow::Result<()> {
    let client = platform_client().await?;
    let project = client.create_project(name).await?;
    println!("created project {}  ({})", project.name, project.id);
    println!(
        "sessions require an attested project; attest it explicitly with `farai projects attest {} --statement \"<why you authorize this project>\"`",
        project.id
    );
    Ok(())
}

pub async fn platform_projects_attest(id: &str, statement: Option<String>) -> anyhow::Result<()> {
    let statement = match statement {
        Some(statement) if !statement.trim().is_empty() => statement,
        Some(_) => anyhow::bail!("attestation statement must not be empty"),
        None => {
            if !std::io::stdin().is_terminal() {
                anyhow::bail!(
                    "attestation is your explicit authorization statement; pass it with `--statement <text>`"
                );
            }
            eprintln!(
                "Attestation is your explicit authorization statement for this project; it is recorded in the audit log."
            );
            eprint!("statement: ");
            let mut line = String::new();
            std::io::stdin()
                .read_line(&mut line)
                .context("reading attestation statement")?;
            let line = line.trim().to_string();
            if line.is_empty() {
                anyhow::bail!("attestation statement must not be empty");
            }
            line
        }
    };
    let client = platform_client().await?;
    client.attest_project(id, &statement).await?;
    println!("project {id} attested");
    Ok(())
}

pub async fn platform_projects_use(id: &str) -> anyhow::Result<()> {
    let client = platform_client().await?;
    let projects = client.list_projects().await?;
    let project = projects
        .iter()
        .find(|project| project.id == id)
        .ok_or_else(|| anyhow::anyhow!("no project {id} in your org"))?;
    let mut config = load_cloud_config()?
        .ok_or_else(|| anyhow::anyhow!("not logged in; run `farai login` first"))?;
    config.default_project = Some(project.id.clone());
    save_cloud_config(&config)?;
    println!("default project set to {}  ({})", project.name, project.id);
    Ok(())
}

pub async fn platform_sessions_list() -> anyhow::Result<()> {
    let client = platform_client().await?;
    let sessions = client.list_sessions().await?;
    if sessions.is_empty() {
        println!("no sessions");
    }
    for session in &sessions {
        println!(
            "{}  {:<10} project {}",
            session.id, session.status, session.project_id
        );
    }
    Ok(())
}

pub async fn platform_sessions_create(project: Option<String>) -> anyhow::Result<()> {
    let client = platform_client().await?;
    let project_id = match project {
        Some(project) => project,
        None => load_cloud_config()?
            .and_then(|config| config.default_project)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no default project; pass --project <id> or run `farai projects use <id>`"
                )
            })?,
    };
    let session = client.create_session(&project_id).await?;
    println!(
        "created session {}  (status {})",
        session.id, session.status
    );
    Ok(())
}

pub async fn platform_sessions_stop(id: &str) -> anyhow::Result<()> {
    let client = platform_client().await?;
    client.stop_session(id).await?;
    println!("stopped session {id}");
    Ok(())
}
