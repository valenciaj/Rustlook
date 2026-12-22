-- OpenPGP keys and S/MIME certificates: own ones (with the secret part in the keyring)
-- and contacts' (public part only).
CREATE TABLE crypto_keys (
    id          INTEGER PRIMARY KEY,
    method      TEXT NOT NULL CHECK (method IN ('pgp', 'smime')),
    fingerprint TEXT NOT NULL,
    label       TEXT NOT NULL,
    public      TEXT NOT NULL,
    has_secret  INTEGER NOT NULL DEFAULT 0,
    expires_at  TEXT,
    UNIQUE (method, fingerprint)
);

CREATE TABLE crypto_key_emails (
    key_id INTEGER NOT NULL REFERENCES crypto_keys(id) ON DELETE CASCADE,
    email  TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY (key_id, email)
);
CREATE INDEX crypto_key_emails_email ON crypto_key_emails(email);

-- Each account's key and what to do by default when composing.
CREATE TABLE account_crypto (
    account_id         INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    method             TEXT NOT NULL DEFAULT 'pgp' CHECK (method IN ('pgp', 'smime')),
    pgp_key_id         INTEGER REFERENCES crypto_keys(id) ON DELETE SET NULL,
    smime_key_id       INTEGER REFERENCES crypto_keys(id) ON DELETE SET NULL,
    sign_by_default    INTEGER NOT NULL DEFAULT 0,
    encrypt_by_default INTEGER NOT NULL DEFAULT 0
);
