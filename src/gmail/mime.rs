use super::api::{get, url};
use crate::{
    banks::{Fields, Parser},
    storage, App,
};
use anyhow::{ensure, Context, Result};
use base64::{
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Message {
    pub(super) id: String,
    #[serde(default)]
    pub(super) label_ids: Vec<String>,
    pub(super) payload: Part,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Part {
    #[serde(default)]
    filename: String,
    #[serde(default)]
    mime_type: String,
    #[serde(default)]
    pub(super) part_id: String,
    #[serde(default)]
    headers: Vec<Header>,
    #[serde(default)]
    pub(super) parts: Vec<Part>,
    #[serde(default)]
    pub(super) body: Body,
}
#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Body {
    pub(super) attachment_id: Option<String>,
    pub(super) data: Option<String>,
}

pub(super) fn pdf_parts(root: &Part) -> Vec<&Part> {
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

pub(super) fn header<'a>(part: &'a Part, name: &str) -> Option<&'a str> {
    part.headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str())
}

pub(super) async fn body_fields(
    app: &App,
    message: &Message,
    token: &str,
    parse_fields: Parser,
) -> Result<Fields> {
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
        ensure!(
            !text.trim().is_empty(),
            "The statement email has no text body"
        );
        parse_fields(&text)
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
                .context("Could not convert the statement email HTML to text")?,
        );
        text.push('\n');
    }
    parse_fields(&text)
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
            .context("Gmail did not return the statement email body")?
    } else {
        return Ok(String::new());
    };
    ensure!(
        data.len() <= (storage::LIMIT + 2) / 3 * 4,
        "The statement email body exceeds the size limit"
    );
    let bytes = URL_SAFE_NO_PAD
        .decode(data)
        .or_else(|_| URL_SAFE.decode(data))
        .context("The statement email body contains invalid base64")?;
    ensure!(
        bytes.len() <= storage::LIMIT,
        "The statement email body exceeds the size limit"
    );
    let content_type = header(part, "Content-Type").map(mailparse::parse_content_type);
    let charset = content_type
        .as_ref()
        .and_then(|value| value.params.get("charset"))
        .map_or("utf-8", String::as_str);
    let encoding = encoding_rs::Encoding::for_label(charset.as_bytes())
        .context("The statement email body uses an unsupported character encoding")?;
    let (text, _, errors) = encoding.decode(&bytes);
    ensure!(!errors, "Could not decode the statement email body");
    Ok(text.into_owned())
}
