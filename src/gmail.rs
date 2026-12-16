use crate::{
    db,
    google::{self, Service},
    pdf, required, storage, App,
};
use anyhow::{ensure, Context, Result};
use base64::{
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use reqwest::Url;
use serde::Deserialize;
use std::env;

type Json = serde_json::Value;
const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me/";
const INBOX: &str = "INBOX";
const STATEMENT_LABEL_SETTING: &str = "gmail_preview_label";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    id: String,
    #[serde(default)]
    label_ids: Vec<String>,
    payload: Part,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    #[serde(default)]
    filename: String,
    #[serde(default)]
    mime_type: String,
    #[serde(default)]
    part_id: String,
    #[serde(default)]
    headers: Vec<Header>,
    #[serde(default)]
    parts: Vec<Part>,
    #[serde(default)]
    body: Body,
}
#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body {
    attachment_id: Option<String>,
    data: Option<String>,
}

fn parts(root: &Part) -> Vec<&Part> {
    let mut stack = vec![root];
    let mut pdfs = Vec::new();
    while let Some(part) = stack.pop() {
        if part.mime_type.eq_ignore_ascii_case("application/pdf")
            || part.filename.to_lowercase().ends_with(".pdf")
        {
            pdfs.push(part);
        }
        stack.extend(&part.parts);
    }
    pdfs
}

fn header<'a>(part: &'a Part, name: &str) -> Option<&'a str> {
    part.headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str())
}

fn matches(message: &Message, sender: &str, label: &str) -> bool {
    message.label_ids.iter().any(|id| id == label)
        && header(&message.payload, "From")
            .and_then(|from| mailparse::addrparse(from).ok())
            .is_some_and(|from| from.len() == 1 && matches!(&from[0], mailparse::MailAddr::Single(address) if address.addr.eq_ignore_ascii_case(sender)))
}

async fn get(app: &App, token: &str, url: Url) -> Result<Json> {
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

fn url(segments: &[&str]) -> Result<Url> {
    let mut url = Url::parse(API)?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid Gmail URL"))?
        .pop_if_empty()
        .extend(segments.iter().copied());
    Ok(url)
}

async fn get_message(app: &App, token: &str, id: &str) -> Result<Message> {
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

async fn labels_with_token(app: &App, token: &str, api: &Url) -> Result<Vec<Label>> {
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

#[derive(Default)]
pub struct SyncReport {
    pub statements_from_mail: usize,
    pub saved_pdfs: usize,
    pub review: Vec<(String, String)>,
}

pub async fn sync(app: &App, selected: Option<&str>) -> Result<SyncReport> {
    let _lock = app.job.lock().await;
    let sender = required("FINANCE_VIB_SENDER")?;
    let card = required("FINANCE_VIB_CARD_ID")?;
    let label = selected_label(app).await?;
    let token = google::token(app, Service::Gmail).await?;
    let labels = labels_with_token(app, &token, &Url::parse(API)?).await?;
    let label_id = labels
        .iter()
        .find(|item| item.name == label)
        .map(|item| item.id.as_str())
        .context("Could not find the configured Gmail label")?;
    let mut report = SyncReport::default();
    if let Some(id) = selected {
        let message = get_message(app, &token, id).await?;
        ensure!(
            matches(&message, &sender, label_id),
            "The selected email does not match the configured sender and label"
        );
        process(app, &message, &sender, label_id, &card, &token, &mut report).await?;
    } else {
        let mut page: Option<String> = None;
        loop {
            let mut list = url(&["messages"])?;
            list.query_pairs_mut()
                .append_pair("q", &format!("from:{sender}"))
                .append_pair("labelIds", label_id);
            if matches!(label_id, "SPAM" | "TRASH") {
                list.query_pairs_mut()
                    .append_pair("includeSpamTrash", "true");
            }
            if let Some(page) = &page {
                list.query_pairs_mut().append_pair("pageToken", page);
            }
            let result = get(app, &token, list).await?;
            if let Some(messages) = result["messages"].as_array() {
                for entry in messages {
                    let id = entry["id"].as_str().context("Missing Gmail message ID")?;
                    let message = get_message(app, &token, id).await?;
                    process(app, &message, &sender, label_id, &card, &token, &mut report).await?;
                }
            }
            page = result["nextPageToken"].as_str().map(str::to_owned);
            if page.is_none() {
                break;
            }
        }
    }
    db::set(&app.db, "gmail", "connected").await?;
    db::set(
        &app.db,
        "gmail_last_sync",
        &chrono::Utc::now()
            .with_timezone(&db::vietnam())
            .to_rfc3339(),
    )
    .await?;
    Ok(report)
}

async fn body_fields(app: &App, message: &Message, token: &str) -> Result<pdf::Fields> {
    let mut plain = Vec::new();
    let mut html = Vec::new();
    let mut stack = vec![&message.payload];
    while let Some(part) = stack.pop() {
        let attachment = header(part, "Content-Disposition").is_some_and(|value| {
            mailparse::parse_content_disposition(value).disposition
                == mailparse::DispositionType::Attachment
        });
        if attachment || !part.filename.is_empty() {
            continue;
        }
        if part.mime_type.starts_with("multipart/") {
            stack.extend(part.parts.iter().rev());
            continue;
        }
        let html_part = part.mime_type.eq_ignore_ascii_case("text/html");
        if html_part {
            html.push(part);
        } else if part.mime_type.eq_ignore_ascii_case("text/plain") {
            plain.push(part);
        }
    }
    let mut text = String::new();
    let plain_result = async {
        for part in plain {
            text.push_str(&body_text(app, &message.id, part, token).await?);
            text.push('\n');
        }
        ensure!(!text.trim().is_empty(), "The VIB email has no text body");
        pdf::fields(&text)
    }
    .await;
    if plain_result.is_ok() || html.is_empty() {
        return plain_result;
    }
    text.clear();
    for part in html {
        let body = body_text(app, &message.id, part, token).await?;
        text.push_str(
            &html2text::config::plain()
                .raw_mode(true)
                .link_footnotes(false)
                .string_from_read(body.as_bytes(), 160)
                .context("Could not convert the VIB email HTML to text")?,
        );
        text.push('\n');
    }
    pdf::fields(&text)
}

async fn body_text(app: &App, message_id: &str, part: &Part, token: &str) -> Result<String> {
    let fetched;
    let data = if let Some(data) = part.body.data.as_deref().filter(|data| !data.is_empty()) {
        data
    } else if let Some(id) = &part.body.attachment_id {
        fetched = get(
            app,
            token,
            url(&["messages", message_id, "attachments", id])?,
        )
        .await?;
        fetched["data"]
            .as_str()
            .context("Gmail did not return the VIB email body")?
    } else {
        return Ok(String::new());
    };
    ensure!(
        data.len() <= (storage::LIMIT + 2) / 3 * 4,
        "The VIB email body exceeds the size limit"
    );
    let bytes = URL_SAFE_NO_PAD
        .decode(data)
        .or_else(|_| URL_SAFE.decode(data))
        .context("The VIB email body contains invalid base64")?;
    ensure!(
        bytes.len() <= storage::LIMIT,
        "The VIB email body exceeds the size limit"
    );
    let content_type = header(part, "Content-Type").map(mailparse::parse_content_type);
    let charset = content_type
        .as_ref()
        .and_then(|value| value.params.get("charset"))
        .map_or("utf-8", String::as_str);
    let encoding = encoding_rs::Encoding::for_label(charset.as_bytes())
        .context("The VIB email body uses an unsupported character encoding")?;
    let (text, _, errors) = encoding.decode(&bytes);
    ensure!(!errors, "Could not decode the VIB email body");
    Ok(text.into_owned())
}

async fn process(
    app: &App,
    message: &Message,
    sender: &str,
    label: &str,
    card: &str,
    token: &str,
    report: &mut SyncReport,
) -> Result<()> {
    if !matches(message, sender, label) {
        return Ok(());
    }
    let handled: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM gmail_body_sources WHERE message_id=?)")
            .bind(&message.id)
            .fetch_one(&app.db)
            .await?;
    if handled {
        return Ok(());
    }
    let reason = match body_fields(app, message, token).await {
        Ok(values) => {
            let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
            let already_saved: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM gmail_body_sources WHERE message_id=?)",
            )
            .bind(&message.id)
            .fetch_one(&mut *tx)
            .await?;
            if already_saved {
                tx.rollback().await?;
                return Ok(());
            }
            if let Some(statement) = pdf::reconcile_statement(&mut tx, card, values).await? {
                sqlx::query("INSERT INTO gmail_body_sources(message_id,statement_id) VALUES(?,?)")
                    .bind(&message.id)
                    .bind(statement)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                report.statements_from_mail += 1;
                return Ok(());
            }
            tx.rollback().await?;
            "The email data conflicts with an existing statement".to_owned()
        }
        Err(reason) => reason.to_string(),
    };
    let pdfs = parts(&message.payload);
    if pdfs.is_empty() {
        report.review.push((message.id.clone(), reason));
    }
    for part in pdfs {
        let inline_id = format!("inline:{}", part.part_id);
        let id = part.body.attachment_id.as_deref().unwrap_or(&inline_id);
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pdf_sources WHERE message_id=? AND attachment_id=?)",
        )
        .bind(&message.id)
        .bind(id)
        .fetch_one(&app.db)
        .await?;
        if exists {
            continue;
        }
        let data = if let Some(data) = &part.body.data {
            data.clone()
        } else {
            ensure!(
                part.body.attachment_id.is_some(),
                "The PDF is missing its Gmail attachment ID"
            );
            get(
                app,
                token,
                url(&["messages", &message.id, "attachments", id])?,
            )
            .await?["data"]
                .as_str()
                .context("Gmail did not return the PDF data")?
                .to_owned()
        };
        ensure!(
            data.len() <= (storage::LIMIT + 2) / 3 * 4,
            "The PDF exceeds the size limit"
        );
        let bytes = URL_SAFE_NO_PAD
            .decode(&data)
            .or_else(|_| URL_SAFE.decode(&data))
            .context("The PDF contains invalid base64")?;
        let backend = storage::backend()?;
        report.saved_pdfs += save(app, &backend, &message.id, id, card, bytes).await? as usize;
    }
    Ok(())
}

pub async fn save(
    app: &App,
    backend: &str,
    message: &str,
    attachment: &str,
    card: &str,
    bytes: Vec<u8>,
) -> Result<bool> {
    ensure!(
        bytes.starts_with(b"%PDF-") && bytes.len() <= storage::LIMIT,
        "Invalid PDF attachment"
    );
    let encrypted = lopdf::Document::load_mem(&bytes)
        .map(|pdf| pdf.is_encrypted() && pdf.authenticate_password("").is_err())
        .context("Could not read the PDF attachment structure")?;
    ensure!(encrypted, "The PDF attachment is not encrypted");
    let key = storage::digest(&bytes);
    // Commit the source only after the object is durable. Replays use the same digest.
    storage::put(app, backend, &key, bytes)
        .await
        .context("Could not save the original PDF")?;
    let done = sqlx::query("INSERT INTO pdf_sources(message_id,attachment_id,object_key,storage,card_id) VALUES(?,?,?,?,?) ON CONFLICT(message_id,attachment_id) DO NOTHING")
        .bind(message).bind(attachment).bind(&key).bind(backend).bind(card).execute(&app.db).await
        .context("The PDF was saved, but its metadata could not be recorded. Check the card ID and try again")?;
    Ok(done.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn vib_reads_full_html_body_and_saves_statement_once() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(dir.path().join("data")).await.unwrap();
        db::add_card(&app.db, "vib", "VIB", "Credit").await.unwrap();
        let html = r#"
            <p>Sao kê thẻ tín dụng VIB</p>
            <table>
              <tr><td>Ngày sao kê</td><td>02/01/2030</td></tr>
              <tr><td>Ngày đến hạn thanh toán</td><td>20/01/2030</td></tr>
              <tr><td>Dư nợ cuối kỳ</td><td>1.250.000 VND</td></tr>
              <tr><td>Thanh toán tối thiểu</td><td>65.000 VND</td></tr>
            </table>
        "#;
        let mut message: Message = serde_json::from_value(serde_json::json!({
            "id": "statement-mail",
            "labelIds": ["Label_42"],
            "payload": {
                "mimeType": "multipart/alternative",
                "headers": [{ "name": "From", "value": "VIB <vib@example.com>" }],
                "parts": [
                    {
                        "mimeType": "text/plain",
                        "body": {"data": URL_SAFE_NO_PAD.encode("Xem sao kê bên dưới")}
                    },
                    {
                        "mimeType": "text/html",
                        "headers": [{"name": "Content-Type", "value": "text/html; charset=UTF-8"}],
                        "body": {"data": URL_SAFE_NO_PAD.encode(html)}
                    }
                ]
            }
        }))
        .unwrap();

        let mut report = SyncReport::default();
        for _ in 0..2 {
            process(
                &app,
                &message,
                "vib@example.com",
                "Label_42",
                "vib",
                "test-token",
                &mut report,
            )
            .await
            .unwrap();
        }
        assert_eq!(report.statements_from_mail, 1, "{:?}", report.review);
        assert_eq!(report.saved_pdfs, 0);
        assert!(report.review.is_empty());
        let statement: (i64, Option<i64>, String) = sqlx::query_as(
            "SELECT total, minimum, due_date FROM statements JOIN gmail_body_sources ON statements.id = statement_id",
        )
        .fetch_one(&app.db)
        .await
        .unwrap();
        assert_eq!(
            statement,
            (1_250_000, Some(65_000), "2030-01-20".to_owned())
        );

        message.id = "incomplete-mail".to_owned();
        message.payload.parts.pop();
        process(
            &app,
            &message,
            "vib@example.com",
            "Label_42",
            "vib",
            "test-token",
            &mut report,
        )
        .await
        .unwrap();
        assert_eq!(report.review.len(), 1);
        assert_eq!(report.review[0].0, "incomplete-mail");
    }
}
