# Financial Hub

Financial Hub is a personal debt management app built with Rust, Axum, SQLx, and SQLite. It serves HTML on a loopback address. SQLite stores statement periods, payments, tags, reminder status, and source metadata. Amounts are stored as whole VND, and business dates use Vietnam local dates in `YYYY-MM-DD` format. **Upcoming payments** lists outstanding balances by due date, followed by paid statements.

## Connect your Google account and read Gmail

1. In Google Cloud, enable **Gmail API**, configure the consent screen, and create a **Desktop app** OAuth client. If the app is in **Testing**, add the Gmail account you intend to use under **Test users**. [Google's OAuth guide](https://developers.google.com/identity/protocols/oauth2/native-app)
2. Set `FINANCE_GOOGLE_CLIENT_ID` and `FINANCE_GOOGLE_CLIENT_SECRET` in the project directory's `.env` file. The app reads this file at startup and gives precedence to variables already set in the environment. Install stable Rust and run this command from the project directory.

   ```sh
   cargo run serve
   ```

3. Open [http://127.0.0.1:3030](http://127.0.0.1:3030), click **Connect or reconnect Gmail**, select your Google account, and grant the `gmail.readonly` scope.
4. When the browser returns to the app, click **Check Gmail connection** to confirm the connected account.
5. Click **Choose a Gmail label**, select the label you use for statement emails, and click **Save label**. The app stores the selection in SQLite and uses it when you click **Read VIB statement emails**.

The default data directory is `./data`. If you previously used `--data-dir`, pass the same path to keep using the existing SQLite database and tokens. To run the compiled binary locally, run `cargo build --release` and then `target/release/financial-hub serve` from the project directory. On WSL, keep the data directory on the Linux filesystem. Restrict access to your account, including for SQLite and PDF backups. To back up a running database, use SQLite's backup tools. You can also stop the app before copying the database.

## Gmail and password-protected statement PDFs

The loopback redirect uses PKCE and state. Separate Gmail and Calendar refresh tokens are stored in `<data-dir>/tokens` using atomic writes. On Unix, token files require permissions of 0600 or stricter. On Windows, use a directory whose ACL limits access to your account. Keep environment files, tokens, workbooks, and reports in a private location outside Git. Load secrets from a private file so passwords stay out of shell history.

| Variable | Setting |
| --- | --- |
| `FINANCE_GOOGLE_CLIENT_ID`, `FINANCE_GOOGLE_CLIENT_SECRET` | Personal Desktop app OAuth client |
| `FINANCE_VIB_SENDER` | Exact From address on VIB emails |
| `FINANCE_VIB_LABEL` | Label to use until one is selected in the UI. Defaults to `finance/vib-statement` |
| `FINANCE_VIB_CARD_ID` | Card ID in SQLite. Use an imported ID or create one with `add-card ID BANK CARD_NAME` |
| `FINANCE_VIB_PDF_PASSWORD` | Password for parsing PDFs. Restart the app after updating the UI process configuration |
| `FINANCE_STORAGE` | Defaults to `local`. Use `s3` to store new PDFs in S3 |
| `FINANCE_S3_ENDPOINT`, `FINANCE_S3_BUCKET` | S3 endpoint and private bucket provisioned by Omni |
| `FINANCE_S3_ACCESS_KEY`, `FINANCE_S3_SECRET_KEY` | Credentials limited to reading and writing objects in the private bucket |
| `FINANCE_S3_REGION`, `FINANCE_S3_ALLOW_HTTP` | Region defaults to `us-east-1`. HTTP requires `FINANCE_S3_ALLOW_HTTP=1` |
| `FINANCE_CALENDAR_ID` | ID of a dedicated calendar owned by the connected account |

Use the Gmail API ID of one labeled email for the first end-to-end check. Without `--message`, the command scans all messages that match both the sender and the label.

```sh
financial-hub --data-dir ~/.local/share/financial-hub sync-gmail --message GMAIL_MESSAGE_ID
financial-hub --data-dir ~/.local/share/financial-hub parse
```

Financial Hub first reads the full text of each VIB email and can convert HTML bodies to text. If it finds a consistent statement date, total amount due, and payment due date, it records or reconciles the statement from the email and saves the Gmail message ID to prevent duplicate processing. It retains the statement fields and source ID. If fields are missing or conflict, it falls back to the attached PDF. Emails that need review and lack a PDF appear in the sync results.

Bank profiles live in `src/banks/mod.rs`. A profile declares the sender and card configuration keys, the ordered inputs (`Body`, `Pdf`), and the parsers for those inputs. Gmail sync matches the exact sender address and selected label. VIB tries the body before the PDF. Other banks can register a different input order and parser. The bank key travels with each saved PDF so later parsing uses the same profile.

The app stores the original encrypted PDF bytes before recording the message and attachment IDs in SQLite. For an inline PDF, the attachment key is `inline:<partId>`. If the metadata write fails, retry the same source with the same storage configuration to reuse the SHA-256 key. PDFs are limited to 5 MiB. Local originals are stored at `<data-dir>/pdf/<sha256>.pdf`, and MinIO objects at `vib/<sha256>.pdf`. The Rust app uses the path-style S3 API directly. Enable S3 once the private bucket is ready. The backend is stored per source, so existing local PDFs remain readable from local storage. [Omni issue #46](https://github.com/tanlocit9/omni/issues/46)

The parser verifies the checksum, decrypts the PDF, and extracts text in memory. Missing fields, passwords that fail to open the PDF, incomplete statement periods, and conflicts appear under **Needs Review**. After correcting the configuration, retry that source. If you need to enter PDF values manually, add a statement or update its due date, then select a target statement for the same card and link the source. Linking preserves the target statement's existing values. Verify the parser with a real VIB PDF.

## Import mapping and dry runs

The source inventory covers `Seed.js`, `Data.js`, `Utils.js`, `Formulas.js`, the card, statement, loan, and payment write flows, `Recommendations*.js`, and `finance/VibStatements.js`. The legacy directory contains seed source files. Verifying the real headers, data, and formulas requires a workbook export. The importer accepts XLSX, the `const SEED_DATA = {...};` file produced by `exportSeedJson()`, equivalent JSON, and the two recommendation journal CSVs. If importing CSVs separately, import Brokers before Broker Recommendations. An XLSX workbook can contain both.

| Sheet | Mapping | Formulas and reconciliation |
| --- | --- | --- |
| Credit Cards | ID, recording date, bank, name, and amounts go into `cards` and `card_snapshots`. The same ID and date share one source key | Credit Limit, Spent, Installment Balance, and Available Limit come from the export. Available Limit can be a manually entered value |
| Loans | Loan ID, Bank, Loan Name, Principal, Term, Pay Day, First Due, Per Period, and Remaining Periods go into `loans` | Total Paid and Last Payment Date are recalculated from direct payments and payments linked through loan statements. XLSX values are reconciled. Remaining Periods retains the exported value |
| Statements | Statement ID, Bank/Card, Cycle/Due Date, Amount Due, and Due Date. Cards resolve by ID or `Bank - Card Name`. Periods with IDs starting with `LOAN_SK_` resolve the Loan ID from the label | Paid Amount, Remaining Due, and Status are recalculated. XLSX amount differences block apply. Status can vary by run date. A blank Cycle stays blank |
| Payments | ID, actual payment date, recording date, statement or loan reference, Amount, Notes, Principal, Interest, Fee, and Remaining Periods After | Type validates the reference. Rust calculations use the amount, dates, and reference |
| Installments | ID, Card, Merchant, Principal, Months, Start Date, Monthly Amount, Paid Months/Amount, Remaining Balance, Statement ID, Notes, Paid Principal/Fee, Status, and Remaining Months | Exported values serve as the baseline. A Statement ID must refer to the same card |
| Brokers | `broker_id` and `broker_name` go into `brokers` | Uses the keys already present in the journal |
| Broker Recommendations | All 18 source columns. Prices in `1000 VND` are converted to whole VND. Supersedes ID references an earlier record | Source metadata retains the original value and unit |
| Dashboard | Derived from the underlying tables | The importer skips the dashboard |

XLSX cached values and formulas are stored separately by zero-based column index in `import_sources.baseline_json`. The importer runs in a transaction with a savepoint per row so the report can include all detected errors. The report includes sheet names, row counts, valid and duplicate rows, missing data, mapping errors, statement due dates and amounts, account totals, and loan reconciliation. For seed files, the row number is the one-based position in the array because the export omitted rows without IDs. Use source IDs with a stable `--origin` for each workbook. A matching key and fingerprint is skipped. Changed data for an existing key requires review.

```sh
umask 077
financial-hub --data-dir ~/.local/share/financial-hub import /path/to/private/Finance.xlsx \
  --origin finance-sheet --dry-run > /path/to/private/finance-dry-run.txt
```

Keep the report in a private directory because it contains amounts and due dates. After reviewing the report for the exact export, rerun the command with `--apply` in place of `--dry-run`. Apply rolls back the entire import when errors or balance discrepancies remain. Loans are imported first so the importer can validate foreign keys for loan statements and payments.

## Google Calendar and write cutover

Enable the Calendar API, create a dedicated test calendar, and set `FINANCE_CALENDAR_ID`. Click **Connect or reconnect Calendar**. To sync manually, run `financial-hub --data-dir ~/.local/share/financial-hub sync-calendar`. Each event gets a stable ID derived from the statement ID. Change the due date in the UI and rerun the job to update the same event. Events start at 09:00 Vietnam time. Pop-up reminders at three days and one day before the due date are added only while those times are still in the future. The next sync removes reminders for fully paid statements.

| Handoff | Evidence to verify before removing Apps Script write access |
| --- | --- |
| Gmail, PDF, and statement import | Confirm the selected email's sender, label, checksum, and statement fields. A retry keeps the same source key and statement period |
| SQLite, manual entry, and payments | Review and apply the final export. Match row counts, totals, balances, and due dates per card. Set the time when Sheets writes stop before taking the cutover snapshot |
| Calendar | On the test calendar, sync repeatedly, change a due date, and fully pay a statement. Verify one stable event ID, both future reminder times, and reminder removal after payment. Reconcile old events before switching and stopping the Apps Script VIB trigger |

The repository provides manual commands. Set up a local scheduler, apply real imports, change write access, and configure Omni at the approved cutover milestones.

## Verification

```sh
cargo fmt --check
cargo check
cargo test
git diff --check
git diff
```

The Rust tests cover Gmail connectivity, VIB email bodies, Gmail HTTP 401 responses, PDF save retries, incorrect passwords, duplicate periods, due date changes, repeated payments, and imports. Verify the statement flow with real VIB emails, including one with statement details in the body. S3 verification also requires the endpoint, bucket, and credentials provisioned for Omni issue #46.
