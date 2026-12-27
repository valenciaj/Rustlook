// SPDX-License-Identifier: GPL-3.0-or-later
use chrono::{DateTime, Utc};
use rustlook_i18n::{tr, trf};
use serde::{Deserialize, Serialize};

/// Security of the connection to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the start (IMAPS 993, SMTPS 465).
    Tls,
    /// STARTTLS over the plaintext port (IMAP 143, submission 587).
    Starttls,
}

impl Security {
    pub fn as_str(self) -> &'static str {
        match self {
            Security::Tls => "tls",
            Security::Starttls => "starttls",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "tls" => Some(Security::Tls),
            "starttls" => Some(Security::Starttls),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
}

impl Default for ServerConfig {
    /// No server: that of the accounts that use JMAP.
    fn default() -> Self {
        Self { host: String::new(), port: 0, security: Security::Tls, username: String::new() }
    }
}

impl ServerConfig {
    pub fn is_empty(&self) -> bool {
        self.host.is_empty()
    }
}

/// What the password of a JMAP account is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JmapLogin {
    #[default]
    Password,
    /// An API token created on the provider's website (Fastmail).
    Token,
}

impl JmapLogin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Token => "token",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Password, Self::Token].into_iter().find(|l| l.as_str() == s)
    }
}

/// JMAP server (RFC 8620): it receives and sends, in place of IMAP and SMTP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JmapServer {
    /// Address of the server (`https://example.com`) or of its session.
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub login: JmapLogin,
}

impl JmapServer {
    /// The most likely one for an email address.
    pub fn suggested(email: &str) -> Self {
        let domain = email.rsplit_once('@').map(|(_, d)| d.trim()).unwrap_or_default();
        let (url, login) = match domain {
            // Fastmail does not accept the password in other programs.
            "fastmail.com" | "fastmail.fm" => {
                ("https://api.fastmail.com/jmap/session".into(), JmapLogin::Token)
            }
            d => (format!("https://{d}"), JmapLogin::Password),
        };
        Self { url, username: email.trim().into(), login }
    }

    /// Address of the session. With only the server, the one every server has.
    pub fn session_url(&self) -> String {
        let url = self.url.trim();
        let url = if url.contains("://") { url.to_string() } else { format!("https://{url}") };
        let (scheme, rest) = url.split_once("://").unwrap_or_default();
        match rest.trim_end_matches('/') {
            host if host.contains('/') => url,
            host => format!("{scheme}://{host}/.well-known/jmap"),
        }
    }

    /// Name of the server, without the port.
    pub fn host(&self) -> String {
        let url = self.session_url();
        let host = url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or_default();
        host.rsplit_once(':').map_or(host, |(h, _)| h).trim_matches(['[', ']']).to_string()
    }

    fn validate(&self) -> crate::Result<()> {
        let host = self.host();
        let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1");
        let url = self.session_url();
        if host.is_empty() || url.contains(char::is_whitespace) || url.contains('@') {
            return Err(crate::Error::Invalid(trf!("invalid {name} server", name = "JMAP")));
        }
        // The password travels with every request.
        if !url.starts_with("https://") && !(local && url.starts_with("http://")) {
            return Err(crate::Error::Invalid(
                tr("the address of the JMAP server must start with https://").into(),
            ));
        }
        if self.login == JmapLogin::Password && self.username.trim().is_empty() {
            return Err(crate::Error::Invalid(trf!("empty {name} username", name = "JMAP")));
        }
        Ok(())
    }
}

/// Provider with OAuth 2.0 sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OAuthProvider {
    Google,
    Microsoft,
}

impl OAuthProvider {
    pub const ALL: [OAuthProvider; 2] = [OAuthProvider::Google, OAuthProvider::Microsoft];

    pub fn as_str(self) -> &'static str {
        match self {
            OAuthProvider::Google => "google",
            OAuthProvider::Microsoft => "microsoft",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }

    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            OAuthProvider::Google => "Google",
            OAuthProvider::Microsoft => "Microsoft",
        }
    }

    /// The provider's IMAP and SMTP servers for `email`.
    pub fn servers(self, email: &str) -> (ServerConfig, ServerConfig) {
        let (imap, smtp) = match self {
            OAuthProvider::Google => ("imap.gmail.com", "smtp.gmail.com"),
            OAuthProvider::Microsoft => ("outlook.office365.com", "smtp.office365.com"),
        };
        let server = |host: &str, port, security| ServerConfig {
            host: host.into(),
            port,
            security,
            username: email.into(),
        };
        (server(imap, 993, Security::Tls), server(smtp, 587, Security::Starttls))
    }
}

/// How an account authenticates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AuthMethod {
    /// Username and password (in the keyring).
    #[default]
    Password,
    /// OAuth 2.0 with XOAUTH2; the refresh token lives in the keyring.
    OAuth { provider: OAuthProvider },
}

impl AuthMethod {
    /// Database representation: `password`, `oauth:google`...
    pub fn to_db(self) -> String {
        match self {
            AuthMethod::Password => "password".into(),
            AuthMethod::OAuth { provider } => format!("oauth:{}", provider.as_str()),
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s.split_once(':') {
            None if s == "password" => Some(AuthMethod::Password),
            Some(("oauth", p)) => {
                OAuthProvider::parse(p).map(|provider| AuthMethod::OAuth { provider })
            }
            _ => None,
        }
    }
}

/// Credential ready to use with IMAP/SMTP.
#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    Password(String),
    /// OAuth 2.0 access token (SASL XOAUTH2 mechanism).
    OAuth2(String),
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Credential::Password(_) => "Password(***)",
            Credential::OAuth2(_) => "OAuth2(***)",
        })
    }
}

/// Mail account. The password is never stored here: it lives in the keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: i64,
    pub display_name: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "ServerConfig::is_empty")]
    pub imap: ServerConfig,
    #[serde(default, skip_serializing_if = "ServerConfig::is_empty")]
    pub smtp: ServerConfig,
    /// Signature added when composing (plain text).
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub auth: AuthMethod,
    /// If given, it is used in place of `imap` and `smtp`, which are empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jmap: Option<JmapServer>,
}

impl Account {
    /// Name of the server the mail comes from.
    pub fn mail_host(&self) -> String {
        self.jmap.as_ref().map_or_else(|| self.imap.host.clone(), JmapServer::host)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAccount {
    pub display_name: String,
    pub email: String,
    #[serde(default)]
    pub imap: ServerConfig,
    #[serde(default)]
    pub smtp: ServerConfig,
    #[serde(default)]
    pub auth: AuthMethod,
    /// See [`Account::jmap`].
    #[serde(default)]
    pub jmap: Option<JmapServer>,
}

/// Special role of a folder (RFC 6154).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderRole {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
}

impl FolderRole {
    pub fn as_str(self) -> &'static str {
        match self {
            FolderRole::Inbox => "inbox",
            FolderRole::Sent => "sent",
            FolderRole::Drafts => "drafts",
            FolderRole::Trash => "trash",
            FolderRole::Junk => "junk",
            FolderRole::Archive => "archive",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "inbox" => FolderRole::Inbox,
            "sent" => FolderRole::Sent,
            "drafts" => FolderRole::Drafts,
            "trash" => FolderRole::Trash,
            "junk" => FolderRole::Junk,
            "archive" => FolderRole::Archive,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: i64,
    pub account_id: i64,
    /// Full path on the server, e.g. `INBOX/Invoices`.
    pub path: String,
    pub name: String,
    pub role: Option<FolderRole>,
    pub unread_count: i64,
    pub total_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub name: Option<String>,
    pub email: String,
}

/// As written in a recipients field: `parse_address_list` reads it back.
impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.name {
            Some(n) if n.contains([',', ';', '<', '>', '"']) => {
                write!(f, "\"{}\" <{}>", n.replace('"', "'"), self.email)
            }
            Some(n) => write!(f, "{n} <{}>", self.email),
            None => f.write_str(&self.email),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
}

/// Message header for lists (without body).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSummary {
    pub id: i64,
    pub folder_id: i64,
    pub uid: u32,
    pub message_id: Option<String>,
    /// Message-ID it replies to, with `<>`.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    /// References header: previous Message-IDs of the conversation, with `<>`.
    #[serde(default)]
    pub references: Vec<String>,
    pub subject: String,
    pub from: Option<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub date: DateTime<Utc>,
    pub flags: Flags,
    pub size: i64,
    pub snippet: String,
    pub has_attachments: bool,
    /// Labels of the message (`Label` ids).
    #[serde(default)]
    pub labels: Vec<i64>,
    /// Snoozed: hidden from its folder until then.
    #[serde(default)]
    pub snoozed_until: Option<DateTime<Utc>>,
    /// When it came back after being snoozed.
    #[serde(default)]
    pub returned_at: Option<DateTime<Utc>>,
}

impl MessageSummary {
    /// Date that gives its place in the list: when it came back, if it was snoozed.
    pub fn listed_at(&self) -> DateTime<Utc> {
        self.returned_at.unwrap_or(self.date)
    }
}

/// Stored attachment (without content).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: i64,
    pub message_id: i64,
    pub filename: Option<String>,
    pub content_type: String,
    pub size: i64,
    /// Content-ID without `<>`, for images embedded in the HTML (`cid:`).
    pub content_id: Option<String>,
    /// The content is only in the S3 storage, not on this computer.
    pub remote: bool,
}

/// File uploaded to the S3 storage to share it with a link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFile {
    pub id: i64,
    /// Path inside the bucket.
    pub key: String,
    pub filename: String,
    pub size: i64,
    /// Last link created.
    pub url: String,
    pub created_at: DateTime<Utc>,
    /// When that link stops working. `None`: it does not expire.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Attachment with content, received or to be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentData {
    pub filename: Option<String>,
    pub content_type: String,
    #[serde(default)]
    pub content_id: Option<String>,
    /// Content as base64 in JSON.
    #[serde(with = "base64_bytes")]
    pub data: Vec<u8>,
}

pub mod base64_bytes {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(v))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD.decode(s).map_err(serde::de::Error::custom)
    }
}

/// Data of a message received from the server, before storing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMessage {
    pub uid: u32,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    /// References header, with `<>`.
    pub references: Vec<String>,
    pub subject: String,
    pub from: Option<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub date: DateTime<Utc>,
    pub flags: Flags,
    pub size: i64,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    /// Full raw message (RFC 5322), if it has been downloaded.
    pub raw: Option<Vec<u8>>,
    pub attachments: Vec<AttachmentData>,
    /// IMAP keywords (labels), without the system flags.
    pub keywords: Vec<String>,
}

/// Message to be sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingMessage {
    pub to: Vec<Address>,
    #[serde(default)]
    pub cc: Vec<Address>,
    #[serde(default)]
    pub bcc: Vec<Address>,
    pub subject: String,
    pub body_text: String,
    /// Message-ID of the message being replied to, with `<>`.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub attachments: Vec<AttachmentData>,
    /// Signing and encryption on send.
    #[serde(default)]
    pub security: SecurityRequest,
    /// Version with formatting; `body_text` is still sent for programs that do not show HTML.
    /// Its embedded images (`cid:`) are the attachments with that `content_id`.
    #[serde(default)]
    pub body_html: Option<String>,
    /// Which of the account's addresses it goes out from; `None` = the main one.
    #[serde(default)]
    pub from: Option<String>,
}

/// Encryption and signing system.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CryptoMethod {
    /// OpenPGP (PGP/MIME, RFC 3156).
    #[default]
    Pgp,
    /// S/MIME (RFC 8551), with X.509 certificates.
    Smime,
}

/// What to do with a message when sending it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityRequest {
    #[serde(default)]
    pub sign: bool,
    #[serde(default)]
    pub encrypt: bool,
    #[serde(default)]
    pub method: CryptoMethod,
}

impl CryptoMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pgp => "pgp",
            Self::Smime => "smime",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pgp" => Some(Self::Pgp),
            "smime" => Some(Self::Smime),
            _ => None,
        }
    }
}

/// Stored OpenPGP key or S/MIME certificate. The secret part, if any, lives in the keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CryptoKey {
    pub id: i64,
    pub method: CryptoMethod,
    /// Fingerprint in hexadecimal (OpenPGP) or SHA-256 of the certificate (S/MIME).
    pub fingerprint: String,
    /// Display name (key user or certificate subject).
    pub label: String,
    pub emails: Vec<String>,
    /// Public key in ASCII armor or certificate in PEM.
    pub public: String,
    /// It is ours: we have the secret part.
    pub has_secret: bool,
    /// Expiry (RFC 3339), if any.
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// Messages the junk mail filter has learned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpamTotals {
    pub spam: u32,
    pub ham: u32,
}

/// Signature status of a received message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SignatureStatus {
    /// Valid signature from a trusted key or certificate.
    Good { signer: String, fingerprint: String },
    /// The signature matches the text but we do not have the key, or the certificate does not
    /// come from a recognised authority.
    Unknown,
    /// The message was altered after signing or the signature cannot be read.
    Bad { reason: String },
}

/// How a received message was protected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protection {
    pub method: CryptoMethod,
    pub encrypted: bool,
    /// `None` if it was not signed.
    #[serde(default)]
    pub signature: Option<SignatureStatus>,
    /// Could not be decrypted (missing key, wrong passphrase...).
    #[serde(default)]
    pub error: Option<String>,
}

/// Protected message already opened (decrypted and with its signature checked).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedMessage {
    pub protection: Protection,
    pub text: Option<String>,
    pub html: Option<String>,
    #[serde(default)]
    pub attachments: Vec<AttachmentData>,
}

/// Encryption and signing of an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountCrypto {
    pub account_id: i64,
    #[serde(default)]
    pub method: CryptoMethod,
    #[serde(default)]
    pub pgp_key_id: Option<i64>,
    #[serde(default)]
    pub smime_key_id: Option<i64>,
    #[serde(default)]
    pub sign_by_default: bool,
    #[serde(default)]
    pub encrypt_by_default: bool,
}

impl SecurityRequest {
    pub fn is_plain(&self) -> bool {
        !self.sign && !self.encrypt
    }
}

impl OutgoingMessage {
    pub fn validate(&self) -> crate::Result<()> {
        if self.to.is_empty() && self.cc.is_empty() && self.bcc.is_empty() {
            return Err(crate::Error::Invalid(tr("at least one recipient is needed").into()));
        }
        Ok(())
    }
}

/// Splits a recipients field at its commas and semicolons, except those inside a quoted name
/// (`"Pérez, Ana" <ana@example.com>`).
fn split_addresses(input: &str) -> Vec<&str> {
    let (mut out, mut start, mut quoted) = (Vec::new(), 0, false);
    for (i, c) in input.char_indices() {
        match c {
            '"' if quoted => quoted = false,
            '"' => quoted = input[start..i].trim().is_empty(),
            ',' | ';' if !quoted => {
                out.push(&input[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&input[start..]);
    out
}

/// Turns "Name <a@b.c>, other@d.e" into addresses. Ignores empty entries.
pub fn parse_address_list(input: &str) -> crate::Result<Vec<Address>> {
    let mut out = Vec::new();
    for part in split_addresses(input).into_iter().map(str::trim).filter(|s| !s.is_empty()) {
        let (name, email) = match (part.rfind('<'), part.ends_with('>')) {
            (Some(i), true) => {
                let name = part[..i].trim().trim_matches('"').trim();
                (
                    Some(name.to_string()).filter(|n| !n.is_empty()),
                    part[i + 1..part.len() - 1].trim(),
                )
            }
            _ => (None, part),
        };
        let valid = email.split_once('@').is_some_and(|(u, d)| !u.is_empty() && d.contains('.'))
            && !email.contains(char::is_whitespace);
        if !valid {
            return Err(crate::Error::Invalid(trf!("invalid address: {part}", part = part)));
        }
        out.push(Address { name, email: email.to_string() });
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageBody {
    pub text: Option<String>,
    pub html: Option<String>,
}

impl NewAccount {
    /// Basic checks before saving the account.
    pub fn validate(&self) -> crate::Result<()> {
        let invalid = |m: &str| Err(crate::Error::Invalid(m.into()));
        let email = self.email.trim();
        match email.split_once('@') {
            Some((user, domain)) if !user.is_empty() && domain.contains('.') => {}
            _ => return invalid(tr("invalid email")),
        }
        if let Some(jmap) = &self.jmap {
            if self.auth != AuthMethod::Password {
                return invalid(tr("JMAP accounts use a password or a token"));
            }
            return jmap.validate();
        }
        for (name, s) in [("IMAP", &self.imap), ("SMTP", &self.smtp)] {
            if s.host.trim().is_empty() || s.host.contains(char::is_whitespace) {
                return invalid(&trf!("invalid {name} server", name = name));
            }
            if s.port == 0 {
                return invalid(&trf!("invalid {name} port", name = name));
            }
            if s.username.trim().is_empty() {
                return invalid(&trf!("empty {name} username", name = name));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acc() -> NewAccount {
        let s = ServerConfig {
            host: "mail.example.com".into(),
            port: 993,
            security: Security::Tls,
            username: "ana".into(),
        };
        NewAccount {
            auth: Default::default(),
            display_name: "Ana".into(),
            email: "ana@example.com".into(),
            imap: s.clone(),
            smtp: s,
            jmap: None,
        }
    }

    #[test]
    fn jmap_servers() {
        let jmap = |url: &str| JmapServer {
            url: url.into(),
            username: "ana".into(),
            login: JmapLogin::Password,
        };
        assert_eq!(jmap("example.com").session_url(), "https://example.com/.well-known/jmap");
        assert_eq!(jmap("https://a.org:8443/").host(), "a.org");
        let session = "https://api.example.com/jmap/session";
        assert_eq!(jmap(session).session_url(), session);

        assert_eq!(JmapServer::suggested("ana@example.com").url, "https://example.com");
        assert_eq!(JmapServer::suggested("ana@fastmail.com").login, JmapLogin::Token);

        let account = |j: JmapServer| NewAccount {
            imap: Default::default(),
            smtp: Default::default(),
            jmap: Some(j),
            ..acc()
        };
        for ok in ["example.com", session, "http://localhost:8080", "http://127.0.0.1:1/x"] {
            assert!(account(jmap(ok)).validate().is_ok(), "{ok}");
        }
        for bad in ["", "http://example.com", "https://a b", "https://u:p@example.com"] {
            assert!(account(jmap(bad)).validate().is_err(), "{bad}");
        }
        let nobody = JmapServer { username: String::new(), ..jmap("example.com") };
        assert!(account(nobody.clone()).validate().is_err());
        assert!(account(JmapServer { login: JmapLogin::Token, ..nobody }).validate().is_ok());
        let oauth = AuthMethod::OAuth { provider: OAuthProvider::Google };
        assert!(NewAccount { auth: oauth, ..account(jmap("a.org")) }.validate().is_err());
    }

    #[test]
    fn address_lists() {
        let l = parse_address_list("Ana Pérez <ana@example.com>; bea@example.org, ").unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name.as_deref(), Some("Ana Pérez"));
        assert_eq!(l[1].email, "bea@example.org");
        assert!(parse_address_list("no es correo").is_err());
        assert!(parse_address_list("").unwrap().is_empty());

        // Names with commas, as many company directories write them.
        let text = "\"Pérez, Ana\" <ana@example.com>, Bea <bea@example.org>";
        let l = parse_address_list(text).unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name.as_deref(), Some("Pérez, Ana"));
        assert_eq!(crate::reply::join_addresses(&l), text);
    }

    #[test]
    fn validate_ok_and_errors() {
        assert!(acc().validate().is_ok());
        assert!(NewAccount { email: "ana".into(), ..acc() }.validate().is_err());
        let mut a = acc();
        a.smtp.port = 0;
        assert!(a.validate().is_err());
        let mut a = acc();
        a.imap.host = " ".into();
        assert!(a.validate().is_err());
    }
}

/// Reusable message template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    pub id: i64,
    pub name: String,
    pub subject: String,
    pub body: String,
}

/// Message field a rule looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleField {
    From,
    To,
    Subject,
}

/// What a rule does with the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleAction {
    /// Move to `target_folder_id` (in the same account).
    Move,
    MarkRead,
    Flag,
    /// To the Trash.
    Delete,
    /// Apply the label `label_id`.
    Label,
}

impl RuleField {
    pub fn as_str(self) -> &'static str {
        match self {
            RuleField::From => "from",
            RuleField::To => "to",
            RuleField::Subject => "subject",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "from" => RuleField::From,
            "to" => RuleField::To,
            "subject" => RuleField::Subject,
            _ => return None,
        })
    }
}

impl RuleAction {
    pub fn as_str(self) -> &'static str {
        match self {
            RuleAction::Move => "move",
            RuleAction::MarkRead => "mark_read",
            RuleAction::Flag => "flag",
            RuleAction::Delete => "delete",
            RuleAction::Label => "label",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "move" => RuleAction::Move,
            "mark_read" => RuleAction::MarkRead,
            "flag" => RuleAction::Flag,
            "delete" => RuleAction::Delete,
            "label" => RuleAction::Label,
            _ => return None,
        })
    }
}

/// Rule for new mail in the inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewRule {
    pub name: String,
    /// `None`: all accounts (not valid for moving).
    #[serde(default)]
    pub account_id: Option<i64>,
    pub field: RuleField,
    /// Text the field must contain (case-insensitive).
    pub contains: String,
    pub action: RuleAction,
    #[serde(default)]
    pub target_folder_id: Option<i64>,
    /// Label applied by the `label` action.
    #[serde(default)]
    pub label_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: i64,
    #[serde(flatten)]
    pub rule: NewRule,
    pub enabled: bool,
}

impl NewRule {
    pub fn validate(&self) -> Result<(), crate::Error> {
        let invalid = |m: &str| Err(crate::Error::Invalid(m.into()));
        if self.name.trim().is_empty() {
            return invalid("la regla necesita un nombre");
        }
        if self.contains.trim().is_empty() {
            return invalid("indica el texto que debe contener");
        }
        if self.action == RuleAction::Move
            && (self.target_folder_id.is_none() || self.account_id.is_none())
        {
            return invalid("para mover, elige una cuenta y una carpeta");
        }
        if self.action == RuleAction::Label && self.label_id.is_none() {
            return invalid("elige la etiqueta que se pone");
        }
        Ok(())
    }

    /// Does it match this message?
    pub fn matches(&self, m: &NewMessage) -> bool {
        let needle = self.contains.trim().to_lowercase();
        let addr = |a: &Address| {
            format!("{} {}", a.name.as_deref().unwrap_or_default(), a.email).to_lowercase()
        };
        match self.field {
            RuleField::Subject => m.subject.to_lowercase().contains(&needle),
            RuleField::From => m.from.as_ref().is_some_and(|a| addr(a).contains(&needle)),
            RuleField::To => m.to.iter().chain(&m.cc).any(|a| addr(a).contains(&needle)),
        }
    }
}

/// An account's auto-reply (e.g. holidays).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoReply {
    pub enabled: bool,
    /// Empty: "Re: <original subject>".
    #[serde(default)]
    pub subject: String,
    pub body: String,
    /// Last day on which replies are sent (inclusive). `None`: no end.
    #[serde(default)]
    pub until: Option<chrono::NaiveDate>,
}

#[cfg(test)]
mod auth_tests {
    use super::*;

    #[test]
    fn auth_db_roundtrip() {
        for a in [
            AuthMethod::Password,
            AuthMethod::OAuth { provider: OAuthProvider::Google },
            AuthMethod::OAuth { provider: OAuthProvider::Microsoft },
        ] {
            assert_eq!(AuthMethod::from_db(&a.to_db()), Some(a));
        }
        assert_eq!(AuthMethod::from_db("oauth:yahoo"), None);
        assert_eq!(AuthMethod::from_db("x"), None);
        let json =
            serde_json::to_value(AuthMethod::OAuth { provider: OAuthProvider::Google }).unwrap();
        assert_eq!(json, serde_json::json!({"type": "oauth", "provider": "google"}));
    }

    #[test]
    fn provider_servers_and_secret_debug() {
        let (imap, smtp) = OAuthProvider::Microsoft.servers("ana@empresa.es");
        assert_eq!((imap.host.as_str(), imap.port), ("outlook.office365.com", 993));
        assert_eq!((smtp.port, smtp.security), (587, Security::Starttls));
        assert_eq!(smtp.username, "ana@empresa.es");
        assert_eq!(format!("{:?}", Credential::OAuth2("t".into())), "OAuth2(***)");
    }
}
