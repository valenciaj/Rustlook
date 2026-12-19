// SPDX-License-Identifier: GPL-3.0-or-later
//! Cliente IMAP: conexión (TLS o STARTTLS), carpetas y descarga de mensajes.

use crate::{Credential, Error, Result, parse};
use async_imap::types::{Fetch, Flag, NameAttribute};
use futures_util::TryStreamExt;
use rustlook_core::{Flags, FolderRole, NewMessage, Security, ServerConfig};
use tokio::net::TcpStream;
use tokio_native_tls::TlsStream;

type Session = async_imap::Session<TlsStream<TcpStream>>;

/// Carpeta tal como la anuncia el servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFolder {
    /// Nombre en el servidor (UTF-7 modificado), el que se usa en los comandos.
    pub path: String,
    /// Nombre legible (último segmento, decodificado).
    pub name: String,
    pub role: Option<FolderRole>,
    pub selectable: bool,
}

/// Estado de una carpeta tras seleccionarla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderStatus {
    pub uidvalidity: u32,
    pub uidnext: Option<u32>,
    pub exists: u32,
}

/// SASL XOAUTH2: la primera respuesta lleva el token; si el servidor contesta con un
/// reto (JSON con el error), se responde vacío para que cierre con NO.
struct XOAuth2 {
    initial: Option<String>,
}

impl async_imap::Authenticator for XOAuth2 {
    type Response = String;

    fn process(&mut self, _challenge: &[u8]) -> String {
        self.initial.take().unwrap_or_default()
    }
}

pub struct ImapClient {
    session: Session,
}

impl ImapClient {
    /// Conecta y se autentica con la verificación TLS normal del sistema.
    pub async fn connect(server: &ServerConfig, credential: &Credential) -> Result<Self> {
        Self::connect_with(server, credential, native_tls::TlsConnector::new()?).await
    }

    /// Igual que [`connect`](Self::connect) con un conector TLS propio
    /// (por ejemplo, para aceptar el certificado de un servidor de pruebas).
    pub async fn connect_with(
        server: &ServerConfig,
        credential: &Credential,
        tls: native_tls::TlsConnector,
    ) -> Result<Self> {
        let tls = tokio_native_tls::TlsConnector::from(tls);
        let tcp = TcpStream::connect((server.host.as_str(), server.port)).await.map_err(|e| {
            Error::Connect { host: server.host.clone(), port: server.port, source: e }
        })?;

        let client = match server.security {
            Security::Tls => {
                let stream = tls.connect(&server.host, tcp).await?;
                let mut client = async_imap::Client::new(stream);
                client.read_response().await?.ok_or(Error::Closed)?;
                client
            }
            Security::Starttls => {
                let mut plain = async_imap::Client::new(tcp);
                plain.read_response().await?.ok_or(Error::Closed)?;
                plain.run_command_and_check_ok("STARTTLS", None).await?;
                let stream = tls.connect(&server.host, plain.into_inner()).await?;
                // Tras STARTTLS no hay saludo nuevo.
                async_imap::Client::new(stream)
            }
        };

        let session = match credential {
            Credential::Password(pw) => client.login(&server.username, pw).await,
            Credential::OAuth2(token) => {
                let auth = XOAuth2 { initial: Some(crate::xoauth2(&server.username, token)) };
                client.authenticate("XOAUTH2", auth).await
            }
        }
        .map_err(|(e, _)| match e {
            async_imap::error::Error::No(_) | async_imap::error::Error::Bad(_) => Error::Auth,
            other => other.into(),
        })?;
        Ok(Self { session })
    }

    /// Lista todas las carpetas, con su rol especial (RFC 6154) o deducido del nombre.
    pub async fn list_folders(&mut self) -> Result<Vec<RemoteFolder>> {
        let names: Vec<_> = self.session.list(Some(""), Some("*")).await?.try_collect().await?;
        // (carpeta, rol declarado por el servidor con SPECIAL-USE)
        let mut out: Vec<(RemoteFolder, bool)> = names
            .iter()
            .map(|n| {
                let path = n.name().to_string();
                let decoded = utf7_imap::decode_utf7_imap(path.clone());
                let (parent, name) = match n.delimiter() {
                    Some(d) if !d.is_empty() => match decoded.rsplit_once(d) {
                        Some((p, l)) => (p.to_string(), l.to_string()),
                        None => (String::new(), decoded.clone()),
                    },
                    _ => (String::new(), decoded.clone()),
                };
                let by_attr = n.attributes().iter().find_map(role_from_attr);
                let role = by_attr.or_else(|| {
                    if path.eq_ignore_ascii_case("INBOX") {
                        Some(FolderRole::Inbox)
                    } else if parent.is_empty() || parent.eq_ignore_ascii_case("INBOX") {
                        // Por el nombre solo en el primer nivel (o bajo INBOX, como en
                        // Courier): «Importado/Sent» no es la carpeta de Enviados.
                        role_from_name(&name)
                    } else {
                        None
                    }
                });
                let selectable = !n.attributes().iter().any(|a| match a {
                    NameAttribute::NoSelect => true,
                    NameAttribute::Extension(e) => e.eq_ignore_ascii_case("\\NonExistent"),
                    _ => false,
                });
                (RemoteFolder { path, name, role, selectable }, by_attr.is_some())
            })
            .collect();
        // Un rol solo puede tenerlo una carpeta: antes la que lo declara el
        // servidor y, si no, la primera por el nombre.
        let mut seen = Vec::new();
        for declared in [true, false] {
            for (f, by_attr) in &mut out {
                if *by_attr != declared {
                    continue;
                }
                if let Some(r) = f.role {
                    if seen.contains(&r) {
                        f.role = None;
                    } else {
                        seen.push(r);
                    }
                }
            }
        }
        let out: Vec<RemoteFolder> = out.into_iter().map(|(f, _)| f).collect();
        Ok(out)
    }

    /// Selecciona una carpeta en modo lectura/escritura.
    pub async fn select(&mut self, path: &str) -> Result<FolderStatus> {
        let mb = self.session.select(path).await?;
        Ok(FolderStatus {
            uidvalidity: mb
                .uid_validity
                .ok_or_else(|| Error::Protocol("el servidor no envía UIDVALIDITY".into()))?,
            uidnext: mb.uid_next,
            exists: mb.exists,
        })
    }

    /// UID y flags de todos los mensajes de la carpeta seleccionada.
    pub async fn uids_and_flags(&mut self, status: &FolderStatus) -> Result<Vec<(u32, Flags)>> {
        let all = self.uids_flags_keywords(status).await?;
        Ok(all.into_iter().map(|(uid, flags, _)| (uid, flags)).collect())
    }

    /// UID, flags y palabras clave (etiquetas) de todos los mensajes de la carpeta.
    pub async fn uids_flags_keywords(
        &mut self,
        status: &FolderStatus,
    ) -> Result<Vec<(u32, Flags, Vec<String>)>> {
        if status.exists == 0 {
            return Ok(Vec::new());
        }
        let fetches: Vec<Fetch> =
            self.session.uid_fetch("1:*", "(UID FLAGS)").await?.try_collect().await?;
        Ok(fetches.iter().filter_map(|f| Some((f.uid?, flags_of(f), keywords_of(f)))).collect())
    }

    /// Añade y quita palabras clave (etiquetas) de un mensaje de la carpeta seleccionada.
    pub async fn store_keywords(&mut self, uid: u32, add: &[&str], remove: &[&str]) -> Result<()> {
        for (op, list) in [("+", add), ("-", remove)] {
            let list: Vec<&str> =
                list.iter().copied().filter(|k| rustlook_core::is_keyword(k)).collect();
            if list.is_empty() {
                continue;
            }
            let cmd = format!("{op}FLAGS.SILENT ({})", list.join(" "));
            let _: Vec<Fetch> =
                self.session.uid_store(uid.to_string(), cmd).await?.try_collect().await?;
        }
        Ok(())
    }

    /// Descarga mensajes completos por UID sin marcarlos como leídos.
    pub async fn fetch_messages(&mut self, uids: &[u32]) -> Result<Vec<NewMessage>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let fetches: Vec<Fetch> = self
            .session
            .uid_fetch(&set, "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[])")
            .await?
            .try_collect()
            .await?;
        let mut out = Vec::with_capacity(fetches.len());
        for f in &fetches {
            let (Some(uid), Some(raw)) = (f.uid, f.body()) else { continue };
            let internal = f.internal_date().map(|d| d.with_timezone(&chrono::Utc));
            let size = f.size.map(i64::from).unwrap_or(raw.len() as i64);
            let mut m = parse::parse_message(uid, flags_of(f), size, internal, raw);
            m.keywords = keywords_of(f);
            out.push(m);
        }
        Ok(out)
    }

    /// Añade un mensaje a una carpeta (Enviados, borradores, tests).
    pub async fn append(&mut self, path: &str, flags: Option<&str>, raw: &[u8]) -> Result<()> {
        self.session.append(path, flags, None, raw).await?;
        Ok(())
    }

    /// Añade un mensaje con su fecha de llegada (`INTERNALDATE`), p. ej. al importar.
    pub async fn append_dated(
        &mut self,
        path: &str,
        flags: Option<&str>,
        date: Option<chrono::DateTime<chrono::FixedOffset>>,
        raw: &[u8],
    ) -> Result<()> {
        let date = date.map(|d| format!("\"{}\"", d.format("%d-%b-%Y %H:%M:%S %z")));
        self.session.append(path, flags, date.as_deref(), raw).await?;
        Ok(())
    }

    /// Separador de niveles de carpeta del servidor (`/` o `.`).
    pub async fn delimiter(&mut self) -> Result<String> {
        // Sin patrón, async-imap manda `""` (con `Some("")` el argumento iría vacío).
        let names: Vec<_> = self.session.list(Some(""), None).await?.try_collect().await?;
        Ok(names
            .iter()
            .find_map(|n| n.delimiter().map(str::to_string))
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "/".into()))
    }

    /// Cambia \Seen, \Flagged, \Answered y \Draft de un mensaje en la carpeta
    /// seleccionada. Con +FLAGS/-FLAGS, para no borrar las palabras clave (etiquetas).
    pub async fn store_flags(&mut self, uid: u32, flags: Flags) -> Result<()> {
        let all = [
            ("\\Seen", flags.seen),
            ("\\Flagged", flags.flagged),
            ("\\Answered", flags.answered),
            ("\\Draft", flags.draft),
        ];
        for (op, on) in [("+", true), ("-", false)] {
            let list: Vec<&str> = all.iter().filter(|(_, v)| *v == on).map(|(f, _)| *f).collect();
            if list.is_empty() {
                continue;
            }
            let cmd = format!("{op}FLAGS.SILENT ({})", list.join(" "));
            let _: Vec<Fetch> =
                self.session.uid_store(uid.to_string(), cmd).await?.try_collect().await?;
        }
        Ok(())
    }

    /// Borra mensajes de la carpeta seleccionada (marca \Deleted y hace EXPUNGE).
    pub async fn delete_messages(&mut self, uids: &[u32]) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let _: Vec<Fetch> =
            self.session.uid_store(&set, "+FLAGS.SILENT (\\Deleted)").await?.try_collect().await?;
        let _: Vec<_> = self.session.expunge().await?.try_collect().await?;
        Ok(())
    }

    /// Mueve mensajes de la carpeta seleccionada a `target` (MOVE, o COPY + borrar
    /// si el servidor no admite MOVE).
    pub async fn move_messages(&mut self, uids: &[u32], target: &str) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        if self.session.capabilities().await?.has_str("MOVE") {
            self.session.uid_mv(&set, target).await?;
        } else {
            self.session.uid_copy(&set, target).await?;
            self.delete_messages(uids).await?;
        }
        Ok(())
    }

    /// UIDs de la carpeta seleccionada con ese Message-ID.
    pub async fn find_by_message_id(&mut self, message_id: &str) -> Result<Vec<u32>> {
        let clean: String =
            message_id.chars().filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n')).collect();
        let found = self.session.uid_search(format!("HEADER Message-ID \"{clean}\"")).await?;
        Ok(found.into_iter().collect())
    }

    pub async fn create_folder(&mut self, path: &str) -> Result<()> {
        self.session.create(path).await?;
        Ok(())
    }

    /// Suscribe la carpeta (para que la vean otros programas que solo muestran las suscritas).
    pub async fn subscribe(&mut self, path: &str) -> Result<()> {
        self.session.subscribe(path).await?;
        Ok(())
    }

    pub async fn delete_folder(&mut self, path: &str) -> Result<()> {
        self.session.delete(path).await?;
        Ok(())
    }

    /// ¿El servidor anuncia IDLE (RFC 2177)?
    pub async fn supports_idle(&mut self) -> Result<bool> {
        Ok(self.session.capabilities().await?.has_str("IDLE"))
    }

    /// Espera en IDLE sobre la carpeta seleccionada hasta que haya cambios o
    /// pase `timeout`. Devuelve el cliente (listo para otros comandos) y si hubo
    /// cambios. Los servidores cortan IDLE a los 30 min: usa menos de eso.
    pub async fn idle_wait(self, timeout: std::time::Duration) -> Result<(Self, bool)> {
        use async_imap::extensions::idle::IdleResponse;
        let mut handle = self.session.idle();
        handle.init().await?;
        let (wait, _stop) = handle.wait_with_timeout(timeout);
        let changed = matches!(wait.await?, IdleResponse::NewData(_));
        let session = handle.done().await?;
        Ok((Self { session }, changed))
    }

    pub async fn logout(mut self) -> Result<()> {
        self.session.logout().await?;
        Ok(())
    }
}

fn flags_of(f: &Fetch) -> Flags {
    let mut out = Flags::default();
    for flag in f.flags() {
        match flag {
            Flag::Seen => out.seen = true,
            Flag::Flagged => out.flagged = true,
            Flag::Answered => out.answered = true,
            Flag::Draft => out.draft = true,
            _ => {}
        }
    }
    out
}

/// Palabras clave IMAP (todo lo que no es una flag del sistema).
fn keywords_of(f: &Fetch) -> Vec<String> {
    f.flags()
        .filter_map(|flag| match flag {
            Flag::Custom(k) if rustlook_core::is_keyword(&k) => Some(k.into_owned()),
            _ => None,
        })
        .collect()
}

fn role_from_attr(a: &NameAttribute) -> Option<FolderRole> {
    Some(match a {
        NameAttribute::Sent => FolderRole::Sent,
        NameAttribute::Drafts => FolderRole::Drafts,
        NameAttribute::Trash => FolderRole::Trash,
        NameAttribute::Junk => FolderRole::Junk,
        NameAttribute::Archive => FolderRole::Archive,
        _ => return None,
    })
}

/// Nombres habituales cuando el servidor no anuncia SPECIAL-USE.
pub fn role_from_name(name: &str) -> Option<FolderRole> {
    let n = name.to_lowercase();
    Some(match n.as_str() {
        "sent" | "sent items" | "sent messages" | "enviados" | "elementos enviados" => {
            FolderRole::Sent
        }
        "drafts" | "borradores" => FolderRole::Drafts,
        "trash" | "deleted items" | "deleted messages" | "papelera" | "elementos eliminados" => {
            FolderRole::Trash
        }
        "junk" | "spam" | "junk e-mail" | "correo no deseado" => FolderRole::Junk,
        "archive" | "archivo" => FolderRole::Archive,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_by_name() {
        assert_eq!(role_from_name("Enviados"), Some(FolderRole::Sent));
        assert_eq!(role_from_name("Deleted Items"), Some(FolderRole::Trash));
        assert_eq!(role_from_name("Facturas"), None);
    }
}
