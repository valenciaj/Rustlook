// SPDX-License-Identifier: GPL-3.0-or-later
//! Webhooks: their settings, the capture of what happens and the queue of what is to be sent.
//!
//! Most events are captured with triggers, so that it does not matter who makes the change (the
//! window, the API or a sync) and so that the event is stored if, and only if, the change is.
//! They are temporary, created each time the database is opened: they always fit the tables as
//! the latest migration leaves them.
//!
//! An error in a trigger would undo the change of the user: they only use JSON functions that
//! accept any text.

use crate::{Error, Result, Store};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::{NewWebhook, Webhook, WebhookAccounts, WebhookAttempt, WebhookDetail};

/// Longest text of a message that is sent, in characters.
const MAX_TEXT: usize = 100_000;
/// Same format as [`ts`]: they are compared as text.
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

/// Something to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookDelivery {
    pub id: i64,
    pub message_id: String,
    pub event: String,
    pub payload: String,
    pub attempts: u32,
}

/// Whose event it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookSource {
    /// The program itself, or something kept only on this computer.
    Local,
    Mail(i64),
    Dav(i64),
}

/// Data of an event, by level of detail: each one adds to the previous.
#[derive(Debug, Clone, Default)]
pub struct WebhookData {
    pub minimal: serde_json::Value,
    pub summary: serde_json::Value,
    pub full: serde_json::Value,
}

fn ts(d: DateTime<Utc>) -> String {
    d.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Is any webhook interested? Checked first, so that there is no cost without webhooks.
fn wanted(event: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM webhooks w, json_each(w.events) e
                 WHERE w.enabled AND e.value = '{event}')"
    )
}

fn boolean(expr: &str) -> String {
    format!("json(iif({expr}, 'true', 'false'))")
}

/// JSON list from a column with one value per line. The separator is a character for private use
/// because JSON leaves it as it is.
fn list(column: &str) -> String {
    format!(
        "json(iif({column} = '', '[]', '[' || replace(json_quote(replace({column}, char(10),
         char(57344))), char(57344), '\",\"') || ']'))"
    )
}

/// An event to be captured: the arguments of `CREATE TRIGGER` and what it inserts in
/// `webhook_emit`.
struct Capture<'a> {
    event: &'a str,
    /// `AFTER INSERT ON events`...
    on: &'a str,
    when: &'a str,
    account: &'a str,
    dav_account: &'a str,
    minimal: &'a str,
    summary: &'a str,
    full: &'a str,
}

impl Capture<'_> {
    fn sql(&self) -> String {
        let Self { event, on, when, account, dav_account, minimal, summary, full } = self;
        let name = event.replace('.', "_");
        let wanted = wanted(event);
        format!(
            "CREATE TEMP TRIGGER webhook_{name} {on} WHEN {wanted} AND ({when}) BEGIN
                 INSERT INTO webhook_emit VALUES ('{event}', {account}, {dav_account},
                     json_object({minimal}), json_object({summary}), json_object({full}));
             END;"
        )
    }
}

/// Any of the columns changes. Syncing also writes them with the same value, or as empty what had
/// not been read yet.
fn changed(columns: &[&str]) -> String {
    columns
        .iter()
        .map(|c| format!("IFNULL(old.{c}, '') IS NOT IFNULL(new.{c}, '')"))
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Creation, change and deletion of what is kept in calendars and address books.
struct Item<'a> {
    name: &'a str,
    table: &'a str,
    collection: &'a str,
    key: &'a str,
    columns: &'a [&'a str],
    summary: &'a str,
    full: &'a str,
}

impl Item<'_> {
    fn sql(&self) -> String {
        let Self { name, table, collection, key, columns, summary, full } = self;
        let minimal = format!("'id', x.id, '{key}', x.{key}, 'uid', x.uid");
        let owner =
            |column: &str| format!("(SELECT {column} FROM {collection} WHERE id = x.{key})");
        // The first sync of an account brings everything there was; it is not news.
        let news = format!(
            "NOT EXISTS (SELECT 1 FROM {collection} c JOIN dav_accounts d ON d.id = c.dav_account_id
                         WHERE c.id = x.{key} AND d.last_sync IS NULL)"
        );
        // Deleting a whole calendar is not reported event by event.
        let alone = format!("EXISTS (SELECT 1 FROM {collection} WHERE id = x.{key})");
        let edited = format!("({}) AND {news}", changed(columns));
        let finished = "new.status = 'completed' AND old.status <> 'completed'";
        let capture = |what: &str, on: &str, row: &str, when: &str| {
            let r = |s: &str| s.replace("x.", &format!("{row}."));
            Capture {
                event: &format!("{name}.{what}"),
                on: &format!("{on} ON {table}"),
                when: &r(when),
                account: &r(&owner("account_id")),
                dav_account: &r(&owner("dav_account_id")),
                minimal: &r(&minimal),
                summary: &r(summary),
                full: &r(full),
            }
            .sql()
        };
        let mut sql = capture("created", "AFTER INSERT", "new", &news);
        sql += &capture("deleted", "AFTER DELETE", "old", &alone);
        if *name == "task" {
            let other = format!("{edited} AND NOT ({finished})");
            sql += &capture("updated", "AFTER UPDATE", "new", &other);
            let done = format!("{finished} AND {news}");
            sql += &capture("completed", "AFTER UPDATE", "new", &done);
        } else {
            sql += &capture("updated", "AFTER UPDATE", "new", &edited);
        }
        sql
    }
}

fn event_summary() -> String {
    format!(
        "'summary', x.summary, 'start', x.start_at, 'end', x.end_at, 'all_day', {},
         'location', x.location, 'rrule', x.rrule",
        boolean("x.all_day")
    )
}

/// JSON of a stored message, `m`: arguments of `json_object` for each level.
fn message_levels(row: &str) -> [String; 3] {
    let people = |kind: &str| {
        format!(
            "(SELECT json_group_array(json_object('name', a.name, 'email', a.email))
              FROM message_addresses a WHERE a.message_id = m.id AND a.kind = '{kind}')"
        )
    };
    let flags = ["seen", "flagged", "answered", "draft"]
        .map(|f| format!("'{f}', {}", boolean(&format!("m.{f}"))))
        .join(", ");
    [
        format!(
            "'id', m.id, 'folder_id', m.folder_id, 'message_id', m.message_id, 'date', m.date,
             'flags', json_object({flags})"
        ),
        format!(
            "'subject', m.subject,
             'from', json(iif(m.from_email IS NULL, 'null',
                              json_object('name', m.from_name, 'email', m.from_email))),
             'to', json({}), 'cc', json({}),
             'attachments', json((SELECT json_group_array(json_object('filename', t.filename,
                 'content_type', t.content_type, 'size', t.size))
                 FROM attachments t WHERE t.message_id = m.id))",
            people("to"),
            people("cc")
        ),
        format!(
            "'text', (SELECT substr(b.text, 1, {MAX_TEXT}) FROM message_bodies b
                      WHERE b.message_id = m.id)"
        ),
    ]
    .map(|s| s.replace("m.", &format!("{row}.")))
}

/// All the triggers. Events that are not here are queued with `Store::emit_webhook`.
fn triggers() -> String {
    // Whatever is inserted in this view ends up, once for each webhook that asked for it, in the
    // queue. The program itself and the news belong to no account; the rest of what is only here
    // is left out when the webhook is limited to some accounts.
    let account = |level: &str| {
        let more = |column: &str| match level {
            "minimal" => String::new(),
            _ => format!(", '{column}', a.{column}"),
        };
        format!(
            "COALESCE((SELECT json_object('kind', 'mail', 'id', a.id{}) FROM accounts a
                       WHERE a.id = new.account_id),
                      (SELECT json_object('kind', 'dav', 'id', a.id{}) FROM dav_accounts a
                       WHERE a.id = new.dav_account_id), 'null')",
            more("email"),
            more("name")
        )
    };
    let (anonymous, named) = (account("minimal"), account("summary"));
    let mut sql = format!(
        "CREATE TEMP VIEW webhook_emit AS SELECT NULL AS event, NULL AS account_id,
             NULL AS dav_account_id, NULL AS minimal, NULL AS summary, NULL AS full_text;
         CREATE TEMP TRIGGER webhook_queue INSTEAD OF INSERT ON webhook_emit BEGIN
             INSERT INTO webhook_deliveries
                 (webhook_id, message_id, event, payload, created_at, next_at)
             SELECT w.id, 'msg_' || lower(hex(randomblob(16))), new.event,
                 json_object('type', new.event, 'timestamp', {NOW},
                     'account', json(iif(w.detail = 'minimal', {anonymous}, {named})),
                     'data', json(CASE w.detail
                         WHEN 'minimal' THEN json_patch('{{}}', new.minimal)
                         WHEN 'summary' THEN json_patch(json_patch('{{}}', new.minimal), new.summary)
                         ELSE json_patch(json_patch(json_patch('{{}}', new.minimal), new.summary),
                                         new.full_text) END)),
                 {NOW}, {NOW}
             FROM webhooks w
             WHERE w.enabled
               AND EXISTS (SELECT 1 FROM json_each(w.events) e WHERE e.value = new.event)
               AND (w.all_accounts OR new.event LIKE 'app.%' OR new.event LIKE 'news.%'
                    OR EXISTS (SELECT 1 FROM webhook_accounts a WHERE a.webhook_id = w.id
                               AND a.account_id IN (new.account_id, (SELECT d.mail_account_id
                                   FROM dav_accounts d WHERE d.id = new.dav_account_id)))
                    OR EXISTS (SELECT 1 FROM webhook_dav_accounts a WHERE a.webhook_id = w.id
                               AND a.dav_account_id = new.dav_account_id));
         END;"
    );

    let event_fields = event_summary();
    sql += &Item {
        name: "event",
        table: "events",
        collection: "calendars",
        key: "calendar_id",
        columns: &[
            "calendar_id",
            "summary",
            "description",
            "location",
            "start_at",
            "end_at",
            "all_day",
            "rrule",
        ],
        summary: &event_fields,
        full: "'description', x.description",
    }
    .sql();
    sql += &Item {
        name: "task",
        table: "tasks",
        collection: "calendars",
        key: "calendar_id",
        columns: &[
            "calendar_id",
            "summary",
            "description",
            "due_at",
            "all_day",
            "priority",
            "status",
            "percent",
            "parent_uid",
            "depends_on",
            "labels",
        ],
        summary: &task_summary(),
        full: "'description', x.description",
    }
    .sql();
    sql += &Item {
        name: "contact",
        table: "contacts",
        collection: "address_books",
        key: "address_book_id",
        columns: &[
            "address_book_id",
            "full_name",
            "emails",
            "phones",
            "organization",
            "notes",
            "categories",
            "custom",
        ],
        summary: &format!(
            "'full_name', x.full_name, 'emails', {}, 'organization', x.organization",
            list("x.emails")
        ),
        full: &format!("'phones', {}, 'notes', x.notes", list("x.phones")),
    }
    .sql();

    let owner = "(SELECT account_id FROM folders WHERE id = new.folder_id)";
    let [minimal, summary, full] = message_levels("new");
    let message = |event, on, when| {
        Capture {
            event,
            on,
            when,
            account: owner,
            dav_account: "NULL",
            minimal: &minimal,
            summary: &summary,
            full: &full,
        }
        .sql()
    };
    let flags = changed(&["seen", "flagged", "answered"]);
    sql += &message("mail.updated", "AFTER UPDATE OF seen, flagged, answered ON messages", &flags);
    sql += &message(
        "mail.returned",
        "AFTER UPDATE OF returned_at ON messages",
        "new.returned_at IS NOT NULL AND old.returned_at IS NOT new.returned_at",
    );
    sql += &Capture {
        event: "mail.no_reply",
        on: "AFTER UPDATE OF notified ON follow_ups",
        when: "new.notified AND NOT old.notified",
        account: "new.account_id",
        dav_account: "NULL",
        minimal: "'message_id', new.message_id, 'sent_at', new.sent_at, 'due_at', new.due_at",
        summary: "'subject', new.subject,
                  'to', json(iif(json_valid(new.recipients), new.recipients, '[]'))",
        full: "",
    }
    .sql();
    // The first check of a feed brings everything there was.
    sql += &Capture {
        event: "news.received",
        on: "AFTER INSERT ON feed_items",
        when: "NOT new.deleted AND EXISTS (SELECT 1 FROM feed_items i
               WHERE i.feed_id = new.feed_id AND i.fetched_at < new.fetched_at)",
        account: "NULL",
        dav_account: "NULL",
        minimal: "'id', new.id, 'feed_id', new.feed_id, 'published', new.published",
        summary: "'title', new.title, 'link', new.link, 'author', new.author,
                  'feed', (SELECT COALESCE(NULLIF(f.custom_title, ''), NULLIF(f.title, ''), f.url) FROM feeds f
                           WHERE f.id = new.feed_id)",
        full: &format!("'content', substr(new.content, 1, {MAX_TEXT})"),
    }
    .sql();
    for (event, on, row) in [
        ("account.added", "AFTER INSERT ON accounts", "new"),
        // Before, while it is still known which webhooks were for it.
        ("account.removed", "BEFORE DELETE ON accounts", "old"),
    ] {
        sql += &Capture {
            event,
            on,
            when: "1",
            account: &format!("{row}.id"),
            dav_account: "NULL",
            minimal: &format!("'id', {row}.id"),
            summary: &format!("'email', {row}.email, 'display_name', {row}.display_name"),
            full: "",
        }
        .sql();
    }
    sql
}

fn task_summary() -> String {
    format!(
        "'summary', x.summary, 'due', x.due_at, 'all_day', {}, 'priority', x.priority,
         'status', x.status, 'percent', x.percent, 'completed', x.completed_at",
        boolean("x.all_day")
    )
}

const SELECT: &str = "SELECT id, name, url, enabled, events, all_accounts, detail,
    last_at, last_event, last_ok, last_status, last_error,
    (SELECT count(*) FROM webhook_deliveries d WHERE d.webhook_id = webhooks.id),
    (SELECT json_group_array(account_id) FROM webhook_accounts a WHERE a.webhook_id = webhooks.id),
    (SELECT json_group_array(dav_account_id) FROM webhook_dav_accounts a
     WHERE a.webhook_id = webhooks.id)
    FROM webhooks";

fn row_to_webhook(r: &Row) -> rusqlite::Result<Webhook> {
    let json = |i: usize| r.get::<_, String>(i);
    let ids = |s: String| serde_json::from_str(&s).unwrap_or_default();
    let at: Option<DateTime<Utc>> =
        r.get::<_, Option<String>>(7)?.and_then(|s| s.parse::<DateTime<Utc>>().ok());
    let last_attempt = match at {
        None => None,
        Some(at) => Some(WebhookAttempt {
            at,
            event: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
            ok: r.get::<_, Option<bool>>(9)?.unwrap_or_default(),
            status: r.get(10)?,
            error: r.get(11)?,
        }),
    };
    let accounts = WebhookAccounts { mail: ids(json(13)?), dav: ids(json(14)?) };
    Ok(Webhook {
        id: r.get(0)?,
        webhook: NewWebhook {
            name: r.get(1)?,
            url: r.get(2)?,
            enabled: r.get(3)?,
            events: serde_json::from_str(&json(4)?).unwrap_or_default(),
            accounts: (!r.get::<_, bool>(5)?).then_some(accounts),
            detail: WebhookDetail::parse(&json(6)?).unwrap_or_default(),
        },
        pending: r.get(12)?,
        last_attempt,
    })
}

impl Store {
    pub(crate) fn watch_for_webhooks(&self) -> Result<()> {
        Ok(self.conn.execute_batch(&triggers())?)
    }

    /// Calls `f` whenever there is something new to send. It must return at once and not use the
    /// database.
    pub fn on_webhook_queued(&mut self, f: impl Fn() + Send + 'static) -> Result<()> {
        let hook = move |action, _: &str, table: &str, _| {
            if action == rusqlite::hooks::Action::SQLITE_INSERT && table == "webhook_deliveries" {
                f();
            }
        };
        Ok(self.conn.update_hook(Some(hook))?)
    }

    // ---------- Settings ----------

    pub fn webhooks(&self) -> Result<Vec<Webhook>> {
        let mut st = self.conn.prepare(&format!("{SELECT} ORDER BY id"))?;
        let rows = st.query_map([], row_to_webhook)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn webhook(&self, id: i64) -> Result<Webhook> {
        self.conn
            .query_row(&format!("{SELECT} WHERE id = ?1"), [id], row_to_webhook)
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn webhook_secret(&self, id: i64) -> Result<String> {
        self.conn
            .query_row("SELECT secret FROM webhooks WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotFound)
    }

    /// `w` must be checked already. `token`: the API token it is done with, if any.
    pub fn add_webhook(&self, w: &NewWebhook, secret: &str, token: Option<i64>) -> Result<Webhook> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO webhooks (name, url, secret, enabled, events, all_accounts, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                w.name,
                w.url,
                secret,
                w.enabled,
                serde_json::json!(w.events).to_string(),
                w.accounts.is_none(),
                w.detail.as_str(),
            ],
        )?;
        let id = tx.last_insert_rowid();
        self.save_webhook_accounts(id, w)?;
        self.link_webhook_token(id, token)?;
        tx.commit()?;
        self.webhook(id)
    }

    /// Changes the webhook. What was waiting is discarded if it might not fit what is now asked
    /// for; with only another name or address, it is tried again right away.
    pub fn update_webhook(&self, id: i64, w: &NewWebhook, token: Option<i64>) -> Result<Webhook> {
        let old = self.webhook(id)?.webhook;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE webhooks SET name = ?2, url = ?3, enabled = ?4, events = ?5,
                 all_accounts = ?6, detail = ?7 WHERE id = ?1",
            params![
                id,
                w.name,
                w.url,
                w.enabled,
                serde_json::json!(w.events).to_string(),
                w.accounts.is_none(),
                w.detail.as_str(),
            ],
        )?;
        self.save_webhook_accounts(id, w)?;
        self.link_webhook_token(id, token)?;
        let same = NewWebhook { name: old.name.clone(), url: old.url.clone(), ..w.clone() } == old;
        if same && w.enabled {
            tx.execute(
                &format!("UPDATE webhook_deliveries SET next_at = {NOW} WHERE webhook_id = ?1"),
                [id],
            )?;
        } else {
            tx.execute("DELETE FROM webhook_deliveries WHERE webhook_id = ?1", [id])?;
        }
        tx.commit()?;
        self.webhook(id)
    }

    /// Turns it off and discards what was waiting.
    pub fn disable_webhook(&self, id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("UPDATE webhooks SET enabled = 0 WHERE id = ?1", [id])?;
        tx.execute("DELETE FROM webhook_deliveries WHERE webhook_id = ?1", [id])?;
        Ok(tx.commit()?)
    }

    fn link_webhook_token(&self, id: i64, token: Option<i64>) -> Result<()> {
        if let Some(token) = token {
            // Fails if it has just been revoked.
            self.conn.execute(
                "INSERT INTO webhook_tokens VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                [id, token],
            )?;
        }
        Ok(())
    }

    /// Turns off the webhooks that a token created or changed, and discards what was waiting.
    pub(crate) fn stop_token_webhooks(&self, token: i64) -> Result<()> {
        let its = "(SELECT webhook_id FROM webhook_tokens WHERE token_id = ?1)";
        self.conn
            .execute(&format!("UPDATE webhooks SET enabled = 0 WHERE id IN {its}"), [token])?;
        self.conn.execute(
            &format!("DELETE FROM webhook_deliveries WHERE webhook_id IN {its}"),
            [token],
        )?;
        Ok(())
    }

    fn save_webhook_accounts(&self, id: i64, w: &NewWebhook) -> Result<()> {
        let chosen = w.accounts.clone().unwrap_or_default();
        for (table, column, source, ids) in [
            ("webhook_accounts", "account_id", "accounts", chosen.mail),
            ("webhook_dav_accounts", "dav_account_id", "dav_accounts", chosen.dav),
        ] {
            self.conn.execute(&format!("DELETE FROM {table} WHERE webhook_id = ?1"), [id])?;
            for account in ids {
                let sql = format!(
                    "INSERT OR IGNORE INTO {table} (webhook_id, {column})
                     SELECT ?1, id FROM {source} WHERE id = ?2"
                );
                let exists = format!("SELECT 1 FROM {source} WHERE id = ?1");
                if !self.conn.prepare(&exists)?.exists([account])? {
                    return Err(Error::Invalid(rustlook_i18n::trf!(
                        "the account {id} does not exist",
                        id = account
                    )));
                }
                self.conn.execute(&sql, [id, account])?;
            }
        }
        Ok(())
    }

    pub fn delete_webhook(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM webhooks WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    // ---------- Events ----------

    /// Queues an event for the webhooks that asked for it.
    pub fn emit_webhook(&self, event: &str, from: WebhookSource, d: &WebhookData) -> Result<()> {
        let (mail, dav) = match from {
            WebhookSource::Local => (None, None),
            WebhookSource::Mail(id) => (Some(id), None),
            WebhookSource::Dav(id) => (None, Some(id)),
        };
        let json = |v: &serde_json::Value| if v.is_object() { v.to_string() } else { "{}".into() };
        self.conn.execute(
            "INSERT INTO webhook_emit VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![event, mail, dav, json(&d.minimal), json(&d.summary), json(&d.full)],
        )?;
        Ok(())
    }

    /// Queues an event about a stored message.
    pub fn emit_message_webhook(&self, event: &str, message_id: i64) -> Result<()> {
        let [minimal, summary, full] = message_levels("m");
        self.conn.execute(
            &format!(
                "INSERT INTO webhook_emit SELECT ?1, f.account_id, NULL, json_object({minimal}),
                     json_object({summary}), json_object({full})
                 FROM messages m JOIN folders f ON f.id = m.folder_id WHERE m.id = ?2"
            ),
            params![event, message_id],
        )?;
        Ok(())
    }

    /// Queues `event.reminder` for an occurrence of an event.
    pub fn emit_reminder_webhook(
        &self,
        event_id: i64,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<()> {
        let summary = event_summary().replace("x.start_at", "?2").replace("x.end_at", "?3");
        self.conn.execute(
            &format!(
                "INSERT INTO webhook_emit SELECT 'event.reminder', c.account_id, c.dav_account_id,
                     json_object('id', x.id, 'calendar_id', x.calendar_id, 'uid', x.uid,
                                 'start', ?2),
                     json_object({summary}), json_object('description', x.description)
                 FROM events x JOIN calendars c ON c.id = x.calendar_id WHERE x.id = ?1"
            ),
            params![event_id, crate::pim::ts(start), crate::pim::ts(end)],
        )?;
        Ok(())
    }

    /// Queues `task.due`.
    pub fn emit_task_due_webhook(&self, task_id: i64) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO webhook_emit SELECT 'task.due', c.account_id, c.dav_account_id,
                     json_object('id', x.id, 'calendar_id', x.calendar_id, 'uid', x.uid,
                                 'due', x.due_at),
                     json_object({}), json_object('description', x.description)
                 FROM tasks x JOIN calendars c ON c.id = x.calendar_id WHERE x.id = ?1",
                task_summary()
            ),
            [task_id],
        )?;
        Ok(())
    }

    // ---------- Queue ----------

    /// Webhooks with something to send now.
    pub fn webhooks_due(&self, now: DateTime<Utc>) -> Result<Vec<i64>> {
        let mut st = self
            .conn
            .prepare("SELECT DISTINCT webhook_id FROM webhook_deliveries WHERE next_at <= ?1")?;
        Ok(st.query_map([ts(now)], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// When the first of those that are not due yet has to be sent.
    pub fn next_webhook_after(&self, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>> {
        let next: Option<String> = self.conn.query_row(
            "SELECT min(next_at) FROM webhook_deliveries WHERE next_at > ?1",
            [ts(now)],
            |r| r.get(0),
        )?;
        Ok(next.and_then(|s| s.parse().ok()))
    }

    /// The oldest one that has to be sent now.
    pub fn next_delivery(
        &self,
        webhook_id: i64,
        now: DateTime<Utc>,
    ) -> Result<Option<WebhookDelivery>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, message_id, event, payload, attempts FROM webhook_deliveries
                 WHERE webhook_id = ?1 AND next_at <= ?2 ORDER BY id LIMIT 1",
                params![webhook_id, ts(now)],
                |r| {
                    Ok(WebhookDelivery {
                        id: r.get(0)?,
                        message_id: r.get(1)?,
                        event: r.get(2)?,
                        payload: r.get(3)?,
                        attempts: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn set_webhook_attempt(&self, id: i64, a: &WebhookAttempt) -> Result<()> {
        self.conn.execute(
            "UPDATE webhooks SET last_at = ?2, last_event = ?3, last_ok = ?4, last_status = ?5,
                 last_error = ?6 WHERE id = ?1",
            params![id, ts(a.at), a.event, a.ok, a.status, a.error],
        )?;
        Ok(())
    }

    /// It has arrived, or it will not be tried again.
    pub fn delete_delivery(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM webhook_deliveries WHERE id = ?1", [id])?;
        Ok(())
    }

    /// It will be tried again at `next`. The others of the same webhook wait until `rest`, since
    /// the server is probably not working.
    pub fn delay_delivery(
        &self,
        webhook_id: i64,
        id: i64,
        next: DateTime<Utc>,
        rest: DateTime<Utc>,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE webhook_deliveries SET next_at = ?2 WHERE webhook_id = ?1 AND next_at < ?2",
            params![webhook_id, ts(rest)],
        )?;
        tx.execute(
            "UPDATE webhook_deliveries SET attempts = attempts + 1, next_at = ?2 WHERE id = ?1",
            params![id, ts(next)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Discards what has been waiting since before `before`. Returns how many.
    pub fn purge_deliveries(&self, before: DateTime<Utc>) -> Result<usize> {
        Ok(self
            .conn
            .execute("DELETE FROM webhook_deliveries WHERE created_at < ?1", [ts(before)])?)
    }
}

#[cfg(test)]
#[path = "webhooks_tests.rs"]
mod tests;
