use super::mime::Message;
use crate::{
    db,
    google::{self, Service},
    App,
};
use anyhow::{ensure, Context, Result};
use reqwest::Url;
use serde::Deserialize;
use std::env;

type Json = serde_json::Value;
pub(super) const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me/";
const INBOX: &str = "INBOX";
const STATEMENT_LABEL_SETTING: &str = "gmail_preview_label";

pub(super) async fn get(app: &App, token: &str, url: Url) -> Result<Json> {
    let response = app
        .http
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .context("Could not connect to Gmail")?;
    google::check(app, Service::Gmail, &response).await?;
    response.json().await.context("Invalid Gmail response")
}

pub(super) fn url(segments: &[&str]) -> Result<Url> {
    let mut url = Url::parse(API)?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid Gmail URL"))?
        .pop_if_empty()
        .extend(segments.iter().copied());
    Ok(url)
}

pub(super) async fn get_message(app: &App, token: &str, id: &str) -> Result<Message> {
    let mut url = url(&["messages", id])?;
    url.query_pairs_mut().append_pair("format", "full");
    serde_json::from_value(get(app, token, url).await?).context("Invalid Gmail message data")
}

#[derive(Deserialize)]
pub struct Label {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
struct Labels {
    #[serde(default)]
    labels: Vec<Label>,
}

pub(super) async fn labels_with_token(app: &App, token: &str, api: &Url) -> Result<Vec<Label>> {
    let labels: Labels = serde_json::from_value(get(app, token, api.join("labels")?).await?)
        .context("Invalid Gmail label list")?;
    Ok(labels.labels)
}

pub async fn labels(app: &App) -> Result<Vec<Label>> {
    let token = google::token(app, Service::Gmail).await?;
    let mut labels = labels_with_token(app, &token, &Url::parse(API)?).await?;
    labels.sort_by(|a, b| (a.id != INBOX, &a.name).cmp(&(b.id != INBOX, &b.name)));
    Ok(labels)
}

pub fn display_label(name: &str) -> &str {
    match name {
        INBOX => "Inbox",
        _ => name,
    }
}

pub async fn selected_label(app: &App) -> Result<String> {
    Ok(db::setting(&app.db, STATEMENT_LABEL_SETTING)
        .await
        .context("Could not read the saved Gmail label")?
        .or_else(|| env::var("FINANCE_VIB_LABEL").ok())
        .unwrap_or_else(|| "finance/vib-statement".to_owned()))
}

pub async fn save_label(app: &App, name: &str) -> Result<()> {
    ensure!(
        labels(app).await?.iter().any(|label| label.name == name),
        "The Gmail label is no longer available. Choose another label"
    );
    db::set(&app.db, STATEMENT_LABEL_SETTING, name)
        .await
        .context("Could not save the Gmail label")
}

pub async fn verify(app: &App) -> Result<String> {
    let token = google::token(app, Service::Gmail).await?;
    verify_with_token(app, &token, Url::parse(API)?).await
}

pub(crate) async fn verify_with_token(app: &App, token: &str, api: Url) -> Result<String> {
    let profile = get(app, token, api.join("profile")?).await?;
    Ok(profile["emailAddress"]
        .as_str()
        .filter(|email| !email.trim().is_empty())
        .context("Gmail did not return the account email address")?
        .to_owned())
}
