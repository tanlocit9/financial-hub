use crate::{db, required, App};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{Response, StatusCode, Url};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, time::Instant};
use uuid::Uuid;

pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Gmail,
    Calendar,
}

impl Service {
    pub fn key(self) -> &'static str {
        match self {
            Self::Gmail => "gmail",
            Self::Calendar => "calendar",
        }
    }

    fn scope(self) -> &'static str {
        match self {
            Self::Gmail => "https://www.googleapis.com/auth/gmail.readonly",
            Self::Calendar => "https://www.googleapis.com/auth/calendar.events.owned",
        }
    }
}

pub struct Pending {
    state: String,
    verifier: String,
    redirect: String,
    created: Instant,
    service: Service,
}

#[derive(Deserialize)]
pub struct Callback {
    state: String,
    code: Option<String>,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    refresh_token: Option<String>,
}

pub async fn start(app: &App, service: Service, redirect: String) -> Result<Url> {
    let id = required("FINANCE_GOOGLE_CLIENT_ID")?;
    required("FINANCE_GOOGLE_CLIENT_SECRET")?;
    let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let state = Uuid::new_v4().simple().to_string();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", id.as_str()),
        ("redirect_uri", &redirect),
        ("response_type", "code"),
        ("scope", service.scope()),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    *app.oauth.lock().await = Some(Pending {
        state,
        verifier,
        redirect,
        created: Instant::now(),
        service,
    });
    Ok(url)
}

pub async fn finish(app: &App, callback: Callback) -> Result<()> {
    let pending = {
        let mut guard = app.oauth.lock().await;
        ensure!(
            guard
                .as_ref()
                .is_some_and(|p| p.state == callback.state && p.created.elapsed().as_secs() < 600),
            "The OAuth session is expired or invalid"
        );
        guard.take().expect("checked pending session")
    };
    let code = callback.code.context("Google access was not granted")?;
    let response = app
        .http
        .post(TOKEN_URL)
        .form(&[
            ("client_id", required("FINANCE_GOOGLE_CLIENT_ID")?),
            ("client_secret", required("FINANCE_GOOGLE_CLIENT_SECRET")?),
            ("code", code),
            ("code_verifier", pending.verifier),
            ("redirect_uri", pending.redirect),
            ("grant_type", "authorization_code".into()),
        ])
        .send()
        .await
        .context("Could not connect to Google OAuth")?;
    ensure!(
        response.status().is_success(),
        "Google rejected the OAuth code"
    );
    let token: Token = response.json().await.context("Invalid OAuth response")?;
    let refresh = token
        .refresh_token
        .context("Google did not return a refresh token")?;
    let secrets = app.dir.join("tokens");
    db::private_dir(&secrets)?;
    let mut file = tempfile::NamedTempFile::new_in(&secrets)?;
    private_token_file(file.path())?;
    file.write_all(refresh.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(secrets.join(pending.service.key()))
        .context("Could not save the token")?;
    #[cfg(unix)]
    fs::File::open(&secrets)?.sync_all()?;
    db::set(&app.db, pending.service.key(), "connected").await?;
    Ok(())
}

pub async fn token(app: &App, service: Service) -> Result<String> {
    let path = app.dir.join("tokens").join(service.key());
    private_token_file(&path)?;
    let refresh =
        fs::read_to_string(path).context("Open the app to connect your Google account")?;
    let response = app
        .http
        .post(TOKEN_URL)
        .form(&[
            ("client_id", required("FINANCE_GOOGLE_CLIENT_ID")?),
            ("client_secret", required("FINANCE_GOOGLE_CLIENT_SECRET")?),
            ("refresh_token", refresh),
            ("grant_type", "refresh_token".into()),
        ])
        .send()
        .await
        .context("Could not connect to Google OAuth")?;
    if !response.status().is_success() {
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        if body["error"] == "invalid_grant" {
            db::set(&app.db, service.key(), "reconnect").await?;
            anyhow::bail!("The token is no longer valid. Open the app to reconnect");
        }
        anyhow::bail!("Google rejected the token refresh");
    }
    let token: Token = response.json().await.context("Invalid OAuth response")?;
    Ok(token.access_token)
}

pub async fn check(app: &App, service: Service, response: &Response) -> Result<()> {
    if response.status() == StatusCode::UNAUTHORIZED {
        db::set(&app.db, service.key(), "reconnect").await?;
        anyhow::bail!("Google requires you to reconnect");
    }
    ensure!(
        response.status().is_success(),
        "Google API returned HTTP {}",
        response.status().as_u16()
    );
    Ok(())
}

fn private_token_file(path: &std::path::Path) -> Result<()> {
    let metadata =
        fs::symlink_metadata(path).context("Open the app to connect your Google account")?;
    ensure!(metadata.is_file(), "The token path must be a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "The data directory must support 0600 permissions for token files. On WSL, use a directory in your Linux home"
        );
    }
    Ok(())
}
