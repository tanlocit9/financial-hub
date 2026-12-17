use super::Fields;
use crate::db;
use anyhow::{ensure, Context, Result};
use regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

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
