// SPDX-License-Identifier: GPL-3.0-or-later
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Seguridad de la conexión con el servidor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS desde el inicio (IMAPS 993, SMTPS 465).
    Tls,
    /// STARTTLS sobre el puerto en claro (IMAP 143, submission 587).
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

/// Proveedor con inicio de sesión OAuth 2.0.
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

    /// Nombre para mostrar.
    pub fn label(self) -> &'static str {
        match self {
            OAuthProvider::Google => "Google",
            OAuthProvider::Microsoft => "Microsoft",
        }
    }

    /// Servidores IMAP y SMTP del proveedor para `email`.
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

/// Cómo se autentica una cuenta.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AuthMethod {
    /// Usuario y contraseña (en el llavero).
    #[default]
    Password,
    /// OAuth 2.0 con XOAUTH2; el token de refresco vive en el llavero.
    OAuth { provider: OAuthProvider },
}

impl AuthMethod {
    /// Representación en la base de datos: `password`, `oauth:google`...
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

/// Credencial lista para usar en IMAP/SMTP.
#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    Password(String),
    /// Token de acceso OAuth 2.0 (mecanismo SASL XOAUTH2).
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

/// Cuenta de correo. La contraseña nunca se guarda aquí: vive en el llavero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: i64,
    pub display_name: String,
    pub email: String,
    pub imap: ServerConfig,
    pub smtp: ServerConfig,
    /// Firma que se añade al redactar (texto plano).
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub auth: AuthMethod,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAccount {
    pub display_name: String,
    pub email: String,
    pub imap: ServerConfig,
    pub smtp: ServerConfig,
    #[serde(default)]
    pub auth: AuthMethod,
}

/// Rol especial de una carpeta (RFC 6154).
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
    /// Ruta completa en el servidor, p. ej. `INBOX/Facturas`.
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
}

/// Cabecera de mensaje para listas (sin cuerpo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSummary {
    pub id: i64,
    pub folder_id: i64,
    pub uid: u32,
    pub message_id: Option<String>,
    /// Message-ID al que responde, con `<>`.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    /// Cabecera References: Message-ID anteriores de la conversación, con `<>`.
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
    /// Etiquetas del mensaje (id de `Label`).
    #[serde(default)]
    pub labels: Vec<i64>,
}

/// Adjunto guardado (sin contenido).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: i64,
    pub message_id: i64,
    pub filename: Option<String>,
    pub content_type: String,
    pub size: i64,
    /// Content-ID sin `<>`, para imágenes incrustadas en el HTML (`cid:`).
    pub content_id: Option<String>,
}

/// Adjunto con contenido, recibido o por enviar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentData {
    pub filename: Option<String>,
    pub content_type: String,
    #[serde(default)]
    pub content_id: Option<String>,
    /// Contenido en base64 en JSON.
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

/// Datos de un mensaje recibido del servidor, antes de guardarlo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMessage {
    pub uid: u32,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    /// Cabecera References, con `<>`.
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
    /// Mensaje completo en bruto (RFC 5322), si se ha descargado.
    pub raw: Option<Vec<u8>>,
    pub attachments: Vec<AttachmentData>,
    /// Palabras clave IMAP (etiquetas), sin las flags del sistema.
    pub keywords: Vec<String>,
}

/// Mensaje que se va a enviar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingMessage {
    pub to: Vec<Address>,
    #[serde(default)]
    pub cc: Vec<Address>,
    #[serde(default)]
    pub bcc: Vec<Address>,
    pub subject: String,
    pub body_text: String,
    /// Message-ID del mensaje al que se responde, con `<>`.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub attachments: Vec<AttachmentData>,
    /// Firma y cifrado al enviar.
    #[serde(default)]
    pub security: SecurityRequest,
}

/// Sistema de cifrado y firma.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CryptoMethod {
    /// OpenPGP (PGP/MIME, RFC 3156).
    #[default]
    Pgp,
    /// S/MIME (RFC 8551), con certificados X.509.
    Smime,
}

/// Qué hacer con un mensaje al enviarlo.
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

/// Clave OpenPGP o certificado S/MIME guardado. La parte secreta, si la hay,
/// vive en el llavero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CryptoKey {
    pub id: i64,
    pub method: CryptoMethod,
    /// Huella en hexadecimal (OpenPGP) o SHA-256 del certificado (S/MIME).
    pub fingerprint: String,
    /// Nombre para mostrar (usuario de la clave o sujeto del certificado).
    pub label: String,
    pub emails: Vec<String>,
    /// Clave pública en armadura ASCII o certificado en PEM.
    pub public: String,
    /// Es nuestra: tenemos la parte secreta.
    pub has_secret: bool,
    /// Caducidad (RFC 3339), si la tiene.
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// Mensajes que ha aprendido el filtro de correo no deseado.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpamTotals {
    pub spam: u32,
    pub ham: u32,
}

/// Estado de la firma de un mensaje recibido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SignatureStatus {
    /// Firma válida de una clave o certificado de confianza.
    Good { signer: String, fingerprint: String },
    /// La firma cuadra con el texto pero no tenemos la clave o el certificado
    /// no es de una autoridad reconocida.
    Unknown,
    /// Se ha alterado el mensaje después de firmarlo o la firma no se puede leer.
    Bad { reason: String },
}

/// Cómo venía protegido un mensaje recibido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protection {
    pub method: CryptoMethod,
    pub encrypted: bool,
    /// `None` si no venía firmado.
    #[serde(default)]
    pub signature: Option<SignatureStatus>,
    /// No se pudo descifrar (falta la clave, frase incorrecta...).
    #[serde(default)]
    pub error: Option<String>,
}

/// Mensaje protegido ya abierto (descifrado y con la firma comprobada).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedMessage {
    pub protection: Protection,
    pub text: Option<String>,
    pub html: Option<String>,
    #[serde(default)]
    pub attachments: Vec<AttachmentData>,
}

/// Cifrado y firma de una cuenta.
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
            return Err(crate::Error::Invalid("falta al menos un destinatario".into()));
        }
        Ok(())
    }
}

/// Convierte "Nombre <a@b.c>, otro@d.e" en direcciones. Ignora entradas vacías.
pub fn parse_address_list(input: &str) -> crate::Result<Vec<Address>> {
    let mut out = Vec::new();
    for part in input.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()) {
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
            return Err(crate::Error::Invalid(format!("dirección no válida: {part}")));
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
    /// Comprobaciones básicas antes de guardar la cuenta.
    pub fn validate(&self) -> crate::Result<()> {
        let invalid = |m: &str| Err(crate::Error::Invalid(m.into()));
        let email = self.email.trim();
        match email.split_once('@') {
            Some((user, domain)) if !user.is_empty() && domain.contains('.') => {}
            _ => return invalid("email no válido"),
        }
        for (name, s) in [("IMAP", &self.imap), ("SMTP", &self.smtp)] {
            if s.host.trim().is_empty() || s.host.contains(char::is_whitespace) {
                return invalid(&format!("servidor {name} no válido"));
            }
            if s.port == 0 {
                return invalid(&format!("puerto {name} no válido"));
            }
            if s.username.trim().is_empty() {
                return invalid(&format!("usuario {name} vacío"));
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
        }
    }

    #[test]
    fn address_lists() {
        let l = parse_address_list("Ana Pérez <ana@example.com>; bea@example.org, ").unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name.as_deref(), Some("Ana Pérez"));
        assert_eq!(l[1].email, "bea@example.org");
        assert!(parse_address_list("no es correo").is_err());
        assert!(parse_address_list("").unwrap().is_empty());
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

/// Plantilla de mensaje reutilizable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    pub id: i64,
    pub name: String,
    pub subject: String,
    pub body: String,
}

/// Campo del mensaje que mira una regla.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleField {
    From,
    To,
    Subject,
}

/// Qué hace una regla con el mensaje.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleAction {
    /// Mover a `target_folder_id` (de la misma cuenta).
    Move,
    MarkRead,
    Flag,
    /// A la Papelera.
    Delete,
    /// Poner la etiqueta `label_id`.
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

/// Regla para el correo nuevo de la bandeja de entrada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewRule {
    pub name: String,
    /// `None`: todas las cuentas (no vale para mover).
    #[serde(default)]
    pub account_id: Option<i64>,
    pub field: RuleField,
    /// Texto que debe contener el campo (sin distinguir mayúsculas).
    pub contains: String,
    pub action: RuleAction,
    #[serde(default)]
    pub target_folder_id: Option<i64>,
    /// Etiqueta que pone la acción `label`.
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

    /// ¿Se cumple para este mensaje?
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

/// Respuesta automática de una cuenta (p. ej. vacaciones).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoReply {
    pub enabled: bool,
    /// Vacío: «Re: <asunto original>».
    #[serde(default)]
    pub subject: String,
    pub body: String,
    /// Último día en que se responde (incluido). `None`: sin fin.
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
