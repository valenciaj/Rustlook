// SPDX-License-Identifier: GPL-3.0-or-later
//! OpenPGP keys and S/MIME certificates, and their use in each account.

use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::{AccountCrypto, CryptoKey, CryptoMethod};
use rustlook_i18n::tr;

/// Data of a key to store it.
#[derive(Debug, Clone, Default)]
pub struct NewCryptoKey {
    pub method: CryptoMethod,
    pub fingerprint: String,
    pub label: String,
    pub emails: Vec<String>,
    pub public: String,
    pub has_secret: bool,
    pub expires_at: Option<String>,
}

const COLS: &str = "id, method, fingerprint, label, public, has_secret, expires_at";

fn method(s: String) -> rusqlite::Result<CryptoMethod> {
    CryptoMethod::parse(&s).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, s.into())
    })
}

impl Store {
    fn row_to_key(&self, r: &Row) -> rusqlite::Result<CryptoKey> {
        Ok(CryptoKey {
            id: r.get(0)?,
            method: method(r.get(1)?)?,
            fingerprint: r.get(2)?,
            label: r.get(3)?,
            emails: Vec::new(),
            public: r.get(4)?,
            has_secret: r.get(5)?,
            expires_at: r.get(6)?,
        })
    }

    fn with_emails(&self, mut k: CryptoKey) -> Result<CryptoKey> {
        let mut st = self
            .conn
            .prepare("SELECT email FROM crypto_key_emails WHERE key_id = ?1 ORDER BY email")?;
        k.emails = st.query_map([k.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(k)
    }

    /// Stores a key. If it was already there (same fingerprint), updates the public part and the
    /// addresses; it never loses the own-key mark.
    pub fn add_crypto_key(&self, k: &NewCryptoKey) -> Result<CryptoKey> {
        if k.fingerprint.trim().is_empty() || k.public.trim().is_empty() {
            return Err(Error::Invalid(tr("empty key").into()));
        }
        self.conn.execute(
            "INSERT INTO crypto_keys (method, fingerprint, label, public, has_secret, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (method, fingerprint) DO UPDATE SET
                 label = excluded.label, public = excluded.public,
                 has_secret = MAX(has_secret, excluded.has_secret),
                 expires_at = excluded.expires_at",
            params![
                k.method.as_str(),
                k.fingerprint,
                k.label,
                k.public,
                k.has_secret,
                k.expires_at
            ],
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM crypto_keys WHERE method = ?1 AND fingerprint = ?2",
            params![k.method.as_str(), k.fingerprint],
            |r| r.get(0),
        )?;
        self.conn.execute("DELETE FROM crypto_key_emails WHERE key_id = ?1", [id])?;
        for e in &k.emails {
            let e = e.trim().to_lowercase();
            if !e.is_empty() {
                self.conn.execute(
                    "INSERT OR IGNORE INTO crypto_key_emails (key_id, email) VALUES (?1, ?2)",
                    params![id, e],
                )?;
            }
        }
        self.crypto_key(id)
    }

    pub fn crypto_key(&self, id: i64) -> Result<CryptoKey> {
        let k = self
            .conn
            .query_row(&format!("SELECT {COLS} FROM crypto_keys WHERE id = ?1"), [id], |r| {
                self.row_to_key(r)
            })
            .optional()?
            .ok_or(Error::NotFound)?;
        self.with_emails(k)
    }

    /// All the keys: own ones first.
    pub fn crypto_keys(&self) -> Result<Vec<CryptoKey>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {COLS} FROM crypto_keys ORDER BY has_secret DESC, label COLLATE NOCASE, id"
        ))?;
        let keys: Vec<CryptoKey> =
            st.query_map([], |r| self.row_to_key(r))?.collect::<rusqlite::Result<_>>()?;
        keys.into_iter().map(|k| self.with_emails(k)).collect()
    }

    /// Keys of an address for a system, excluding expired ones. Own ones first.
    pub fn crypto_keys_for(&self, method: CryptoMethod, email: &str) -> Result<Vec<CryptoKey>> {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut st = self.conn.prepare(&format!(
            "SELECT {} FROM crypto_keys k JOIN crypto_key_emails e ON e.key_id = k.id
             WHERE k.method = ?1 AND e.email = ?2 AND (k.expires_at IS NULL OR k.expires_at > ?3)
             ORDER BY k.has_secret DESC, k.id DESC",
            COLS.split(", ").map(|c| format!("k.{c}")).collect::<Vec<_>>().join(", ")
        ))?;
        let keys: Vec<CryptoKey> = st
            .query_map(params![method.as_str(), email.trim().to_lowercase(), now], |r| {
                self.row_to_key(r)
            })?
            .collect::<rusqlite::Result<_>>()?;
        keys.into_iter().map(|k| self.with_emails(k)).collect()
    }

    pub fn delete_crypto_key(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM crypto_keys WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Encryption settings of an account (defaults if never touched).
    pub fn account_crypto(&self, account_id: i64) -> Result<AccountCrypto> {
        let c = self
            .conn
            .query_row(
                "SELECT method, pgp_key_id, smime_key_id, sign_by_default, encrypt_by_default
                 FROM account_crypto WHERE account_id = ?1",
                [account_id],
                |r| {
                    Ok(AccountCrypto {
                        account_id,
                        method: method(r.get(0)?)?,
                        pgp_key_id: r.get(1)?,
                        smime_key_id: r.get(2)?,
                        sign_by_default: r.get(3)?,
                        encrypt_by_default: r.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(c.unwrap_or(AccountCrypto { account_id, ..Default::default() }))
    }

    pub fn set_account_crypto(&self, c: &AccountCrypto) -> Result<()> {
        for id in [c.pgp_key_id, c.smime_key_id].into_iter().flatten() {
            if !self.crypto_key(id)?.has_secret {
                return Err(Error::Invalid(tr("the account's key must be one of your own").into()));
            }
        }
        self.conn.execute(
            "INSERT INTO account_crypto
                 (account_id, method, pgp_key_id, smime_key_id, sign_by_default, encrypt_by_default)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (account_id) DO UPDATE SET
                 method = excluded.method, pgp_key_id = excluded.pgp_key_id,
                 smime_key_id = excluded.smime_key_id, sign_by_default = excluded.sign_by_default,
                 encrypt_by_default = excluded.encrypt_by_default",
            params![
                c.account_id,
                c.method.as_str(),
                c.pgp_key_id,
                c.smime_key_id,
                c.sign_by_default,
                c.encrypt_by_default
            ],
        )?;
        Ok(())
    }
}
