CREATE TABLE cards (
    id TEXT PRIMARY KEY,
    bank TEXT NOT NULL,
    name TEXT NOT NULL
);
CREATE TABLE card_snapshots (
    source_id TEXT PRIMARY KEY,
    card_id TEXT NOT NULL REFERENCES cards(id),
    recorded_date TEXT NOT NULL,
    credit_limit INTEGER, spent INTEGER, installment_balance INTEGER, available_limit INTEGER
);
CREATE TABLE statements (
    id TEXT PRIMARY KEY,
    card_id TEXT REFERENCES cards(id),
    loan_id TEXT REFERENCES loans(id),
    statement_date TEXT,
    due_date TEXT NOT NULL,
    total INTEGER NOT NULL CHECK (total >= 0),
    minimum INTEGER CHECK (minimum BETWEEN 0 AND total),
    source_type TEXT NOT NULL CHECK (source_type IN ('manual', 'gmail', 'legacy')),
    reminder_state TEXT NOT NULL DEFAULT 'pending',
    UNIQUE(card_id, statement_date),
    CHECK((card_id IS NULL) <> (loan_id IS NULL)),
    CHECK(statement_date IS NULL OR statement_date <= due_date)
);
CREATE TABLE loans (
    id TEXT PRIMARY KEY,
    bank TEXT NOT NULL,
    name TEXT NOT NULL,
    principal INTEGER NOT NULL,
    term INTEGER,
    pay_day INTEGER,
    first_due TEXT,
    per_period INTEGER,
    remaining_periods INTEGER
);
CREATE TABLE payments (
    id TEXT PRIMARY KEY,
    statement_id TEXT REFERENCES statements(id),
    loan_id TEXT REFERENCES loans(id),
    paid_date TEXT,
    recorded_date TEXT NOT NULL,
    amount INTEGER NOT NULL CHECK (amount > 0),
    notes TEXT NOT NULL DEFAULT '',
    principal INTEGER, interest INTEGER, fee INTEGER, remaining_periods INTEGER,
    CHECK((statement_id IS NULL) <> (loan_id IS NULL))
);
CREATE VIEW statement_balances AS
SELECT s.*, COALESCE(p.paid, 0) AS paid, MAX(0, s.total - COALESCE(p.paid, 0)) AS remaining,
    CASE WHEN COALESCE(p.paid, 0) >= s.total THEN 'paid'
         WHEN COALESCE(p.paid, 0) > 0 THEN 'partial' ELSE 'unpaid' END AS payment_status
FROM statements s
LEFT JOIN (SELECT statement_id, SUM(amount) AS paid FROM payments GROUP BY statement_id) p
ON p.statement_id = s.id;
CREATE TABLE installments (
    id TEXT PRIMARY KEY, card_id TEXT NOT NULL REFERENCES cards(id),
    statement_id TEXT REFERENCES statements(id), merchant TEXT NOT NULL,
    principal INTEGER NOT NULL, months INTEGER NOT NULL, start_date TEXT,
    monthly_amount INTEGER, paid_months INTEGER, paid_amount INTEGER,
    remaining_balance INTEGER, notes TEXT, paid_principal INTEGER, paid_fee INTEGER,
    status TEXT, remaining_months INTEGER
);
CREATE TABLE brokers (id TEXT PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE recommendations (
    id TEXT PRIMARY KEY, broker_id TEXT NOT NULL REFERENCES brokers(id),
    published_at TEXT, recorded_at TEXT NOT NULL,
    symbol TEXT NOT NULL, market TEXT NOT NULL, action TEXT NOT NULL,
    price_unit TEXT NOT NULL, entry_min INTEGER, entry_max INTEGER, target_min INTEGER, target_max INTEGER,
    stop_loss_min INTEGER, stop_loss_max INTEGER, original_content TEXT, source TEXT,
    supersedes_id TEXT REFERENCES recommendations(id) DEFERRABLE INITIALLY DEFERRED, submission_id TEXT
);
CREATE TABLE import_sources (
    origin TEXT NOT NULL, sheet TEXT NOT NULL, source_id TEXT NOT NULL,
    row_number INTEGER NOT NULL, fingerprint TEXT NOT NULL, baseline_json TEXT NOT NULL,
    PRIMARY KEY (origin, sheet, source_id)
);
CREATE TABLE pdf_sources (
    id INTEGER PRIMARY KEY,
    message_id TEXT NOT NULL,
    attachment_id TEXT NOT NULL,
    object_key TEXT NOT NULL,
    storage TEXT NOT NULL CHECK(storage IN ('local','s3')),
    card_id TEXT NOT NULL REFERENCES cards(id),
    status TEXT NOT NULL DEFAULT 'stored' CHECK(status IN ('stored','review','parsed')),
    review_reason TEXT,
    statement_id TEXT REFERENCES statements(id),
    UNIQUE(message_id, attachment_id)
);
CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
CREATE TABLE statement_tags (
    statement_id TEXT NOT NULL REFERENCES statements(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY(statement_id, tag_id)
);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE calendar_links (
    statement_id TEXT NOT NULL REFERENCES statements(id),
    calendar_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    PRIMARY KEY(statement_id, calendar_id)
);
