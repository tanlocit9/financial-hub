use crate::{
    db,
    google::{self, Service},
    required, storage, App,
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use reqwest::{StatusCode, Url};
use serde_json::{json, Value};

pub fn event_id(id: &str) -> String {
    format!("finance{}", storage::digest(id.as_bytes()))
}

pub fn event(due: NaiveDate, remaining: i64, now: DateTime<Utc>) -> Result<Value> {
    let zone = db::vietnam();
    let start = due
        .and_hms_opt(9, 0, 0)
        .expect("valid hour")
        .and_local_timezone(zone)
        .single()
        .context("Invalid due time")?;
    let reminders: Vec<_> = [4320, 1440]
        .into_iter()
        .filter(|minutes| remaining > 0 && start - Duration::minutes(*minutes) > now)
        .map(|minutes| json!({"method":"popup", "minutes":minutes}))
        .collect();
    Ok(json!({
        "summary": "Payment due",
        "description": format!("Outstanding balance: {remaining} VND"),
        "visibility": "private",
        "start": {"dateTime": start.to_rfc3339(), "timeZone":"Asia/Ho_Chi_Minh"},
        "end": {"dateTime": (start + Duration::minutes(15)).to_rfc3339(), "timeZone":"Asia/Ho_Chi_Minh"},
        "reminders": {"useDefault":false, "overrides":reminders},
    }))
}

pub async fn upsert(
    app: &App,
    token: &str,
    collection: Url,
    id: &str,
    mut body: Value,
    create: bool,
) -> Result<bool> {
    let mut item = collection.clone();
    item.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid Calendar URL"))?
        .push(id);
    let response = app
        .http
        .patch(item.clone())
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .context("Could not connect to Calendar")?;
    if !matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::GONE) {
        google::check(app, Service::Calendar, &response).await?;
        return Ok(true);
    }
    if !create {
        return Ok(false);
    }
    body["id"] = id.into();
    let response = app
        .http
        .post(collection)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .context("Could not create the Calendar event")?;
    if response.status() == StatusCode::CONFLICT {
        body.as_object_mut().expect("event object").remove("id");
        let response = app
            .http
            .patch(item)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .context("Could not update the Calendar event")?;
        google::check(app, Service::Calendar, &response).await?;
    } else {
        google::check(app, Service::Calendar, &response).await?;
    }
    Ok(true)
}

pub async fn sync(app: &App) -> Result<usize> {
    let _lock = app.job.lock().await;
    let _file_lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(app.dir.join("calendar.lock"))
        .context("Could not open the Calendar job lock")?;
    _file_lock
        .try_lock()
        .context("Another Calendar job is running or the lock file could not be locked")?;
    let calendar = required("FINANCE_CALENDAR_ID")?;
    ensure!(
        calendar != "primary",
        "Configure an ID for a dedicated calendar"
    );
    let token = google::token(app, Service::Calendar).await?;
    let mut url = Url::parse("https://www.googleapis.com/calendar/v3/calendars/")?;
    url.path_segments_mut()
        .expect("hierarchical URL")
        .pop_if_empty()
        .push(&calendar)
        .push("events");
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM statements WHERE reminder_state='pending'
        OR (due_date>=? AND reminder_state='scheduled') ORDER BY due_date,id",
    )
    .bind(db::today().to_string())
    .fetch_all(&app.db)
    .await?;
    let mut count = 0;
    for id in ids {
        let current: (String, i64) =
            sqlx::query_as("SELECT due_date,remaining FROM statement_balances WHERE id=?")
                .bind(&id)
                .fetch_one(&app.db)
                .await?;
        let due = db::date(&current.0)?;
        let now = Utc::now();
        let payload = event(due, current.1, now)?;
        let create = current.1 > 0
            && due.and_hms_opt(9, 0, 0).expect("valid hour")
                > now.with_timezone(&db::vietnam()).naive_local();
        let event_id = event_id(&id);
        let result = upsert(app, &token, url.clone(), &event_id, payload, create).await;
        if result.is_err() {
            sqlx::query("UPDATE statements SET reminder_state='pending' WHERE id=?")
                .bind(&id)
                .execute(&app.db)
                .await?;
        }
        let exists = result?;
        let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
        if exists {
            sqlx::query("INSERT INTO calendar_links VALUES(?,?,?) ON CONFLICT(statement_id,calendar_id) DO NOTHING")
                .bind(&id).bind(&calendar).bind(&event_id).execute(&mut *tx).await?;
        }
        sqlx::query(
            "UPDATE statements SET reminder_state=? WHERE id=? AND due_date=?
            AND ?=(SELECT remaining FROM statement_balances WHERE id=?)",
        )
        .bind(if create { "scheduled" } else { "inactive" })
        .bind(&id)
        .bind(&current.0)
        .bind(current.1)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        count += 1;
    }
    Ok(count)
}
