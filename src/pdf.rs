use crate::{db, storage, App};
use anyhow::{ensure, Context, Result};
use chrono::NaiveDate;
use regex::Regex;
use sqlx::{FromRow, SqliteConnection};
use std::{env, sync::LazyLock};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

#[derive(Debug, PartialEq, Eq)]
pub struct Fields {
    pub total: i64,
    pub minimum: Option<i64>,
    pub due: NaiveDate,
    pub cycle: NaiveDate,
}

static TOTAL: LazyLock<Regex> = LazyLock::new(|| {
    labeled(
    "du no cuoi ky|statement balance|closing balance|tong (?:so )?tien (?:(?:phai|can) )?thanh toan|total (?:amount|payment) due",
    r"(?:vnd[ \t]*)?([0-9]+(?:[., ][0-9]+)*)(?:[ \t]*(?:vnd|₫|d))?",
)
});
static MINIMUM: LazyLock<Regex> = LazyLock::new(|| {
    labeled(
        "so tien thanh toan toi thieu|thanh toan toi thieu|minimum (?:amount|payment)(?: due)?",
        r"(?:vnd[ \t]*)?([0-9]+(?:[., ][0-9]+)*)(?:[ \t]*(?:vnd|₫|d))?",
    )
});
const DATE: &str = r"([0-9]{1,4}[-/][0-9]{1,2}[-/][0-9]{1,4})";
static DUE: LazyLock<Regex> = LazyLock::new(|| {
    labeled(
        "ngay den han thanh toan|ngay thanh toan den han|payment due date|due date",
        DATE,
    )
});
static CYCLE: LazyLock<Regex> = LazyLock::new(|| {
    labeled(
        "ngay sao ke|ngay chot (?:sao ke|ky)|statement date|closing date",
        DATE,
    )
});

fn labeled(labels: &str, value: &str) -> Regex {
    Regex::new(&format!(r"(?m)^[ \t]*(?:{labels})\b(?:[ \t]*(?:[/|][ \t]*(?:{labels})|\((?:{labels})\)))?(?:[ \t]*\(vnd\))?[ \t]*(?:[:：][ \t]*)?(?:\r?\n[ \t]*)?{value}[ \t]*\r?$"))
        .expect("valid VIB field regex")
}

fn unique<T: Eq>(
    pattern: &Regex,
    text: &str,
    read: impl Fn(&str) -> Result<T>,
) -> Result<Option<T>> {
    let mut value = None;
    for m in pattern.captures_iter(text) {
        let next = read(&m[1])?;
        ensure!(
            value.as_ref().is_none_or(|old| old == &next),
            "A VIB field has conflicting values"
        );
        value = Some(next);
    }
    Ok(value)
}

fn amount(value: &str) -> Result<i64> {
    let groups: Vec<_> = value.split(['.', ',', ' ']).collect();
    ensure!(
        groups.len() == 1 || (groups[0].len() <= 3 && groups[1..].iter().all(|g| g.len() == 3)),
        "The VND amount format needs review"
    );
    groups
        .concat()
        .parse()
        .context("The VND amount exceeds the supported range")
}

pub fn fields(text: &str) -> Result<Fields> {
    let text: String = text
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
        .replace('đ', "d")
        .replace(['\u{a0}', '\u{202f}'], " ");
    let total = unique(&TOTAL, &text, amount)?.context("Missing total amount due")?;
    let minimum = unique(&MINIMUM, &text, amount)?;
    let due = unique(&DUE, &text, db::date)?.context("Missing payment due date")?;
    let cycle = unique(&CYCLE, &text, db::date)?
        .context("Missing statement date. Confirm the statement period")?;
    ensure!(
        cycle <= due && minimum.is_none_or(|m| m <= total),
        "The statement fields are inconsistent"
    );
    Ok(Fields {
        total,
        minimum,
        due,
        cycle,
    })
}

pub fn read(bytes: &[u8], password: Option<&str>) -> Result<Fields> {
    let password = password
        .filter(|p| !p.is_empty())
        .context("Missing FINANCE_VIB_PDF_PASSWORD")?;
    let mut pdf = lopdf::Document::load_mem_with_password(bytes, password)
        .context("Could not open the PDF. Check the password and encryption method")?;
    let pages = pdf.get_pages();
    // lopdf's text extractor breaks on ET. Add boundaries for common line
    // positioning operators to its in-memory copy, without writing a PDF.
    for page in pages.values() {
        use lopdf::{
            content::{Content, Operation},
            Dictionary, Object, Stream,
        };
        let content = pdf
            .get_and_decode_page_content(*page)
            .context("Could not read the PDF page contents")?;
        let mut operations = Vec::new();
        let mut previous_y = None;
        for op in content.operations {
            let numeric = |index: usize| match op.operands.get(index) {
                Some(Object::Integer(value)) => Some(*value as f32),
                Some(Object::Real(value)) => Some(*value),
                _ => None,
            };
            let newline = match op.operator.as_str() {
                "BT" => {
                    previous_y = None;
                    false
                }
                "Td" | "TD" => numeric(1).is_some_and(|dy| dy != 0.0),
                "Tm" => {
                    let y = numeric(5);
                    let changed = previous_y
                        .zip(y)
                        .is_some_and(|(old, new): (f32, f32)| (old - new).abs() > 0.5);
                    previous_y = y;
                    changed
                }
                "T*" => true,
                _ => false,
            };
            if newline {
                operations.push(Operation::new("ET", vec![]));
            }
            operations.push(op);
        }
        let data = Content { operations }
            .encode()
            .context("Could not normalize the PDF text")?;
        let stream = pdf.add_object(Stream::new(Dictionary::new(), data));
        pdf.get_dictionary_mut(*page)
            .context("Could not normalize the PDF page")?
            .set("Contents", Object::Reference(stream));
    }
    let text = pdf
        .extract_text(&pages.keys().copied().collect::<Vec<_>>())
        .context("Could not extract text from the PDF")?;
    fields(&text)
}

#[derive(FromRow)]
struct Source {
    id: i64,
    object_key: String,
    storage: String,
    card_id: String,
}

#[derive(Default)]
pub struct Report {
    pub parsed: usize,
    pub review: usize,
}

pub async fn parse(app: &App, only: Option<i64>) -> Result<Report> {
    let _lock = app.job.lock().await;
    let sources = sqlx::query_as::<_, Source>(
        "SELECT id,object_key,storage,card_id FROM pdf_sources WHERE status<>'parsed' AND (? IS NULL OR id=?) ORDER BY id",
    ).bind(only).bind(only).fetch_all(&app.db).await?;
    let mut report = Report::default();
    for source in sources {
        let parsed = match storage::get(app, &source.storage, &source.object_key).await {
            Ok(bytes) => tokio::task::spawn_blocking(move || {
                read(&bytes, env::var("FINANCE_VIB_PDF_PASSWORD").ok().as_deref())
            })
            .await
            .context("The PDF reading task was interrupted")?,
            Err(_) => Err(anyhow::anyhow!(
                "Could not read or verify the original PDF. Check storage and try again"
            )),
        };
        let accepted = match parsed {
            Ok(fields) => reconcile(app, source.id, &source.card_id, fields).await?,
            Err(reason) => {
                sqlx::query("UPDATE pdf_sources SET status='review', review_reason=? WHERE id=? AND status<>'parsed'")
                    .bind(reason.to_string()).bind(source.id).execute(&app.db).await?;
                false
            }
        };
        if accepted {
            report.parsed += 1;
        } else {
            report.review += 1;
        }
    }
    Ok(report)
}

pub async fn reconcile(app: &App, source: i64, card: &str, values: Fields) -> Result<bool> {
    let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
    let state: String = sqlx::query_scalar("SELECT status FROM pdf_sources WHERE id=?")
        .bind(source)
        .fetch_one(&mut *tx)
        .await?;
    if state == "parsed" {
        return Ok(true);
    }
    let Some(statement) = reconcile_statement(&mut tx, card, values).await? else {
        sqlx::query("UPDATE pdf_sources SET status='review',review_reason=? WHERE id=?")
            .bind("Duplicate statement period or conflicting data. Confirm the target statement under Needs Review")
            .bind(source)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(false);
    };
    sqlx::query(
        "UPDATE pdf_sources SET status='parsed',review_reason=NULL,statement_id=? WHERE id=?",
    )
    .bind(statement)
    .bind(source)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

pub(crate) async fn reconcile_statement(
    connection: &mut SqliteConnection,
    card: &str,
    values: Fields,
) -> Result<Option<String>> {
    let existing: Option<(String, i64, Option<i64>, String, Option<String>)> = sqlx::query_as(
        "SELECT id,total,minimum,due_date,statement_date FROM statements
        WHERE card_id=? AND (statement_date=? OR (statement_date IS NULL AND due_date=?))
        ORDER BY statement_date IS NULL LIMIT 1",
    )
    .bind(card)
    .bind(values.cycle.to_string())
    .bind(values.due.to_string())
    .fetch_optional(&mut *connection)
    .await?;
    let statement = if let Some((id, total, minimum, due, cycle)) = existing {
        if total != values.total
            || (minimum.is_some() && values.minimum.is_some() && minimum != values.minimum)
            || due != values.due.to_string()
            || cycle.is_none()
        {
            return Ok(None);
        }
        sqlx::query("UPDATE statements SET minimum=COALESCE(minimum,?) WHERE id=?")
            .bind(values.minimum)
            .bind(&id)
            .execute(&mut *connection)
            .await?;
        id
    } else {
        let id = uuid::Uuid::new_v4().simple().to_string();
        sqlx::query("INSERT INTO statements(id,card_id,statement_date,due_date,total,minimum,source_type) VALUES(?,?,?,?,?,?,'gmail')")
            .bind(&id).bind(card).bind(values.cycle.to_string()).bind(values.due.to_string())
            .bind(values.total).bind(values.minimum).execute(&mut *connection).await?;
        id
    };
    Ok(Some(statement))
}

pub async fn confirm(app: &App, source: i64, statement: &str) -> Result<()> {
    let done = sqlx::query("UPDATE pdf_sources SET status='parsed',review_reason=NULL,statement_id=?
        WHERE id=? AND status='review' AND EXISTS (SELECT 1 FROM statements WHERE id=? AND card_id=pdf_sources.card_id)")
        .bind(statement).bind(source).bind(statement).execute(&app.db).await?;
    ensure!(
        done.rows_affected() == 1,
        "Select a statement for the same card and a source that needs review"
    );
    Ok(())
}
