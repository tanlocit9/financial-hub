pub(crate) mod vib;

use crate::required;
use anyhow::{ensure, Result};
use chrono::NaiveDate;

#[derive(Debug, PartialEq, Eq)]
pub struct Fields {
    pub total: i64,
    pub minimum: Option<i64>,
    pub due: NaiveDate,
    pub cycle: NaiveDate,
}

pub type Parser = fn(&str) -> Result<Fields>;

pub enum Input {
    Body(Parser),
    Pdf,
}

pub struct Bank {
    pub key: &'static str,
    pub sender_env: &'static str,
    pub card_env: &'static str,
    pub pdf_password_env: &'static str,
    pub inputs: &'static [Input],
    pub parse_pdf_fields: Parser,
}

const BANKS: &[Bank] = &[Bank {
    key: "vib",
    sender_env: "FINANCE_VIB_SENDER",
    card_env: "FINANCE_VIB_CARD_ID",
    pdf_password_env: "FINANCE_VIB_PDF_PASSWORD",
    inputs: &[Input::Body(vib::fields), Input::Pdf],
    parse_pdf_fields: vib::fields,
}];

pub struct MailRoute {
    pub bank: &'static Bank,
    pub sender: String,
    pub card: String,
}

pub fn find(key: &str) -> Option<&'static Bank> {
    BANKS.iter().find(|bank| bank.key == key)
}

pub fn configured_routes() -> Result<Vec<MailRoute>> {
    let mut routes: Vec<MailRoute> = Vec::new();
    for bank in BANKS {
        if std::env::var_os(bank.sender_env).is_none() && std::env::var_os(bank.card_env).is_none()
        {
            continue;
        }
        let sender = required(bank.sender_env)?.trim().to_ascii_lowercase();
        ensure!(
            !routes.iter().any(|other| other.sender == sender),
            "Two bank profiles use the same Gmail sender"
        );
        routes.push(MailRoute {
            bank,
            sender,
            card: required(bank.card_env)?,
        });
    }
    ensure!(
        !routes.is_empty(),
        "Configure at least one bank sender and card ID (FINANCE_VIB_SENDER and FINANCE_VIB_CARD_ID for VIB)"
    );
    Ok(routes)
}
