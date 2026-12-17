use crate::{calendar, db, gmail, google, import, pdf, storage, App};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    routing::{get, patch, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{TimeZone, Utc};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};
use tokio::sync::Mutex;

fn bytes() -> Vec<u8> {
    let encoded: String = include_str!("testdata/vib-encrypted.pdf.b64")
        .lines()
        .collect();
    URL_SAFE_NO_PAD.decode(encoded).unwrap()
}

async fn app() -> (tempfile::TempDir, App) {
    let tmp = tempfile::tempdir().unwrap();
    let app = App::open(tmp.path().join("data")).await.unwrap();
    (tmp, app)
}

#[tokio::test]
async fn gmail_replay_and_metadata_recovery() {
    let (_tmp, app) = app().await;
    let save = || {
        gmail::save(
            &app,
            "local",
            "message-1",
            "attachment-1",
            "vib",
            "vib",
            bytes(),
        )
    };
    assert!(save().await.is_err());
    let key = storage::digest(&bytes());
    assert_eq!(
        storage::get(&app, "local", "vib", &key).await.unwrap(),
        bytes()
    );
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pdf_sources")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    db::add_card(&app.db, "vib", "VIB", "Credit").await.unwrap();
    assert!(save().await.unwrap());
    assert!(!save().await.unwrap());
    let key_in_db: String = sqlx::query_scalar("SELECT object_key FROM pdf_sources")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(key_in_db, key);
    // Exercise review state with the default (no password) then resolve the same stored source.
    if std::env::var_os("FINANCE_VIB_PDF_PASSWORD").is_none() {
        assert_eq!(pdf::parse(&app, None).await.unwrap().review, 1);
    }
    let id: i64 = sqlx::query_scalar("SELECT id FROM pdf_sources")
        .fetch_one(&app.db)
        .await
        .unwrap();
    let values = pdf::read(&bytes(), Some("fixture-pass")).unwrap();
    assert!(pdf::reconcile(&app, id, "vib", values).await.unwrap());
}

#[test]
fn encrypted_vib_fields_and_wrong_password() {
    assert!(pdf::read(&bytes(), Some("wrong-password")).is_err());
    let statement = pdf::read(&bytes(), Some("fixture-pass")).unwrap();
    assert_eq!(statement.total, 1_250_000);
    assert_eq!(statement.minimum, Some(65_000));
    assert_eq!(statement.cycle.to_string(), "2030-01-02");
    assert_eq!(statement.due.to_string(), "2030-01-20");
    assert!(pdf::fields("Minimum Payment Due: 65000\nPayment Due Date: 20/01/2030").is_err());
    assert!(pdf::fields("Total Payment Due: 1250000\nPayment Due Date: 20/01/2030").is_err());
}

#[tokio::test]
async fn duplicate_period_and_conflicting_due_date() {
    let (_tmp, app) = app().await;
    db::add_card(&app.db, "vib", "Credit", "VIB").await.unwrap();
    for index in 1..=3 {
        gmail::save(
            &app,
            "local",
            &index.to_string(),
            "part",
            "vib",
            "vib",
            bytes(),
        )
        .await
        .unwrap();
        let mut result = pdf::read(&bytes(), Some("fixture-pass")).unwrap();
        if index == 3 {
            result.due = db::date("2030-01-21").unwrap();
        }
        assert_eq!(
            pdf::reconcile(&app, index, "vib", result).await.unwrap(),
            index != 3
        );
    }
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM statements")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    let due: String = sqlx::query_scalar("SELECT due_date FROM statements")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(due, "2030-01-20");
    let status: String = sqlx::query_scalar("SELECT status FROM pdf_sources WHERE id=3")
        .fetch_one(&app.db)
        .await
        .unwrap();
    assert_eq!(status, "review");
}

#[tokio::test]
async fn import_dry_run_replay_and_invalid_reference() {
    let (tmp, app) = app().await;
    let input = tmp.path().join("seed.js");
    let seed = r#"const SEED_DATA = {
  cards: [
    ["test-card","2030-01-01","Test","Credit",5000000,1250000,0,3750000]
  ],
  statements: [
    ["test-statement","Test - Credit","2030-01-02",1250000,"2030-01-20"],
    ["LOAN_SK_test-loan_203001","test-loan | Test","",300000,"2030-01-20"]
  ],
  payments: [
    ["test-payment","2030-01-03","2030-01-03","test-statement",250000,"","Card Statement",null,null,null,null],
    ["test-loan-payment","2030-01-05","2030-01-05","LOAN_SK_test-loan_203001",300000,"","Loan",250000,50000,0,2]
  ],
  loans: [
    ["test-loan","Test","Loan",750000,3,20,"2030-01-20",300000,2]
  ]
};
"#;
    std::fs::write(&input, seed).unwrap();
    import::run(&app.db, &input, "legacy", false).await.unwrap();
    let count = || sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM payments").fetch_one(&app.db);
    assert_eq!(count().await.unwrap(), 0);
    import::run(&app.db, &input, "legacy", true).await.unwrap();
    import::run(&app.db, &input, "legacy", true).await.unwrap();
    assert_eq!(count().await.unwrap(), 2);
    let balance: i64 =
        sqlx::query_scalar("SELECT remaining FROM statement_balances WHERE id='test-statement'")
            .fetch_one(&app.db)
            .await
            .unwrap();
    assert_eq!(balance, 1_000_000);
    let broken = tmp.path().join("broken.js");
    let text = seed
        .replace("test-payment", "bad-payment")
        .replace("\"test-statement\",250000", "\"missing-statement\",250000");
    std::fs::write(&broken, text).unwrap();
    import::run(&app.db, &broken, "legacy", false)
        .await
        .unwrap();
    assert!(import::run(&app.db, &broken, "legacy", true).await.is_err());
    assert_eq!(count().await.unwrap(), 2);
}

#[tokio::test]
async fn payment_retry_and_partial_balance() {
    let (_tmp, app) = app().await;
    db::add_card(&app.db, "vib", "Credit", "VIB").await.unwrap();
    db::manual(
        &app.db,
        "vib",
        db::date("2030-01-02").unwrap(),
        db::date("2030-01-20").unwrap(),
        500,
    )
    .await
    .unwrap();
    let id: String = sqlx::query_scalar("SELECT id FROM statements")
        .fetch_one(&app.db)
        .await
        .unwrap();
    let key = uuid::Uuid::new_v4().to_string();
    db::payment(&app.db, &id, &key, 200).await.unwrap();
    db::payment(&app.db, &id, &key, 200).await.unwrap();
    let state: (i64, String) =
        sqlx::query_as("SELECT remaining,payment_status FROM statement_balances")
            .fetch_one(&app.db)
            .await
            .unwrap();
    assert_eq!(state, (300, "partial".to_owned()));
    db::payment(&app.db, &id, &uuid::Uuid::new_v4().to_string(), 300)
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT remaining FROM statement_balances")
            .fetch_one(&app.db)
            .await
            .unwrap(),
        0
    );
}

type Events = Arc<Mutex<HashMap<String, Value>>>;

#[tokio::test]
async fn gmail_connection_check_only_reads_the_profile() {
    let (_tmp, app) = app().await;
    let router = Router::new().route(
        "/gmail/v1/users/me/profile",
        get(|headers: HeaderMap| async move {
            assert_eq!(headers[header::AUTHORIZATION], "Bearer test-access");
            Json(serde_json::json!({"emailAddress": "finance@example.com"}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let api = reqwest::Url::parse(&format!("http://{addr}/gmail/v1/users/me/")).unwrap();
    let email = gmail::verify_with_token(&app, "test-access", api)
        .await
        .unwrap();
    assert_eq!(email, "finance@example.com");
    server.abort();
}

#[tokio::test]
async fn mock_calendar_retry_due_change_and_gmail_reconnect() {
    let (_tmp, app) = app().await;
    let events = Events::default();
    let router =
        Router::new()
            .route(
                "/events",
                post(
                    |State(events): State<Events>, Json(data): Json<Value>| async move {
                        let mut events = events.lock().await;
                        let id = data["id"].as_str().unwrap().to_owned();
                        if events.contains_key(&id) {
                            return StatusCode::CONFLICT;
                        }
                        events.insert(id, data);
                        StatusCode::OK
                    },
                ),
            )
            .route(
                "/events/{id}",
                patch(
                    |State(events): State<Events>,
                     Path(id): Path<String>,
                     Json(data): Json<Value>| async move {
                        let mut events = events.lock().await;
                        if let Some(event) = events.get_mut(&id) {
                            *event = data;
                            StatusCode::OK
                        } else {
                            StatusCode::NOT_FOUND
                        }
                    },
                ),
            )
            .route("/unauthorized", get(|| async { StatusCode::UNAUTHORIZED }))
            .with_state(events.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let url = reqwest::Url::parse(&format!("http://{addr}/events")).unwrap();
    let now = Utc.with_ymd_and_hms(2030, 1, 18, 1, 0, 0).unwrap();
    let id = calendar::event_id("statement-1");
    for due in ["2030-01-20", "2030-01-20", "2030-01-23"] {
        let payload = calendar::event(db::date(due).unwrap(), 100, now).unwrap();
        let reminders = payload["reminders"]["overrides"].as_array().unwrap();
        assert_eq!(reminders.len(), if due == "2030-01-20" { 1 } else { 2 });
        assert!(
            calendar::upsert(&app, "legacy", url.clone(), &id, payload, true)
                .await
                .unwrap()
        );
    }
    let events = events.lock().await;
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[&id]["start"]["dateTime"],
        "2030-01-23T09:00:00+07:00"
    );
    let response = app
        .http
        .get(format!("http://{addr}/unauthorized"))
        .send()
        .await
        .unwrap();
    assert!(google::check(&app, google::Service::Gmail, &response)
        .await
        .is_err());
    assert_eq!(
        db::setting(&app.db, "gmail").await.unwrap().as_deref(),
        Some("reconnect")
    );
    task.abort();
}

#[tokio::test]
async fn ui_gmail_connection_and_manual_entry() {
    let (_tmp, app) = app().await;
    db::add_card(&app.db, "vib", "VIB", "Credit").await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = crate::ui::router(app.clone(), addr);
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let ui = format!("http://{addr}");
    let page = app.http.get(&ui).send().await.unwrap();
    assert_eq!(page.headers()[header::REFERRER_POLICY], "same-origin");
    let body = page.text().await.unwrap();
    assert!(body.contains("Not connected"));
    assert!(body.contains("Connect or reconnect Gmail"));
    assert!(!body.contains("Check Gmail connection"));
    db::set(&app.db, "gmail", "connected").await.unwrap();
    db::set(&app.db, "gmail_preview_label", "Tài chính/Sao kê")
        .await
        .unwrap();
    let body = app
        .http
        .get(&ui)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(body.contains("Check Gmail connection"));
    assert!(body.contains("Statement label: Tài chính/Sao kê"));
    assert!(body.contains("href=/gmail/labels"));
    let csrf = body
        .split("name=csrf value=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let action = format!("{ui}/action");
    let forbidden = app
        .http
        .post(&action)
        .header(header::ORIGIN, "https://example.com")
        .form(&[("csrf", csrf), ("op", "gmail-auth"), ("id", "")])
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    let response = app
        .http
        .post(&action)
        .header(header::ORIGIN, &ui)
        .form(&[
            ("csrf", csrf),
            ("op", "manual"),
            ("id", ""),
            ("card", "vib"),
            ("cycle", "2030-02-01"),
            ("due", "2030-02-18"),
            ("amount", "40000"),
        ])
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    let id: String = sqlx::query_scalar("SELECT id FROM statements")
        .fetch_one(&app.db)
        .await
        .unwrap();
    let response = app
        .http
        .post(&action)
        .form(&[
            ("csrf", csrf),
            ("op", "tag"),
            ("id", &id),
            ("tag", "review"),
        ])
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    let body = app
        .http
        .get(format!("{ui}/?tag=1"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(body.contains("40000") && body.contains("Remove review"));
    let body = app
        .http
        .get(format!("{ui}/?tag=999"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(body.contains("No statements yet"));
    server.abort();
}
