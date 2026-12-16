use anyhow::{ensure, Context, Result};
use chrono::{FixedOffset, NaiveDate, Utc};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    SqlitePool,
};
use std::{fs, path::Path, time::Duration};

pub fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}

pub async fn open(path: &Path) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(path.join("finance.sqlite"))
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(10));
    let db = SqlitePoolOptions::new().connect_with(options).await?;
    sqlx::migrate!().run(&db).await?;
    Ok(db)
}

pub fn vietnam() -> FixedOffset {
    FixedOffset::east_opt(7 * 3600).expect("valid time zone")
}

pub fn date(value: &str) -> Result<NaiveDate> {
    ["%Y-%m-%d", "%d/%m/%Y", "%d-%m-%Y"]
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(value.trim(), format).ok())
        .context("Invalid date")
}

pub fn today() -> NaiveDate {
    Utc::now().with_timezone(&vietnam()).date_naive()
}

pub async fn add_card(db: &SqlitePool, id: &str, bank: &str, name: &str) -> Result<()> {
    ensure!(
        [id, bank, name]
            .iter()
            .all(|value| !value.trim().is_empty()),
        "Missing card information"
    );
    sqlx::query("INSERT INTO cards VALUES(?,?,?)")
        .bind(id.trim())
        .bind(bank.trim())
        .bind(name.trim())
        .execute(db)
        .await
        .context("Could not add the card. Check for a duplicate card ID")?;
    Ok(())
}

pub async fn setting(db: &SqlitePool, key: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT value FROM settings WHERE key=?")
        .bind(key)
        .fetch_optional(db)
        .await?)
}

pub async fn set(db: &SqlitePool, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn manual(
    db: &SqlitePool,
    card: &str,
    cycle: NaiveDate,
    due: NaiveDate,
    total: i64,
) -> Result<()> {
    ensure!(
        cycle <= due && total >= 0,
        "Invalid date or statement amount"
    );
    sqlx::query("INSERT INTO statements(id,card_id,statement_date,due_date,total,source_type) VALUES(?,?,?,?,?,'manual')")
        .bind(uuid::Uuid::new_v4().simple().to_string()).bind(card)
        .bind(cycle.to_string()).bind(due.to_string()).bind(total).execute(db).await
        .context("Could not add the statement. Check the card and look for a duplicate period")?;
    Ok(())
}

pub async fn payment(db: &SqlitePool, id: &str, request_id: &str, amount: i64) -> Result<()> {
    ensure!(
        amount > 0 && uuid::Uuid::parse_str(request_id).is_ok(),
        "Invalid payment"
    );
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let already_recorded: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM payments WHERE id=?)")
            .bind(request_id)
            .fetch_one(&mut *tx)
            .await?;
    if !already_recorded {
        let remaining: i64 =
            sqlx::query_scalar("SELECT remaining FROM statement_balances WHERE id=?")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(
            amount <= remaining,
            "The payment exceeds the outstanding balance"
        );
        let today = today().to_string();
        sqlx::query("INSERT INTO payments(id,statement_id,paid_date,recorded_date,amount) VALUES(?,?,?,?,?)")
            .bind(request_id).bind(id).bind(&today).bind(&today).bind(amount).execute(&mut *tx).await?;
        sqlx::query("UPDATE statements SET reminder_state='pending' WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
