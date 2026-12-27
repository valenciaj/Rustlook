-- SPDX-License-Identifier: GPL-3.0-or-later
-- Webhooks: addresses that are told when something happens.

CREATE TABLE webhooks (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL,
    url          TEXT NOT NULL,
    -- Key to sign what is sent.
    secret       TEXT NOT NULL,
    enabled      INTEGER NOT NULL DEFAULT 1,
    -- JSON list of names.
    events       TEXT NOT NULL,
    -- 0: only those of webhook_accounts and webhook_dav_accounts. It is not enough for those to
    -- be empty: deleting the last account must not open the webhook to all the others.
    all_accounts INTEGER NOT NULL DEFAULT 1,
    detail       TEXT NOT NULL CHECK (detail IN ('minimal', 'summary', 'full')),
    -- Last attempt to send something.
    last_at      TEXT,
    last_event   TEXT,
    last_ok      INTEGER,
    last_status  INTEGER,
    last_error   TEXT
);

CREATE TABLE webhook_accounts (
    webhook_id INTEGER NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    PRIMARY KEY (webhook_id, account_id)
) WITHOUT ROWID;

CREATE TABLE webhook_dav_accounts (
    webhook_id     INTEGER NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    dav_account_id INTEGER NOT NULL REFERENCES dav_accounts(id) ON DELETE CASCADE,
    PRIMARY KEY (webhook_id, dav_account_id)
) WITHOUT ROWID;

-- API tokens that created or changed each webhook: revoking any of them stops it.
CREATE TABLE webhook_tokens (
    webhook_id INTEGER NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    token_id   INTEGER NOT NULL REFERENCES api_tokens(id) ON DELETE CASCADE,
    PRIMARY KEY (webhook_id, token_id)
) WITHOUT ROWID;

-- Waiting to be sent. Each row is deleted once it arrives.
CREATE TABLE webhook_deliveries (
    id         INTEGER PRIMARY KEY,
    webhook_id INTEGER NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    -- The same in every attempt, so that the receiver can discard repeated ones.
    message_id TEXT NOT NULL,
    event      TEXT NOT NULL,
    payload    TEXT NOT NULL,
    created_at TEXT NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    next_at    TEXT NOT NULL
);
CREATE INDEX webhook_deliveries_due ON webhook_deliveries (webhook_id, next_at);
