-- Per-account authentication type: 'password' or 'oauth:<provider>'.
ALTER TABLE accounts ADD COLUMN auth TEXT NOT NULL DEFAULT 'password';
