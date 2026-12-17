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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAccount {
    pub display_name: String,
    pub email: String,
    pub imap: ServerConfig,
    pub smtp: ServerConfig,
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
    pub subject: String,
    pub from: Option<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub date: DateTime<Utc>,
    pub flags: Flags,
    pub size: i64,
    pub snippet: String,
    pub has_attachments: bool,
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

mod base64_bytes {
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
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "move" => RuleAction::Move,
            "mark_read" => RuleAction::MarkRead,
            "flag" => RuleAction::Flag,
            "delete" => RuleAction::Delete,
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
