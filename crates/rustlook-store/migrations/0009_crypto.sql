-- Claves OpenPGP y certificados S/MIME: propios (con parte secreta en el llavero)
-- y de contactos (solo la parte pública).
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

-- Clave de cada cuenta y qué hacer por defecto al redactar.
CREATE TABLE account_crypto (
    account_id         INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    method             TEXT NOT NULL DEFAULT 'pgp' CHECK (method IN ('pgp', 'smime')),
    pgp_key_id         INTEGER REFERENCES crypto_keys(id) ON DELETE SET NULL,
    smime_key_id       INTEGER REFERENCES crypto_keys(id) ON DELETE SET NULL,
    sign_by_default    INTEGER NOT NULL DEFAULT 0,
    encrypt_by_default INTEGER NOT NULL DEFAULT 0
);
