use super::{
    api::{get, get_message, labels_with_token, selected_label, url, API},
    attachments,
    mime::{self, Message},
};
use crate::{
    banks::{self, Fields, Input, MailRoute},
    db,
    google::{self, Service},
    pdf, App,
};
use anyhow::{Context, Result};
use reqwest::Url;

fn route_for<'a>(message: &Message, routes: &'a [MailRoute], label: &str) -> Option<&'a MailRoute> {
    if !message.label_ids.iter().any(|id| id == label) {
        return None;
    }
    let from = mailparse::addrparse(mime::header(&message.payload, "From")?).ok()?;
    let [mailparse::MailAddr::Single(address)] = from.as_slice() else {
        return None;
    };
    routes
        .iter()
        .find(|route| route.sender.eq_ignore_ascii_case(&address.addr))
}

fn sender_query(routes: &[MailRoute]) -> String {
    let query = routes
        .iter()
        .map(|route| format!("from:{}", route.sender))
        .collect::<Vec<_>>()
        .join(" ");
    if routes.len() > 1 {
        format!("{{{query}}}")
    } else {
        query
    }
}

#[derive(Default)]
pub struct SyncReport {
    pub statements_from_mail: usize,
    pub saved_pdfs: usize,
    pub review: Vec<(String, String)>,
}

pub async fn sync(app: &App, selected: Option<&str>) -> Result<SyncReport> {
    let _lock = app.job.lock().await;
    let routes = banks::configured_routes()?;
    let query = sender_query(&routes);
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
        let route = route_for(&message, &routes, label_id)
            .context("The selected email does not match the configured sender and label")?;
        process(app, &message, route, &token, &mut report).await?;
    } else {
        let mut page: Option<String> = None;
        loop {
            let mut list = url(&["messages"])?;
            list.query_pairs_mut()
                .append_pair("q", &query)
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
                    if let Some(route) = route_for(&message, &routes, label_id) {
                        process(app, &message, route, &token, &mut report).await?;
                    }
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

async fn process(
    app: &App,
    message: &Message,
    route: &MailRoute,
    token: &str,
    report: &mut SyncReport,
) -> Result<()> {
    let handled: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM gmail_body_sources WHERE message_id=?)")
            .bind(&message.id)
            .fetch_one(&app.db)
            .await?;
    if handled {
        return Ok(());
    }
    let mut review = "The email has no supported statement content".to_owned();
    for input in route.bank.inputs {
        match input {
            Input::Body(parse_fields) => {
                match mime::body_fields(app, message, token, *parse_fields).await {
                    Ok(fields) => {
                        if save_body(app, message, route, fields).await? {
                            report.statements_from_mail += 1;
                            return Ok(());
                        }
                        review = "The email data conflicts with an existing statement".to_owned();
                    }
                    Err(error) => review = error.to_string(),
                }
            }
            Input::Pdf => {
                if let Some(saved) =
                    attachments::save_from_message(app, message, route, token).await?
                {
                    report.saved_pdfs += saved;
                    return Ok(());
                }
            }
        }
    }
    report.review.push((message.id.clone(), review));
    Ok(())
}

async fn save_body(
    app: &App,
    message: &Message,
    route: &MailRoute,
    values: Fields,
) -> Result<bool> {
    let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
    let already_saved: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM gmail_body_sources WHERE message_id=?)")
            .bind(&message.id)
            .fetch_one(&mut *tx)
            .await?;
    if already_saved {
        tx.rollback().await?;
        return Ok(true);
    }
    if let Some(statement) = pdf::reconcile_statement(&mut tx, &route.card, values).await? {
        sqlx::query("INSERT INTO gmail_body_sources(message_id,statement_id) VALUES(?,?)")
            .bind(&message.id)
            .bind(statement)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(true);
    }
    tx.rollback().await?;
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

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
        let routes = [MailRoute {
            bank: banks::find("vib").unwrap(),
            sender: "vib@example.com".into(),
            card: "vib".into(),
        }];
        assert!(route_for(&message, &routes, "other-label").is_none());
        let impostor: Message = serde_json::from_value(serde_json::json!({
            "id": "unknown", "labelIds": ["Label_42"],
            "payload": { "headers": [{ "name": "From", "value": "VIB <vib@example.com.invalid>" }] }
        }))
        .unwrap();
        assert!(route_for(&impostor, &routes, "Label_42").is_none());
        let route = route_for(&message, &routes, "Label_42").unwrap();
        for _ in 0..2 {
            process(&app, &message, route, "test-token", &mut report)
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
        process(&app, &message, route, "test-token", &mut report)
            .await
            .unwrap();
        assert_eq!(report.review.len(), 1);
        assert_eq!(report.review[0].0, "incomplete-mail");

        let mut fallback: Message = serde_json::from_value(serde_json::json!({
            "id": "mail-with-pdf",
            "labelIds": ["Label_42"],
            "payload": {
                "mimeType": "multipart/mixed",
                "headers": [{ "name": "From", "value": "VIB <vib@example.com>" }],
                "parts": [{
                    "partId": "1",
                    "filename": "statement.pdf",
                    "mimeType": "application/pdf",
                    "body": { "data": include_str!("../testdata/vib-encrypted.pdf.b64").split_whitespace().collect::<String>().replace('+', "-").replace('/', "_") }
                }]
            }
        })).unwrap();
        for _ in 0..2 {
            process(&app, &fallback, route, "test-token", &mut report)
                .await
                .unwrap();
        }
        assert_eq!(report.saved_pdfs, 1);
        let bank_key: String = sqlx::query_scalar("SELECT bank_key FROM pdf_sources")
            .fetch_one(&app.db)
            .await
            .unwrap();
        assert_eq!(bank_key, "vib");
        fallback.label_ids.clear();
        assert!(route_for(&fallback, &routes, "Label_42").is_none());
    }
}
