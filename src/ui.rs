use crate::{
    db, gmail,
    google::{self, Callback, Service},
    pdf, App,
};
use anyhow::{ensure, Context, Result};
use axum::{
    extract::{Query, State},
    http::{header, Request, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Router,
};
use serde::Deserialize;
use std::{fmt::Write, net::SocketAddr};
use uuid::Uuid;

#[derive(Clone)]
struct Web {
    app: App,
    authority: String,
    origin: String,
    csrf: String,
}

type Page<T> = std::result::Result<T, WebError>;
struct WebError(anyhow::Error);
impl<E: Into<anyhow::Error>> From<E> for WebError {
    fn from(value: E) -> Self {
        Self(value.into())
    }
}
impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        (
            StatusCode::BAD_REQUEST,
            Html(format!(
                "<p>{}</p><a href=\"/\">Back</a>",
                esc(&self.0.to_string())
            )),
        )
            .into_response()
    }
}

pub async fn serve(app: App, listen: SocketAddr) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .context("Could not bind the web interface to the requested address")?;
    println!("http://{listen}");
    axum::serve(listener, router(app, listen))
        .await
        .context("The web interface stopped because of an error")
}

pub fn router(app: App, listen: SocketAddr) -> Router {
    let authority = listen.to_string();
    let web = Web {
        app,
        origin: format!("http://{authority}"),
        authority,
        csrf: Uuid::new_v4().simple().to_string(),
    };
    Router::new()
        .route("/", get(index))
        .route("/gmail/labels", get(gmail_labels))
        .route("/action", post(action))
        .route("/oauth/callback", get(callback))
        .layer(middleware::from_fn_with_state(web.clone(), local_only))
        .with_state(web)
}

async fn local_only(
    State(web): State<Web>,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let headers = request.headers();
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if host != Some(web.authority.as_str()) || origin.is_some_and(|origin| origin != web.origin) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // no-referrer on an HTML form page can make the browser send Origin: null.
    let referrer_policy = if request.uri().path() == "/oauth/callback" {
        "no-referrer"
    } else {
        "same-origin"
    };
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, referrer_policy.parse().unwrap());
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; style-src 'unsafe-inline'; form-action 'self' https://accounts.google.com; frame-ancestors 'none'; base-uri 'none'".parse().unwrap());
    response
}

fn esc(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn form(web: &Web, op: &str, id: &str, contents: &str) -> String {
    format!("<form method=post action=/action><input type=hidden name=csrf value=\"{}\"><input type=hidden name=op value=\"{}\"><input type=hidden name=id value=\"{}\">{contents}</form>", web.csrf, op, esc(id))
}

#[derive(Deserialize)]
struct Filter {
    tag: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct Balance {
    id: String,
    account: String,
    statement_date: Option<String>,
    due_date: String,
    total: i64,
    minimum: Option<i64>,
    remaining: i64,
    payment_status: String,
    reminder_state: String,
}

async fn index(State(web): State<Web>, Query(filter): Query<Filter>) -> Page<Html<String>> {
    let db = &web.app.db;
    let gmail = match db::setting(db, "gmail")
        .await
        .context("Could not read the Gmail connection status")?
        .as_deref()
    {
        Some("connected") => "Connected",
        Some("reconnect") => "Reconnect required",
        _ => "Not connected",
    };
    let balances: Vec<Balance> = sqlx::query_as(
        "SELECT s.id,COALESCE(c.bank || ' - ' || c.name,l.bank || ' - ' || l.name) account,
         s.statement_date,s.due_date,s.total,s.minimum,s.remaining,s.payment_status,s.reminder_state
         FROM statement_balances s LEFT JOIN cards c ON c.id=s.card_id LEFT JOIN loans l ON l.id=s.loan_id
         WHERE (? IS NULL OR EXISTS (SELECT 1 FROM statement_tags WHERE statement_id=s.id AND tag_id=?))
         ORDER BY s.remaining=0,s.due_date,s.id")
        .bind(filter.tag).bind(filter.tag).fetch_all(db).await.context("Could not load statements")?;
    let tags: Vec<(i64, String)> = sqlx::query_as("SELECT id,name FROM tags ORDER BY name")
        .fetch_all(db)
        .await
        .context("Could not load tags")?;
    let cards: Vec<(String, String)> =
        sqlx::query_as("SELECT id,bank || ' - ' || name FROM cards ORDER BY bank,name")
            .fetch_all(db)
            .await
            .context("Could not load cards")?;
    let review: Vec<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT id,card_id,review_reason FROM pdf_sources WHERE status='review' ORDER BY id",
    )
    .fetch_all(db)
    .await
    .context("Could not load items needing review")?;
    let mut out = String::from(
        r#"<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><title>Financial Hub</title>
<style>
body{font:16px system-ui;margin:0;background:#f4f6f8;color:#182433}main{max-width:70rem;margin:auto;padding:2rem 1rem}
section,article{background:white;border:1px solid #dce4e9;border-radius:.65rem;margin:1rem 0;padding:1rem}
form,nav{display:flex;align-items:end;flex-wrap:wrap;gap:.5rem;margin:.5rem 0}label{display:grid;gap:.25rem}
input,select,button{font:inherit;padding:.4rem;border:1px solid #708395;border-radius:.35rem}
button,a{color:#075751}button{cursor:pointer;background:#ecf8f5}h1{font-size:2.25rem}h2,h3{margin:.25rem 0}.muted{color:#42546b}
</style><main><h1>Financial Hub</h1>"#,
    );
    write!(out, "<section><h2>Gmail</h2><p>{gmail}</p>")?;
    out.push_str(&form(
        &web,
        "gmail-auth",
        "",
        "<button>Connect or reconnect Gmail</button>",
    ));
    if gmail == "Connected" {
        let label = gmail::selected_label(&web.app).await?;
        write!(
            out,
            "<p>Statement label: {} · <a href=/gmail/labels>Choose a Gmail label</a></p>",
            esc(gmail::display_label(&label)),
        )?;
        out.push_str(&form(
            &web,
            "gmail-verify",
            "",
            "<button>Check Gmail connection</button>",
        ));
    }
    out.push_str("</section><section><h2>VIB statements</h2>");
    if let Some(last_sync) = db::setting(db, "gmail_last_sync")
        .await
        .context("Could not read the last sync time")?
    {
        write!(out, "<p>Last synced {}</p>", esc(&last_sync))?;
    }
    out.push_str(&form(
        &web,
        "sync",
        "",
        "<button>Read VIB statement emails</button>",
    ));
    out.push_str(&form(
        &web,
        "parse",
        "",
        "<button>Parse saved PDFs</button>",
    ));
    out.push_str("</section><section><h2>Upcoming payments</h2><nav><a href=/>All tags</a>");
    for (id, name) in tags {
        write!(out, "<a href=\"/?tag={id}\">{}</a>", esc(&name))?;
    }
    out.push_str("</nav>");
    if balances.is_empty() {
        out.push_str("<p>No statements yet.</p>");
    }
    for balance in balances {
        write!(
            out,
            "<article><h3>{}</h3><p>Due {} · Statement date {} · Outstanding {} / {} VND</p>",
            esc(&balance.account),
            esc(&balance.due_date),
            esc(balance.statement_date.as_deref().unwrap_or("unknown")),
            balance.remaining,
            balance.total
        )?;
        let status = match balance.payment_status.as_str() {
            "paid" => "Paid",
            "partial" => "Partially paid",
            _ => "Unpaid",
        };
        let reminder = match balance.reminder_state.as_str() {
            "scheduled" => "scheduled",
            "inactive" => "off",
            _ => "pending sync",
        };
        write!(out, "<p>{status} · Reminder {reminder}")?;
        if let Some(minimum) = balance.minimum {
            write!(out, " · Minimum payment {minimum} VND")?;
        }
        out.push_str("</p>");
        if balance.remaining > 0 {
            out.push_str(&form(&web, "pay", &balance.id, &format!(
                "<input type=hidden name=request_id value=\"{}\"><label>Payment amount<input name=amount type=number min=1 max={} value={} required></label><button>Record payment</button>",
                Uuid::new_v4(), balance.remaining, balance.remaining)));
        }
        out.push_str(&form(&web, "due", &balance.id, &format!(
            "<label>Payment due date<input type=date name=due value=\"{}\" required></label><button>Change due date</button>", esc(&balance.due_date))));
        let linked: Vec<(i64, String)> = sqlx::query_as("SELECT t.id,t.name FROM tags t JOIN statement_tags st ON t.id=st.tag_id WHERE st.statement_id=? ORDER BY t.name")
            .bind(&balance.id).fetch_all(db).await.context("Could not load statement tags")?;
        for (id, name) in linked {
            out.push_str(&form(
                &web,
                "untag",
                &balance.id,
                &format!(
                    "<input type=hidden name=tag_id value={id}><button>Remove {}</button>",
                    esc(&name)
                ),
            ));
        }
        out.push_str(&form(
            &web,
            "tag",
            &balance.id,
            "<label>Tag<input name=tag maxlength=80 required></label><button>Add tag</button>",
        ));
        out.push_str("</article>");
    }
    out.push_str("</section><section><h2>Needs Review</h2>");
    if review.is_empty() {
        out.push_str("<p>No PDFs need review.</p>");
    }
    for (id, card, reason) in review {
        let mut options = String::new();
        let choices: Vec<(String, Option<String>, String, i64)> = sqlx::query_as(
            "SELECT id,statement_date,due_date,total FROM statements WHERE card_id=? ORDER BY due_date DESC")
            .bind(&card).fetch_all(db).await.context("Could not load statement periods for the card")?;
        for (statement, cycle, due, total) in choices {
            write!(
                options,
                "<option value=\"{}\">Statement date {} · Due {} · {} VND</option>",
                esc(&statement),
                esc(cycle.as_deref().unwrap_or("unknown")),
                esc(&due),
                total
            )?;
        }
        write!(
            out,
            "<article><h3>PDF #{id}</h3><p>{} · {}</p>",
            esc(&card),
            esc(reason.as_deref().unwrap_or(""))
        )?;
        out.push_str(&form(
            &web,
            "retry",
            &id.to_string(),
            "<button>Retry parsing</button>",
        ));
        if !options.is_empty() {
            out.push_str(&form(&web, "confirm", &id.to_string(), &format!("<label>Target statement<select name=statement required><option value=\"\">Choose a statement</option>{options}</select></label><button>Link source to statement</button>")));
        }
        out.push_str("</article>");
    }
    out.push_str("</section><section><h2>Manual entry</h2>");
    out.push_str(&form(&web, "card", "", "<label>Card ID<input name=card required></label><label>Bank<input name=bank required></label><label>Card name<input name=name required></label><button>Add card</button>"));
    let mut options = String::new();
    for (id, name) in cards {
        write!(
            options,
            "<option value=\"{}\">{}</option>",
            esc(&id),
            esc(&name)
        )?;
    }
    if !options.is_empty() {
        out.push_str(&form(&web, "manual", "", &format!("<label>Card<select name=card>{options}</select></label><label>Statement date<input name=cycle type=date required></label><label>Payment due date<input name=due type=date required></label><label>Total (VND)<input name=amount type=number min=0 required></label><button>Add statement</button>")));
    }
    out.push_str("</section><section><h2>Calendar</h2>");
    out.push_str(&form(
        &web,
        "calendar-auth",
        "",
        "<button>Connect or reconnect Calendar</button>",
    ));
    out.push_str("</section></main>");
    Ok(Html(out))
}

async fn gmail_labels(State(web): State<Web>) -> Page<Html<String>> {
    let current = gmail::selected_label(&web.app).await?;
    let labels = gmail::labels(&web.app).await?;
    let mut out = String::from("<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Choose a Gmail label</title><main><h1>Choose a Gmail label</h1>");
    if labels.is_empty() {
        out.push_str("<p>Gmail returned no labels.</p>");
    } else {
        let mut fields =
            String::from("<label>Label to read from <select name=gmail_label required>");
        if !labels.iter().any(|label| label.name == current) {
            fields.push_str("<option value=\"\" disabled selected>Choose a label</option>");
        }
        for label in labels {
            let selected = if label.name == current {
                " selected"
            } else {
                ""
            };
            write!(
                fields,
                "<option value=\"{}\"{selected}>{}</option>",
                esc(&label.name),
                esc(gmail::display_label(&label.name)),
            )?;
        }
        fields.push_str("</select></label><button>Save label</button>");
        out.push_str(&form(&web, "gmail-save-label", "", &fields));
    }
    out.push_str("<p><a href=/>Back</a></p></main>");
    Ok(Html(out))
}

#[derive(Deserialize)]
struct Action {
    csrf: String,
    op: String,
    id: String,
    request_id: Option<String>,
    amount: Option<i64>,
    due: Option<String>,
    cycle: Option<String>,
    tag: Option<String>,
    gmail_label: Option<String>,
    tag_id: Option<i64>,
    card: Option<String>,
    bank: Option<String>,
    name: Option<String>,
    statement: Option<String>,
}

async fn action(State(web): State<Web>, Form(form): Form<Action>) -> Page<Response> {
    let result: Result<Response> = async {
        ensure!(form.csrf == web.csrf, "This form has expired. Reload the page and try again");
        let app = &web.app;
        let db = &app.db;
        match form.op.as_str() {
            "gmail-auth" | "calendar-auth" => {
                let service = if form.op == "gmail-auth" { Service::Gmail } else { Service::Calendar };
                let url = google::start(app, service, format!("{}/oauth/callback", web.origin)).await?;
                return Ok(Redirect::to(url.as_str()).into_response());
            }
            "gmail-verify" => {
                let email = gmail::verify(app).await?;
                return Ok(Html(format!("<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Check Gmail connection</title><main><h1>Gmail connected</h1><p>Gmail account: {}</p><p><a href=/>Back</a></p></main>", esc(&email))).into_response());
            }
            "gmail-save-label" => {
                let label = form.gmail_label.context("Choose a Gmail label first")?;
                gmail::save_label(app, &label).await?;
            }
            "sync" => {
                let report = gmail::sync(app, None).await?;
                let mut out = format!("<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Read VIB statement emails</title><main><h1>Read VIB statement emails</h1><dl><dt>Statement emails processed from body text</dt><dd>{}</dd><dt>New PDFs saved</dt><dd>{}</dd><dt>Emails needing review</dt><dd>{}</dd></dl>", report.statements_from_mail, report.saved_pdfs, report.review.len());
                if !report.review.is_empty() {
                    out.push_str("<ul>");
                    for (id, reason) in report.review {
                        write!(out, "<li>{} · {}</li>", esc(&id), esc(&reason))?;
                    }
                    out.push_str("</ul>");
                }
                out.push_str("<p><a href=/>Back</a></p></main>");
                return Ok(Html(out).into_response());
            }
            "parse" => { pdf::parse(app, None).await?; }
            "retry" => { pdf::parse(app, Some(form.id.parse().context("Invalid source ID")?)).await?; }
            "confirm" => pdf::confirm(app, form.id.parse().context("Invalid source ID")?, form.statement.as_deref().unwrap_or("")).await?,
            "card" => db::add_card(db, form.card.as_deref().unwrap_or(""), form.bank.as_deref().unwrap_or(""), form.name.as_deref().unwrap_or("")).await?,
            "manual" => db::manual(db, form.card.as_deref().unwrap_or(""),
                db::date(form.cycle.as_deref().unwrap_or(""))?, db::date(form.due.as_deref().unwrap_or(""))?,
                form.amount.context("Missing total in VND")?).await?,
            "pay" => db::payment(db, &form.id, form.request_id.as_deref().unwrap_or(""), form.amount.context("Missing amount")?)
                .await.context("Could not record the payment. Check the balance and reload the page")?,
            "due" => {
                let due = db::date(form.due.as_deref().unwrap_or(""))?.to_string();
                let changed = sqlx::query("UPDATE statements SET due_date=?,reminder_state='pending' WHERE id=?")
                    .bind(due).bind(&form.id).execute(db).await.context("Check the payment due date against the statement date")?;
                ensure!(changed.rows_affected() == 1, "Statement not found");
            }
            "tag" => {
                let tag = form.tag.as_deref().unwrap_or("").trim();
                ensure!(!tag.is_empty() && tag.chars().count() <= 80, "A tag must be 1 to 80 characters long");
                let mut tx = db.begin_with("BEGIN IMMEDIATE").await.context("Could not start the tag transaction")?;
                sqlx::query("INSERT INTO tags(name) VALUES(?) ON CONFLICT(name) DO NOTHING")
                    .bind(tag).execute(&mut *tx).await.context("Could not create the tag")?;
                sqlx::query("INSERT INTO statement_tags SELECT ?,id FROM tags WHERE name=? ON CONFLICT DO NOTHING")
                    .bind(&form.id).bind(tag).execute(&mut *tx).await.context("Could not add the tag to the statement")?;
                tx.commit().await.context("Could not save the tag")?;
            }
            "untag" => {
                sqlx::query("DELETE FROM statement_tags WHERE statement_id=? AND tag_id=?")
                    .bind(&form.id).bind(form.tag_id).execute(db).await.context("Could not remove the tag")?;
            }
            _ => anyhow::bail!("Invalid action"),
        }
        Ok(Redirect::to("/").into_response())
    }.await;
    Ok(result?)
}

async fn callback(State(web): State<Web>, Query(callback): Query<Callback>) -> Page<Redirect> {
    google::finish(&web.app, callback).await?;
    Ok(Redirect::to("/"))
}
