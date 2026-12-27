// SPDX-License-Identifier: GPL-3.0-or-later
//! Sending with JMAP (RFC 8621, 7): the message is saved first and the server sends that copy.

use super::{JmapClient, Mailbox, http::SUBMISSION, list, mailbox_path, refusal};
use crate::{Error, Result};
use lettre::Message;
use rustlook_core::FolderRole;
use rustlook_i18n::{tr, trf};
use serde_json::{Map, Value, json};

impl JmapClient {
    /// Sends a message. With `keep`, it is left in Sent; returns whether it was.
    pub async fn send(&mut self, message: &Message, keep: bool) -> Result<bool> {
        let Some(sender) = self.http.submission.clone() else {
            return Err(Error::Jmap {
                kind: "forbidden".into(),
                detail: trf!("the server does not let this account send ({0})", SUBMISSION),
            });
        };
        let envelope = message.envelope();
        let from = envelope.from().map(ToString::to_string).unwrap_or_default();
        let args = json!({ "accountId": sender, "ids": null });
        let [identities] = self.http.call([("Identity/get", args)]).await?;
        let identity = identity(list(&identities["list"]), &from).ok_or_else(|| Error::Jmap {
            kind: "forbiddenFrom".into(),
            detail: trf!("the server does not let you send as {0}", from),
        })?;

        let snapshot = self.snapshot().await?;
        let with = |role| {
            let found: Option<&Mailbox> =
                snapshot.mailboxes.iter().find(|m| m.folder.role == Some(role));
            found.map(|m| m.id.clone())
        };
        let sent = with(FolderRole::Sent).filter(|_| keep);
        // While it is not sent it is a draft, in case something fails halfway.
        let waiting = with(FolderRole::Drafts)
            .or_else(|| with(FolderRole::Sent))
            .or_else(|| with(FolderRole::Inbox))
            .ok_or_else(|| Error::Jmap {
                kind: "notFound".into(),
                detail: tr("the account has no folder for drafts").into(),
            })?;
        let keywords: Map<String, Value> =
            ["$draft", "$seen"].map(|k| (k.to_string(), Value::Bool(true))).into_iter().collect();
        let (id, existed) = self.import(&waiting, keywords, None, &message.formatted()).await?;

        let to: Vec<Value> =
            envelope.to().iter().map(|a| json!({ "email": a.to_string() })).collect();
        let mut args = json!({
            "accountId": sender,
            "create": { "send": {
                "identityId": identity,
                "emailId": id,
                "envelope": { "mailFrom": { "email": from }, "rcptTo": to },
            } },
        });
        match &sent {
            Some(sent) => {
                let mut change = Map::new();
                change.insert("keywords/$draft".into(), Value::Null);
                if *sent != waiting {
                    change.insert(mailbox_path(&waiting), Value::Null);
                    change.insert(mailbox_path(sent), Value::Bool(true));
                }
                args["onSuccessUpdateEmail"] = json!({ "#send": change });
            }
            None => args["onSuccessDestroyEmail"] = json!(["#send"]),
        }
        self.forget();
        let answers = match self.http.call_all([("EmailSubmission/set", args)]).await {
            Ok(a) => a,
            Err(e) => {
                // Only if the server said no. After a cut connection it may have been sent, and
                // that copy is the only trace.
                if matches!(e, Error::Jmap { .. }) && !existed {
                    self.discard(&id).await;
                }
                return Err(e);
            }
        };
        let submission = answers.iter().find(|a| a[0] == "EmailSubmission/set");
        let submission = submission.map_or(&Value::Null, |a| &a[1]);
        if submission["created"]["send"].is_null() {
            if !existed {
                self.discard(&id).await;
            }
            return Err(refusal(&submission["notCreated"]["send"]));
        }
        // From here on it has been sent: whatever fails is not an error.
        let moved = answers
            .iter()
            .any(|a| a[0] == "Email/set" && a[1]["updated"].get(id.as_str()).is_some());
        Ok(sent.is_some() && moved)
    }

    async fn discard(&mut self, id: &str) {
        if let Err(e) = self.set("Email/set", json!({ "destroy": [id] })).await {
            tracing::warn!(error = %e, "could not delete the message that was not sent");
        }
    }
}

/// Identity to send from an address: its own or one for the whole domain (`*@example.com`).
fn identity(identities: &[Value], from: &str) -> Option<String> {
    let any = from.rsplit_once('@').map(|(_, domain)| format!("*@{domain}")).unwrap_or_default();
    [from, &any].into_iter().find_map(|wanted| {
        let found = identities
            .iter()
            .find(|i| i["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(wanted)))?;
        found["id"].as_str().map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities() {
        let all = [
            json!({ "id": "1", "email": "*@example.com" }),
            json!({ "id": "2", "email": "Ana@example.com" }),
        ];
        assert_eq!(identity(&all, "ana@example.com").as_deref(), Some("2"));
        assert_eq!(identity(&all, "ventas@example.com").as_deref(), Some("1"));
        assert_eq!(identity(&all, "ana@example.org"), None);
    }
}
