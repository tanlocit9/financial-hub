use super::{
    api::{get, url},
    mime::{pdf_parts, Message},
};
use crate::{banks::MailRoute, storage, App};
use anyhow::{ensure, Context, Result};
use base64::{
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};

pub(super) async fn save_from_message(
    app: &App,
    message: &Message,
    route: &MailRoute,
    token: &str,
) -> Result<Option<usize>> {
    let pdfs = pdf_parts(&message.payload);
    if pdfs.is_empty() {
        return Ok(None);
    }
    let mut saved = 0;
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
        saved += save(
            app,
            &backend,
            &message.id,
            id,
            route.card.as_str(),
            route.bank.key,
            bytes,
        )
        .await? as usize;
    }
    Ok(Some(saved))
}

pub async fn save(
    app: &App,
    backend: &str,
    message: &str,
    attachment: &str,
    card: &str,
    bank_key: &str,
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
    storage::put(app, backend, bank_key, &key, bytes)
        .await
        .context("Could not save the original PDF")?;
    let done = sqlx::query("INSERT INTO pdf_sources(message_id,attachment_id,object_key,storage,card_id,bank_key) VALUES(?,?,?,?,?,?) ON CONFLICT(message_id,attachment_id) DO NOTHING")
        .bind(message).bind(attachment).bind(&key).bind(backend).bind(card).bind(bank_key).execute(&app.db).await
        .context("The PDF was saved, but its metadata could not be recorded. Check the card ID and try again")?;
    Ok(done.rows_affected() == 1)
}
