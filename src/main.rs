mod banks;
mod calendar;
mod db;
mod gmail;
mod google;
mod import;
mod pdf;
mod storage;
mod ui;

#[cfg(test)]
mod tests;

use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use sqlx::SqlitePool;
use std::{env, net::SocketAddr, path::PathBuf, sync::Arc};
use tokio::sync::Mutex;

#[derive(Parser)]
struct Args {
    #[arg(long, default_value = "data")]
    data_dir: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Serve {
        #[arg(long, default_value = "127.0.0.1:3030")]
        listen: SocketAddr,
    },
    AddCard {
        id: String,
        bank: String,
        name: String,
    },
    SyncGmail {
        #[arg(long)]
        message: Option<String>,
    },
    Parse {
        #[arg(long)]
        source: Option<i64>,
    },
    Import {
        file: PathBuf,
        #[arg(long)]
        origin: String,
        #[arg(long, required_unless_present = "apply")]
        dry_run: bool,
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
    },
    SyncCalendar,
}

#[derive(Clone)]
struct App {
    db: SqlitePool,
    dir: PathBuf,
    http: reqwest::Client,
    oauth: Arc<Mutex<Option<google::Pending>>>,
    job: Arc<Mutex<()>>,
}

impl App {
    async fn open(dir: PathBuf) -> Result<Self> {
        db::private_dir(&dir)?;
        Ok(Self {
            db: db::open(&dir).await?,
            dir,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(45))
                .build()?,
            oauth: Default::default(),
            job: Default::default(),
        })
    }
}

fn required(name: &str) -> Result<String> {
    env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .with_context(|| format!("Missing configuration setting {name}"))
}

fn main() {
    let args = Args::parse();
    // Load the environment before Tokio starts worker threads.
    let config = match dotenvy::from_path(".env") {
        Ok(()) => Ok(()),
        Err(error) if error.not_found() => Ok(()),
        Err(_) => Err(anyhow!(
            "Could not read .env. Check its syntax and read permissions."
        )),
    };
    if let Err(error) = config.and_then(|()| run(args)) {
        // Display application context only. Driver details may include source data.
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}

#[tokio::main]
async fn run(args: Args) -> Result<()> {
    let app = App::open(args.data_dir)
        .await
        .context("Could not open SQLite or the data directory")?;
    match args.command {
        Command::Serve { listen } => {
            if !listen.ip().is_loopback() || listen.port() == 0 {
                return Err(anyhow!("Use a loopback address with a fixed port"));
            }
            ui::serve(app, listen).await?;
        }
        Command::AddCard { id, bank, name } => db::add_card(&app.db, &id, &bank, &name).await?,
        Command::SyncGmail { message } => {
            let report = gmail::sync(&app, message.as_deref()).await?;
            println!("New PDFs saved: {}", report.saved_pdfs);
            println!(
                "Statement emails processed from body text: {}",
                report.statements_from_mail
            );
            for (id, reason) in report.review {
                println!("Message {id} needs review: {reason}");
            }
        }
        Command::Parse { source } => {
            let report = pdf::parse(&app, source).await?;
            println!("Parsed: {}. Needs review: {}", report.parsed, report.review);
        }
        Command::Import {
            file,
            origin,
            apply,
            ..
        } => import::run(&app.db, &file, &origin, apply).await?,
        Command::SyncCalendar => {
            println!("Updated {} statement periods", calendar::sync(&app).await?)
        }
    }
    Ok(())
}
