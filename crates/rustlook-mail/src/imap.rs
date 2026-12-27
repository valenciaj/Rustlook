// SPDX-License-Identifier: GPL-3.0-or-later
//! IMAP client: connection (TLS or STARTTLS), folders and message download.

use crate::{Credential, Error, Result, parse};
use async_imap::types::{Fetch, Flag, NameAttribute};
use futures_util::TryStreamExt;
use rustlook_core::{Flags, FolderRole, NewMessage, Security, ServerConfig};
use rustlook_i18n::tr;
use std::collections::HashSet;
use tokio::net::TcpStream;
use tokio_native_tls::TlsStream;

type Session = async_imap::Session<TlsStream<TcpStream>>;

/// Folder where the user's devices leave what they sync, encrypted. It is not for reading, so
/// [`ImapClient::list_folders`] leaves it out.
pub const DEVICE_SYNC_FOLDER: &str = "Rustlook-Sync";

/// Folder as announced by the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFolder {
    /// Name on the server (modified UTF-7), the one used in commands.
    pub path: String,
    /// Readable name (last segment, decoded).
    pub name: String,
    pub role: Option<FolderRole>,
    pub selectable: bool,
}

/// State of a folder after selecting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderStatus {
    pub uidvalidity: u32,
    pub uidnext: Option<u32>,
    pub exists: u32,
    /// Grows with every change in the folder (CONDSTORE, RFC 7162), if the server keeps it.
    pub modseq: Option<u64>,
}

/// What the server says about a folder without selecting it: if two are the same, nothing has
/// changed (without `modseq`, some flag changes may go unnoticed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderGlance {
    pub uidvalidity: Option<u32>,
    pub uidnext: Option<u32>,
    pub exists: u32,
    pub unseen: Option<u32>,
    pub modseq: Option<u64>,
}

/// SASL XOAUTH2: the first response carries the token; if the server answers with a challenge
/// (JSON with the error), an empty reply is sent so it closes with NO.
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
    /// Does the server announce CONDSTORE? Asked only once.
    condstore: Option<bool>,
}

/// Flags that the user sets by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SystemFlag {
    Seen,
    Flagged,
}

impl SystemFlag {
    fn name(self) -> &'static str {
        match self {
            SystemFlag::Seen => "\\Seen",
            SystemFlag::Flagged => "\\Flagged",
        }
    }
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

impl ImapClient {
    /// Connects and authenticates with the system's normal TLS verification.
    pub async fn connect(server: &ServerConfig, credential: &Credential) -> Result<Self> {
        Self::connect_with(server, credential, native_tls::TlsConnector::new()?).await
    }

    /// Same as [`connect`](Self::connect) with a custom TLS connector (for example, to accept a
    /// test server's certificate).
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
                // After STARTTLS there is no new greeting.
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
        Ok(Self { session, condstore: None })
    }

    /// Lists every folder, with its special role (RFC 6154) or one inferred from the name.
    pub async fn list_folders(&mut self) -> Result<Vec<RemoteFolder>> {
        let names: Vec<_> = self.session.list(Some(""), Some("*")).await?.try_collect().await?;
        // (folder, role declared by the server with SPECIAL-USE)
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
                        // By name only at the first level (or under INBOX, as in Courier):
                        // "Imported/Sent" is not the Sent folder.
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
        // Only one folder can have a role: the one declared by the server takes precedence and,
        // failing that, the first by name.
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
        let out: Vec<RemoteFolder> =
            out.into_iter().map(|(f, _)| f).filter(|f| f.name != DEVICE_SYNC_FOLDER).collect();
        Ok(out)
    }

    /// Selects a folder in read/write mode.
    pub async fn select(&mut self, path: &str) -> Result<FolderStatus> {
        let mb = if self.supports_condstore().await? {
            self.session.select_condstore(path).await?
        } else {
            self.session.select(path).await?
        };
        Ok(FolderStatus {
            uidvalidity: mb.uid_validity.ok_or_else(|| {
                Error::Protocol(tr("the server does not send UIDVALIDITY").into())
            })?,
            uidnext: mb.uid_next,
            exists: mb.exists,
            modseq: mb.highest_modseq.filter(|m| *m > 0),
        })
    }

    /// Does the server number the changes of each folder (CONDSTORE, RFC 7162)?
    pub async fn supports_condstore(&mut self) -> Result<bool> {
        if let Some(yes) = self.condstore {
            return Ok(yes);
        }
        let caps = self.session.capabilities().await?;
        let yes = caps.has_str("CONDSTORE") || caps.has_str("QRESYNC");
        self.condstore = Some(yes);
        Ok(yes)
    }

    /// Looks at a folder without selecting it (STATUS).
    pub async fn glance(&mut self, path: &str) -> Result<FolderGlance> {
        let items = if self.supports_condstore().await? {
            "(MESSAGES UIDNEXT UIDVALIDITY UNSEEN HIGHESTMODSEQ)"
        } else {
            "(MESSAGES UIDNEXT UIDVALIDITY UNSEEN)"
        };
        let mb = self.session.status(path, items).await?;
        Ok(FolderGlance {
            uidvalidity: mb.uid_validity,
            uidnext: mb.uid_next,
            exists: mb.exists,
            unseen: mb.unseen,
            modseq: mb.highest_modseq.filter(|m| *m > 0),
        })
    }

    /// UID and flags of every message in the selected folder.
    pub async fn uids_and_flags(&mut self, status: &FolderStatus) -> Result<Vec<(u32, Flags)>> {
        let all = self.uids_flags_keywords(status).await?;
        Ok(all.into_iter().map(|(uid, flags, _)| (uid, flags)).collect())
    }

    /// UID, flags and keywords (labels) of every message in the folder.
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

    /// UID and subject of every message in the selected folder.
    pub async fn subjects(&mut self, status: &FolderStatus) -> Result<Vec<(u32, String)>> {
        if status.exists == 0 {
            return Ok(Vec::new());
        }
        let fetches: Vec<Fetch> =
            self.session.uid_fetch("1:*", "(UID ENVELOPE)").await?.try_collect().await?;
        let subject = |f: &Fetch| {
            let s = f.envelope()?.subject.as_ref()?;
            Some(String::from_utf8_lossy(s).into_owned())
        };
        Ok(fetches.iter().filter_map(|f| Some((f.uid?, subject(f)?))).collect())
    }

    /// Is it Gmail? There, deleting a message from a folder leaves it in All Mail.
    pub async fn is_gmail(&mut self) -> Result<bool> {
        Ok(self.session.capabilities().await?.has_str("X-GM-EXT-1"))
    }

    /// Like [`uids_flags_keywords`](Self::uids_flags_keywords), only for the messages that are new
    /// or have changed after `modseq` (CONDSTORE). It says nothing about deleted ones.
    pub async fn changed_since(
        &mut self,
        status: &FolderStatus,
        modseq: u64,
    ) -> Result<Vec<(u32, Flags, Vec<String>)>> {
        if status.exists == 0 {
            return Ok(Vec::new());
        }
        let query = format!("(UID FLAGS) (CHANGEDSINCE {modseq})");
        let fetches: Vec<Fetch> = self.session.uid_fetch("1:*", query).await?.try_collect().await?;
        Ok(fetches.iter().filter_map(|f| Some((f.uid?, flags_of(f), keywords_of(f)))).collect())
    }

    /// UIDs of every message in the selected folder.
    pub async fn uids(&mut self) -> Result<HashSet<u32>> {
        Ok(self.session.uid_search("ALL").await?)
    }

    /// Adds and removes keywords (labels) on a message in the selected folder.
    pub async fn store_keywords(
        &mut self,
        uids: &[u32],
        add: &[&str],
        remove: &[&str],
    ) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uid_set(uids);
        for (op, list) in [("+", add), ("-", remove)] {
            let list: Vec<&str> =
                list.iter().copied().filter(|k| rustlook_core::is_keyword(k)).collect();
            if list.is_empty() {
                continue;
            }
            let cmd = format!("{op}FLAGS.SILENT ({})", list.join(" "));
            let _: Vec<Fetch> = self.session.uid_store(&set, cmd).await?.try_collect().await?;
        }
        Ok(())
    }

    /// Downloads full messages by UID without marking them as read.
    pub async fn fetch_messages(&mut self, uids: &[u32]) -> Result<Vec<NewMessage>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = uid_set(uids);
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

    /// Appends a message to a folder (Sent, drafts, tests).
    pub async fn append(&mut self, path: &str, flags: Option<&str>, raw: &[u8]) -> Result<()> {
        self.session.append(path, flags, None, raw).await?;
        Ok(())
    }

    /// Appends a message with its arrival date (`INTERNALDATE`), e.g. when importing.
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

    /// The server's folder level separator (`/` or `.`).
    pub async fn delimiter(&mut self) -> Result<String> {
        // Without a pattern, async-imap sends `""` (with `Some("")` the argument would be empty).
        let names: Vec<_> = self.session.list(Some(""), None).await?.try_collect().await?;
        Ok(names
            .iter()
            .find_map(|n| n.delimiter().map(str::to_string))
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "/".into()))
    }

    /// Changes \Seen, \Flagged, \Answered and \Draft of a message in the selected folder. With
    /// +FLAGS/-FLAGS, so keywords (labels) are not erased.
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

    /// Sets and clears on a message only the flags that differ between `before` and `now`.
    pub async fn change_flags(&mut self, uid: u32, before: Flags, now: Flags) -> Result<()> {
        let all = [
            ("\\Seen", before.seen, now.seen),
            ("\\Flagged", before.flagged, now.flagged),
            ("\\Answered", before.answered, now.answered),
            ("\\Draft", before.draft, now.draft),
        ];
        for (op, on) in [("+", true), ("-", false)] {
            let list: Vec<&str> =
                all.iter().filter(|(_, b, n)| b != n && *n == on).map(|(f, _, _)| *f).collect();
            if list.is_empty() {
                continue;
            }
            let cmd = format!("{op}FLAGS.SILENT ({})", list.join(" "));
            let _: Vec<Fetch> =
                self.session.uid_store(uid.to_string(), cmd).await?.try_collect().await?;
        }
        Ok(())
    }

    /// Sets or clears one flag on several messages of the selected folder; the others stay.
    pub async fn store_flag(&mut self, uids: &[u32], flag: SystemFlag, on: bool) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let cmd = format!("{}FLAGS.SILENT ({})", if on { "+" } else { "-" }, flag.name());
        let _: Vec<Fetch> = self.session.uid_store(uid_set(uids), cmd).await?.try_collect().await?;
        Ok(())
    }

    /// Deletes messages from the selected folder (marks \Deleted and does EXPUNGE).
    pub async fn delete_messages(&mut self, uids: &[u32]) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uid_set(uids);
        let _: Vec<Fetch> =
            self.session.uid_store(&set, "+FLAGS.SILENT (\\Deleted)").await?.try_collect().await?;
        let _: Vec<_> = self.session.expunge().await?.try_collect().await?;
        Ok(())
    }

    /// Moves messages from the selected folder to `target` (MOVE, or COPY + delete if the server
    /// does not support MOVE).
    pub async fn move_messages(&mut self, uids: &[u32], target: &str) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uid_set(uids);
        if self.session.capabilities().await?.has_str("MOVE") {
            self.session.uid_mv(&set, target).await?;
        } else {
            self.session.uid_copy(&set, target).await?;
            self.delete_messages(uids).await?;
        }
        Ok(())
    }

    /// UIDs in the selected folder with that Message-ID.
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

    /// Subscribes to the folder (so other programs that only show subscribed ones can see it).
    pub async fn subscribe(&mut self, path: &str) -> Result<()> {
        self.session.subscribe(path).await?;
        Ok(())
    }

    pub async fn unsubscribe(&mut self, path: &str) -> Result<()> {
        self.session.unsubscribe(path).await?;
        Ok(())
    }

    /// Renames a folder; the server renames the ones inside it too.
    pub async fn rename_folder(&mut self, from: &str, to: &str) -> Result<()> {
        self.session.rename(from, to).await?;
        Ok(())
    }

    pub async fn delete_folder(&mut self, path: &str) -> Result<()> {
        self.session.delete(path).await?;
        Ok(())
    }

    /// Does the server announce IDLE (RFC 2177)?
    pub async fn supports_idle(&mut self) -> Result<bool> {
        Ok(self.session.capabilities().await?.has_str("IDLE"))
    }

    /// Has the server mentioned, while answering something else, that messages arrived in the
    /// selected folder or went away? Forgets it once told.
    pub fn take_noticed(&mut self) -> bool {
        use async_imap::types::UnsolicitedResponse as U;
        let mut noticed = false;
        while let Ok(r) = self.session.unsolicited_responses.try_recv() {
            noticed |= matches!(r, U::Exists(_) | U::Expunge(_));
        }
        noticed
    }

    /// Waits in IDLE on the selected folder until there are changes or `timeout` passes. Returns
    /// the client (ready for other commands) and whether there were changes. Servers cut IDLE at
    /// 30 min: use less than that.
    pub async fn idle_wait(self, timeout: std::time::Duration) -> Result<(Self, bool)> {
        use async_imap::extensions::idle::IdleResponse;
        let mut handle = self.session.idle();
        handle.init().await?;
        let (wait, _stop) = handle.wait_with_timeout(timeout);
        let changed = matches!(wait.await?, IdleResponse::NewData(_));
        let session = handle.done().await?;
        Ok((Self { session, condstore: self.condstore }, changed))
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

/// IMAP keywords (anything that is not a system flag).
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

/// Usual names when the server does not announce SPECIAL-USE.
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
