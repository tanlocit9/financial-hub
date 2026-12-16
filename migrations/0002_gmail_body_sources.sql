CREATE TABLE gmail_body_sources (
    message_id TEXT PRIMARY KEY,
    statement_id TEXT NOT NULL REFERENCES statements(id)
);
