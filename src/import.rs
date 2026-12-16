use crate::{db, storage};
use anyhow::{bail, ensure, Context, Result};
use calamine::{open_workbook, Data, DataType, Reader, Xlsx};
use serde_json::{json, Value};
use sqlx::{Sqlite, SqliteConnection, SqlitePool};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
};

const CARDS: &[&str] = &[
    "ID",
    "Record Date",
    "Bank",
    "Card Name",
    "Credit Limit",
    "Spent Amount",
    "Installment Balance",
    "Available Limit",
];
const STATEMENTS: &[&str] = &[
    "Statement ID",
    "Bank/Card",
    "Cycle/Due Date",
    "Amount Due",
    "Due Date",
    "Paid Amount",
    "Remaining Due",
    "Status",
];
const PAYMENTS: &[&str] = &[
    "ID",
    "Actual Payment Date",
    "Record Date",
    "Statement ID",
    "Amount",
    "Notes",
    "Type",
    "Principal",
    "Interest",
    "Fee",
    "Remaining Periods After",
];
const LOANS: &[&str] = &[
    "Loan ID",
    "Bank",
    "Loan Name",
    "Principal Amount",
    "Term (Months)",
    "Pay Day",
    "First Due Date",
    "Per Period",
    "Total Paid",
    "Last Payment Date",
    "Remaining Periods",
];
const INSTALLMENTS: &[&str] = &[
    "ID",
    "Card",
    "Merchant",
    "Principal",
    "Months",
    "Start Date",
    "Monthly Amount",
    "Paid Months",
    "Paid Amount",
    "Remaining Balance",
    "Statement ID",
    "Notes",
    "Paid Principal",
    "Paid Fee",
    "Status",
    "Remaining Months",
];
const BROKERS: &[&str] = &["broker_id", "broker_name"];
const RECOMMENDATIONS: &[&str] = &[
    "recommendation_id",
    "broker_id",
    "published_at",
    "recorded_at",
    "symbol",
    "market",
    "action",
    "price_unit",
    "entry_min",
    "entry_max",
    "target_min",
    "target_max",
    "stop_loss_min",
    "stop_loss_max",
    "original_content",
    "source",
    "supersedes_id",
    "submission_id",
];
const SHEETS: &[(&str, &[&str], usize)] = &[
    ("Credit Cards", CARDS, 8),
    ("Loans", LOANS, 11),
    ("Statements", STATEMENTS, 5),
    ("Payments", PAYMENTS, 6),
    ("Installments", INSTALLMENTS, 16),
    ("Brokers", BROKERS, 2),
    ("Broker Recommendations", RECOMMENDATIONS, 18),
];

#[derive(Default)]
struct Sheet {
    rows: Vec<Row>,
    issues: Vec<String>,
}

struct Row {
    line: usize,
    cells: Vec<Value>,
    formulas: BTreeMap<usize, String>,
}

impl Row {
    fn value(&self, col: usize) -> &Value {
        self.cells.get(col).unwrap_or(&Value::Null)
    }

    fn text(&self, col: usize) -> Option<String> {
        let value = self.value(col);
        let text = match value {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            _ => return None,
        };
        (!text.is_empty()).then_some(text)
    }

    fn field(&self, col: usize) -> Result<String> {
        self.text(col)
            .with_context(|| format!("Missing column {}", col + 1))
    }

    fn date(&self, col: usize) -> Result<Option<String>> {
        self.text(col)
            .map(|value| {
                db::date(&value)
                    .map(|date| date.to_string())
                    .with_context(|| format!("Column {} contains an invalid date", col + 1))
            })
            .transpose()
    }

    fn required_date(&self, col: usize) -> Result<String> {
        self.date(col)?
            .with_context(|| format!("Missing date in column {}", col + 1))
    }

    fn integer(&self, col: usize) -> Result<Option<i64>> {
        self.text(col)
            .map(|value| {
                value
                    .strip_suffix(".0")
                    .unwrap_or(&value)
                    .parse::<i64>()
                    .with_context(|| format!("Column {} must contain an integer", col + 1))
            })
            .transpose()
    }

    fn money(&self, col: usize) -> Result<i64> {
        self.integer(col)?
            .with_context(|| format!("Missing amount in column {}", col + 1))
    }

    fn price(&self, col: usize) -> Result<Option<i64>> {
        self.text(col)
            .map(|value| {
                let (whole, fraction) = value.split_once('.').unwrap_or((&value, ""));
                ensure!(
                    !whole.is_empty()
                        && fraction.len() <= 3
                        && whole
                            .bytes()
                            .chain(fraction.bytes())
                            .all(|b| b.is_ascii_digit()),
                    "The recommendation price must convert to a whole VND amount"
                );
                let whole: i64 = whole
                    .parse()
                    .context("The recommendation price exceeds the supported range")?;
                let cents: i64 = format!("{fraction:0<3}").parse()?;
                whole
                    .checked_mul(1000)
                    .and_then(|v| v.checked_add(cents))
                    .context("The recommendation price exceeds the supported range")
            })
            .transpose()
    }
}

fn cell(data: &Data) -> Value {
    match data {
        Data::Empty => Value::Null,
        Data::Int(n) => json!(n),
        Data::Float(n) if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 => json!(*n as i64),
        Data::Float(n) => json!(n),
        Data::DateTime(_) => data
            .as_datetime()
            .map(|d| {
                if d.time() == chrono::NaiveTime::MIN {
                    json!(d.date().to_string())
                } else {
                    json!(d.format("%Y-%m-%dT%H:%M:%S").to_string())
                }
            })
            .unwrap_or_default(),
        Data::String(text) | Data::DateTimeIso(text) | Data::DurationIso(text) => json!(text),
        Data::Bool(value) => json!(value),
        Data::Error(_) => json!({"cell_error":true}),
    }
}

fn load_xlsx(path: &Path) -> Result<BTreeMap<String, Sheet>> {
    let mut book: Xlsx<_> = open_workbook(path).context("Could not read the XLSX workbook")?;
    let mut result = BTreeMap::new();
    for &(sheet, headers, minimum) in SHEETS {
        if !book.sheet_names().iter().any(|name| name == sheet) {
            continue;
        }
        let values = book
            .worksheet_range(sheet)
            .context("Could not read the cell value")?;
        let formulas = book
            .worksheet_formula(sheet)
            .context("Could not read the cell formula")?;
        let mut tab = Sheet::default();
        let Some((_, last_col)) = values.end() else {
            tab.issues.push("Missing header".into());
            result.insert(sheet.to_owned(), tab);
            continue;
        };
        let count = ((last_col + 1) as usize).min(headers.len());
        if count < minimum
            || (0..count).any(|index| {
                let actual = values
                    .get_value((0, index as u32))
                    .and_then(DataType::get_string)
                    .unwrap_or("")
                    .trim();
                actual != headers[index]
                    && !(sheet == "Payments" && index >= minimum && actual.is_empty())
            })
        {
            tab.issues
                .push("The header does not match the expected schema".into());
        }
        let last_row = values
            .end()
            .unwrap_or_default()
            .0
            .max(formulas.end().unwrap_or_default().0);
        for row in 1..=last_row {
            let cells: Vec<_> = (0..headers.len())
                .map(|col| {
                    values
                        .get_value((row, col as u32))
                        .map(cell)
                        .unwrap_or_default()
                })
                .collect();
            let formulas = (0..headers.len())
                .filter_map(|col| {
                    formulas
                        .get_value((row, col as u32))
                        .filter(|s| !s.is_empty())
                        .map(|s| (col, s.clone()))
                })
                .collect::<BTreeMap<_, _>>();
            if cells.iter().any(|v| !v.is_null() && v.as_str() != Some("")) || !formulas.is_empty()
            {
                tab.rows.push(Row {
                    line: row as usize + 1,
                    cells,
                    formulas,
                });
            }
        }
        result.insert(sheet.to_owned(), tab);
    }
    Ok(result)
}

fn load_seed(path: &Path) -> Result<BTreeMap<String, Sheet>> {
    let input = fs::read_to_string(path).context("Could not read the seed file")?;
    // Apps Script emits unquoted top-level keys and JSON rows. Do not execute JavaScript.
    let trimmed = input.trim_start_matches('\u{feff}').trim();
    let seed = if let Some(body) = trimmed.strip_prefix("const SEED_DATA =") {
        let keys = regex::Regex::new(r"(?m)^([ \t]*)(cards|statements|payments|loans)([ \t]*:)")?;
        keys.replace_all(body.trim_end_matches(';'), "${1}\"${2}\"${3}")
            .into_owned()
    } else {
        trimmed.to_owned()
    };
    let seed: BTreeMap<String, Vec<Vec<Value>>> = serde_json::from_str(&seed)
        .context("The seed does not match the exportSeedJson() format")?;
    let mut result = BTreeMap::new();
    for (key, sheet) in [
        ("cards", "Credit Cards"),
        ("loans", "Loans"),
        ("statements", "Statements"),
        ("payments", "Payments"),
    ] {
        if let Some(records) = seed.get(key) {
            let mut tab = Sheet::default();
            for (index, values) in records.iter().enumerate() {
                let mut cells = values.clone();
                if sheet == "Loans" && cells.len() == 9 {
                    cells.splice(8..8, [Value::Null, Value::Null]);
                }
                tab.rows.push(Row {
                    line: index + 1,
                    cells,
                    formulas: BTreeMap::new(),
                });
            }
            result.insert(sheet.to_owned(), tab);
        }
    }
    Ok(result)
}

fn load_csv(path: &Path) -> Result<BTreeMap<String, Sheet>> {
    let mut csv = csv::Reader::from_path(path).context("Could not read the CSV")?;
    let header = csv.headers().context("Could not read the CSV header")?;
    let sheet = if header.iter().eq(BROKERS.iter().copied()) {
        "Brokers"
    } else if header.iter().eq(RECOMMENDATIONS.iter().copied()) {
        "Broker Recommendations"
    } else {
        bail!("The CSV must use the Brokers or Broker Recommendations header");
    };
    let mut tab = Sheet::default();
    for (index, row) in csv.records().enumerate() {
        let row = row.with_context(|| format!("Invalid CSV record {}", index + 2))?;
        tab.rows.push(Row {
            line: index + 2,
            cells: row.iter().map(|v| json!(v)).collect(),
            formulas: BTreeMap::new(),
        });
    }
    Ok(BTreeMap::from([(sheet.to_owned(), tab)]))
}

async fn resolve_card(tx: &mut SqliteConnection, label: &str) -> Result<String> {
    let matches: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM cards WHERE id=? OR bank || ' - ' || name=? OR EXISTS (
            SELECT 1 FROM import_sources i WHERE i.sheet='Credit Cards'
            AND json_extract(i.baseline_json,'$.values[0]')=cards.id
            AND trim(json_extract(i.baseline_json,'$.values[2]')) || ' - ' ||
                trim(json_extract(i.baseline_json,'$.values[3]'))=?
        )",
    )
    .bind(label)
    .bind(label)
    .fetch_all(tx)
    .await
    .context("Could not look up the card")?;
    ensure!(
        matches.len() == 1,
        "Bank/Card does not identify a unique card"
    );
    Ok(matches[0].clone())
}

async fn insert(
    tx: &mut SqliteConnection,
    sheet: &str,
    id: &str,
    source: &str,
    row: &Row,
) -> Result<()> {
    let reborrow = &mut *tx;
    match sheet {
        "Credit Cards" => {
            let date = row.required_date(1)?;
            sqlx::query("INSERT INTO cards VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET bank=excluded.bank,name=excluded.name
                WHERE EXISTS (SELECT 1 FROM card_snapshots WHERE card_id=excluded.id AND source_id LIKE ? ESCAPE '!') AND
                ? >= (SELECT MAX(recorded_date) FROM card_snapshots WHERE card_id=excluded.id)")
                .bind(id).bind(row.field(2)?).bind(row.field(3)?)
                .bind(format!("{}:%", source.replace('!',"!!").replace('%',"!%").replace('_',"!_")))
                .bind(&date).execute(reborrow).await.context("Could not save the card")?;
            sqlx::query("INSERT INTO card_snapshots VALUES(?,?,?,?,?,?,?)")
                .bind(format!("{source}:{id}@{date}"))
                .bind(id)
                .bind(date)
                .bind(row.integer(4)?)
                .bind(row.integer(5)?)
                .bind(row.integer(6)?)
                .bind(row.integer(7)?)
                .execute(tx)
                .await
                .context("Duplicate or invalid card snapshot for this date")?;
        }
        "Loans" => {
            sqlx::query("INSERT INTO loans VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(id)
                .bind(row.field(1)?)
                .bind(row.field(2)?)
                .bind(row.money(3)?)
                .bind(row.integer(4)?)
                .bind(row.integer(5)?)
                .bind(row.date(6)?)
                .bind(row.integer(7)?)
                .bind(row.integer(10)?)
                .execute(reborrow)
                .await
                .context("Duplicate loan ID or invalid loan")?;
        }
        "Statements" => {
            let label = row.field(1)?;
            let (card, loan) = if id.starts_with("LOAN_SK_") {
                let candidate = label.split(" | ").next().unwrap_or(&label);
                let exists: bool =
                    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM loans WHERE id=?)")
                        .bind(candidate)
                        .fetch_one(&mut *reborrow)
                        .await
                        .context("Could not look up the loan")?;
                ensure!(exists, "Could not find the loan for this statement period");
                (None, Some(candidate.to_owned()))
            } else {
                (Some(resolve_card(&mut *reborrow, &label).await?), None)
            };
            sqlx::query("INSERT INTO statements(id,card_id,loan_id,statement_date,due_date,total,source_type) VALUES(?,?,?,?,?,?,'legacy')")
                .bind(id).bind(card).bind(loan).bind(row.date(2)?).bind(row.required_date(4)?)
                .bind(row.money(3)?).execute(reborrow).await.context("Duplicate statement ID or period, or invalid date or amount")?;
        }
        "Payments" => {
            let reference = row.field(3)?;
            let kind = row.text(6);
            ensure!(
                kind.as_deref()
                    .is_none_or(|k| matches!(k, "Card Statement" | "Loan")),
                "Unsupported payment Type"
            );
            let statement: Option<(Option<String>,)> =
                sqlx::query_as("SELECT loan_id FROM statements WHERE id=?")
                    .bind(&reference)
                    .fetch_optional(&mut *reborrow)
                    .await
                    .context("Could not look up the statement for this payment")?;
            let direct_loan: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM loans WHERE id=?)")
                    .bind(&reference)
                    .fetch_one(&mut *reborrow)
                    .await
                    .context("Could not look up the loan for this payment")?;
            let (statement, loan) = match (statement, direct_loan) {
                (Some((loan,)), false)
                    if (loan.is_some() && kind.as_deref() != Some("Card Statement"))
                        || (loan.is_none() && kind.as_deref() != Some("Loan")) =>
                {
                    (Some(reference), None)
                }
                (None, true) if kind.as_deref() != Some("Card Statement") => {
                    (None, Some(reference))
                }
                _ => {
                    bail!("The payment reference is missing, ambiguous, or conflicts with its Type")
                }
            };
            sqlx::query("INSERT INTO payments(id,statement_id,loan_id,paid_date,recorded_date,amount,notes,principal,interest,fee,remaining_periods) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
                .bind(id).bind(statement).bind(loan).bind(row.date(1)?).bind(row.required_date(2)?)
                .bind(row.money(4)?).bind(row.text(5).unwrap_or_default()).bind(row.integer(7)?)
                .bind(row.integer(8)?).bind(row.integer(9)?).bind(row.integer(10)?)
                .execute(reborrow).await.context("Duplicate payment ID or invalid amount")?;
        }
        "Installments" => {
            let card = resolve_card(&mut *reborrow, &row.field(1)?).await?;
            let statement = row.text(10);
            if let Some(statement) = &statement {
                let exists: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM statements WHERE id=? AND card_id=?)",
                )
                .bind(statement)
                .bind(&card)
                .fetch_one(&mut *reborrow)
                .await
                .context("Could not look up the installment statement")?;
                ensure!(
                    exists,
                    "The installment statement belongs to a different card"
                );
            }
            sqlx::query("INSERT INTO installments VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
                .bind(id)
                .bind(card)
                .bind(statement)
                .bind(row.field(2)?)
                .bind(row.money(3)?)
                .bind(row.money(4)?)
                .bind(row.date(5)?)
                .bind(row.integer(6)?)
                .bind(row.integer(7)?)
                .bind(row.integer(8)?)
                .bind(row.integer(9)?)
                .bind(row.text(11))
                .bind(row.integer(12)?)
                .bind(row.integer(13)?)
                .bind(row.text(14))
                .bind(row.integer(15)?)
                .execute(reborrow)
                .await
                .context("Duplicate installment ID or invalid installment")?;
        }
        "Brokers" => {
            sqlx::query("INSERT INTO brokers VALUES(?,?)")
                .bind(id)
                .bind(row.field(1)?)
                .execute(reborrow)
                .await
                .context("Duplicate broker ID")?;
        }
        "Broker Recommendations" => {
            let action = row.field(6)?;
            let unit = row.field(7)?;
            ensure!(
                matches!(action.as_str(), "BUY" | "HOLD" | "SELL") && unit == "1000 VND",
                "Invalid Action or price unit"
            );
            let supersedes = row.text(16);
            if let Some(parent) = &supersedes {
                let exists: bool =
                    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM recommendations WHERE id=?)")
                        .bind(parent)
                        .fetch_one(&mut *reborrow)
                        .await
                        .context("Could not look up the recommendation")?;
                ensure!(
                    exists,
                    "Missing superseded recommendation or incorrect journal order"
                );
            }
            sqlx::query("INSERT INTO recommendations VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
                .bind(id)
                .bind(row.field(1)?)
                .bind(row.text(2))
                .bind(row.field(3)?)
                .bind(row.field(4)?)
                .bind(row.field(5)?)
                .bind(action)
                .bind(unit)
                .bind(row.price(8)?)
                .bind(row.price(9)?)
                .bind(row.price(10)?)
                .bind(row.price(11)?)
                .bind(row.price(12)?)
                .bind(row.price(13)?)
                .bind(row.text(14))
                .bind(row.text(15))
                .bind(supersedes)
                .bind(row.text(17))
                .execute(reborrow)
                .await
                .context("Duplicate recommendation ID or missing broker")?;
        }
        _ => bail!("No mapping for this sheet"),
    }
    Ok(())
}

#[derive(Default, Debug)]
struct Counts {
    rows: usize,
    ready: usize,
    duplicates: usize,
    missing: usize,
    errors: usize,
}

async fn register(
    tx: &mut SqliteConnection,
    origin: &str,
    sheet: &str,
    row: &Row,
    fingerprint: &str,
) -> Result<bool> {
    let id = row.field(0)?;
    let source_id = if sheet == "Credit Cards" {
        format!("{id}@{}", row.required_date(1)?)
    } else {
        id.clone()
    };
    let old: Option<String> = sqlx::query_scalar(
        "SELECT fingerprint FROM import_sources WHERE origin=? AND sheet=? AND source_id=?",
    )
    .bind(origin)
    .bind(sheet)
    .bind(&source_id)
    .fetch_optional(&mut *tx)
    .await
    .context("Could not read the source key")?;
    if let Some(old) = old {
        ensure!(
            old == fingerprint,
            "The source key already exists with different data"
        );
        return Ok(false);
    }
    ensure!(
        !row.cells.iter().any(Value::is_object),
        "The source cell contains a spreadsheet error"
    );
    insert(tx, sheet, &id, origin, row).await?;
    sqlx::query("INSERT INTO import_sources VALUES(?,?,?,?,?,?)")
        .bind(origin)
        .bind(sheet)
        .bind(source_id)
        .bind(row.line as i64)
        .bind(fingerprint)
        .bind(json!({"values":row.cells,"formulas":row.formulas}).to_string())
        .execute(tx)
        .await
        .context("Could not save the import source")?;
    Ok(true)
}

pub async fn run(db: &SqlitePool, path: &Path, origin: &str, apply: bool) -> Result<()> {
    ensure!(
        !origin.trim().is_empty() && !origin.contains(':'),
        "Origin must be a stable identifier without a colon"
    );
    let tables = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("xlsx") => load_xlsx(path)?,
        Some("js" | "gs" | "json") => load_seed(path)?,
        Some("csv") => load_csv(path)?,
        _ => bail!("Supported formats: XLSX, JS/GS/JSON seeds, and recommendation CSV files"),
    };
    ensure!(!tables.is_empty(), "No supported sheets found");
    let mut tx = db
        .begin_with("BEGIN IMMEDIATE")
        .await
        .context("Could not start the import transaction")?;
    let mut issues = 0;
    for &(sheet, _, _) in SHEETS {
        let Some(table) = tables.get(sheet) else {
            println!("{sheet}: absent from the export");
            continue;
        };
        let mut counts = Counts {
            rows: table.rows.len(),
            ..Default::default()
        };
        for problem in &table.issues {
            println!("{sheet}: {problem}");
            issues += 1;
            counts.errors += 1;
        }
        let mut seen = HashSet::new();
        if table.issues.is_empty() {
            for row in &table.rows {
                let fingerprint =
                    storage::digest(&serde_json::to_vec(&(&row.cells, &row.formulas))?);
                let mut row_tx = sqlx::Acquire::begin(&mut tx).await?;
                match register(&mut row_tx, origin, sheet, row, &fingerprint).await {
                    Ok(inserted) => {
                        row_tx.commit().await?;
                        if inserted {
                            counts.ready += 1;
                        } else {
                            counts.duplicates += 1;
                        }
                        if !seen.insert(fingerprint) {
                            println!("{sheet} #{}: Duplicate record", row.line);
                        }
                    }
                    Err(error) => {
                        row_tx.rollback().await?;
                        issues += 1;
                        let reason = error.to_string();
                        if reason.starts_with("Missing") {
                            counts.missing += 1;
                        } else {
                            counts.errors += 1;
                        }
                        println!("{sheet} #{}: {reason}", row.line);
                    }
                }
            }
        }
        println!(
            "{sheet}: {} rows, {} ready to import, {} duplicates, {} missing data, {} mapping errors",
            counts.rows, counts.ready, counts.duplicates, counts.missing, counts.errors
        );
    }
    issues += reconcile(&mut tx, origin).await?;
    if apply && issues == 0 {
        tx.commit().await.context("Could not commit the import")?;
        println!("Import committed");
    } else {
        tx.rollback().await?;
        ensure!(!apply, "Import rolled back because some rows need review");
        println!("Dry run rolled back. Items needing review: {issues}");
    }
    Ok(())
}

async fn reconcile(tx: &mut SqliteConnection, origin: &str) -> Result<usize> {
    let rows: Vec<(String, String, i64, i64, String, i64, i64, String)> =
        sqlx::query_as::<Sqlite, _>(
            "SELECT COALESCE(s.card_id,s.loan_id),s.due_date,s.total,s.remaining,i.baseline_json,
            i.row_number,s.paid,s.payment_status FROM statement_balances s
        JOIN import_sources i ON i.source_id=s.id WHERE i.origin=? AND i.sheet='Statements'
        ORDER BY 1,2,6",
        )
        .bind(origin)
        .fetch_all(&mut *tx)
        .await
        .context("Could not reconcile statements")?;
    let mut totals = BTreeMap::<String, (i64, i128, i128, String)>::new();
    let mut conflicts = 0;
    for (account, due, total, remaining, baseline, line, paid, status) in rows {
        let entry = totals.entry(account).or_insert((0, 0, 0, due.clone()));
        entry.0 += 1;
        entry.1 += i128::from(total);
        entry.2 += i128::from(remaining);
        let value: Value = serde_json::from_str(&baseline)?;
        let baseline = Row {
            line: line as usize,
            cells: value["values"].as_array().cloned().unwrap_or_default(),
            formulas: BTreeMap::new(),
        };
        let legacy_status = match status.as_str() {
            "paid" => "Paid",
            "partial" => "Partially Paid",
            _ if due < db::today().to_string() => "Needs Confirmation",
            _ => "Unpaid",
        };
        let mismatch = baseline.integer(5)?.is_some_and(|x| x != paid)
            || baseline.integer(6)?.is_some_and(|x| x != remaining);
        if mismatch {
            conflicts += 1;
        }
        let cached_status = baseline.text(7);
        println!(
            "Statements #{line}: due {due}, total {total}, paid {paid}, outstanding {remaining}{}{}",
            if mismatch {
                " · amount differs from XLSX"
            } else {
                ""
            },
            if cached_status.is_some_and(|old| old != legacy_status) {
                " · XLSX status differs on the run date"
            } else {
                ""
            }
        );
    }
    for (account, (count, total, remaining, first_due)) in totals {
        println!("{account}: {count} statement periods, total {total}, outstanding {remaining}, earliest due date {first_due}");
    }
    let loans: Vec<(i64,String,i64,Option<String>)> = sqlx::query_as(
        "SELECT i.row_number,i.baseline_json,COALESCE(SUM(p.amount),0),MAX(p.paid_date)
         FROM import_sources i JOIN loans l ON l.id=i.source_id
         LEFT JOIN payments p ON p.loan_id=l.id OR p.statement_id IN (SELECT id FROM statements WHERE loan_id=l.id)
         WHERE i.origin=? AND i.sheet='Loans' GROUP BY l.id,i.row_number,i.baseline_json ORDER BY i.row_number"
    ).bind(origin).fetch_all(&mut *tx).await.context("Could not reconcile loans")?;
    for (line, baseline, paid, last) in loans {
        let value: Value = serde_json::from_str(&baseline)?;
        let cached = Row {
            line: line as usize,
            cells: value["values"].as_array().cloned().unwrap_or_default(),
            formulas: BTreeMap::new(),
        };
        let mismatch = cached.integer(8)?.is_some_and(|old| old != paid)
            || cached.date(9)?.is_some_and(|old| Some(old) != last);
        if mismatch {
            conflicts += 1;
        }
        println!(
            "Loans #{line}: paid {paid}, last payment {}{}",
            last.as_deref().unwrap_or("none"),
            if mismatch {
                " · value differs from XLSX"
            } else {
                ""
            }
        );
    }
    Ok(conflicts)
}
