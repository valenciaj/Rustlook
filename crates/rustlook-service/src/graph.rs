// SPDX-License-Identifier: GPL-3.0-or-later
//! Microsoft 365 calendar and contacts over Microsoft Graph.
//!
//! Works the same as CalDAV/CardDAV: `href` is the Graph id and `etag` its
//! `@odata.etag`. Contacts go to the main folder ("Contacts").

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, Utc};
use rustlook_core::{MAX_REMINDER_MINUTES, Reminder, photo};
use rustlook_dav::ical::{IcalEvent, IcalTodo};
use rustlook_dav::vcard::Card;
use rustlook_dav::{Collection, Kind};
use rustlook_i18n::tr;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Local id of the main contacts folder.
pub const CONTACTS: &str = "contacts";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", tr("Microsoft Graph: no permission"))]
    Auth,
    #[error("{}", tr("Microsoft Graph: changed on the server"))]
    Conflict,
    #[error("Microsoft Graph: {0}")]
    Other(String),
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Error::Other(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Graph {
    http: reqwest::Client,
    base: String,
    token: String,
}

const EVENT_FIELDS: &str = "id,iCalUId,subject,body,location,start,end,isAllDay,recurrence,type,\
    isReminderOn,reminderMinutesBeforeStart,lastModifiedDateTime";
const CONTACT_FIELDS: &str = "id,displayName,emailAddresses,businessPhones,homePhones,\
    mobilePhone,companyName,personalNotes,categories,lastModifiedDateTime";

async fn check(resp: reqwest::Response) -> Result<Value> {
    let status = resp.status();
    if status.is_success() {
        let text = resp.text().await?;
        return Ok(if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        });
    }
    Err(match status.as_u16() {
        401 | 403 => Error::Auth,
        409 | 412 => Error::Conflict,
        _ => Error::Other(format!("{status}: {}", resp.text().await.unwrap_or_default())),
    })
}

impl Graph {
    /// `base`: `https://graph.microsoft.com` (or a test server).
    pub fn new(base: &str, token: String) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
            base: base.trim_end_matches('/').to_string(),
            token,
        }
    }

    fn req(&self, m: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let url = if path.starts_with("http") {
            path.to_string()
        } else {
            format!("{}/v1.0{path}", self.base)
        };
        self.http
            .request(m, url)
            .bearer_auth(&self.token)
            .header("Prefer", "outlook.timezone=\"UTC\"")
    }

    /// Every page of a list (`@odata.nextLink`).
    async fn all(&self, path: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = Some(path.to_string());
        while let Some(p) = next {
            let v = check(self.req(reqwest::Method::GET, &p).send().await?).await?;
            if let Some(items) = v["value"].as_array() {
                out.extend(items.iter().cloned());
            }
            next = v["@odata.nextLink"].as_str().map(str::to_string);
        }
        Ok(out)
    }

    pub async fn collections(&self) -> Result<Vec<Collection>> {
        let mut out: Vec<Collection> = self
            .all("/me/calendars?$select=id,name,hexColor,canEdit")
            .await?
            .into_iter()
            .filter_map(|c| {
                Some(Collection {
                    url: c["id"].as_str()?.to_string(),
                    kind: Kind::Calendar,
                    name: c["name"].as_str().unwrap_or(tr("Calendar")).to_string(),
                    color: c["hexColor"].as_str().filter(|h| h.len() == 7).map(str::to_string),
                    events: true,
                    // Microsoft's tasks live in To Do, not in the calendar.
                    tasks: false,
                    version: None,
                    token: None,
                })
            })
            .collect();
        out.push(Collection {
            url: CONTACTS.into(),
            kind: Kind::AddressBook,
            name: tr("Contacts").into(),
            color: None,
            events: false,
            tasks: false,
            version: None,
            token: None,
        });
        Ok(out)
    }

    /// Id and etag of every item in a collection, without its content.
    pub async fn versions(&self, kind: Kind, collection: &str) -> Result<Vec<Listed>> {
        let path = match kind {
            Kind::Calendar => format!("/me/calendars/{collection}/events?$select=id&$top=1000"),
            Kind::AddressBook => "/me/contacts?$select=id&$top=1000".to_string(),
        };
        let items = self.all(&path).await?;
        Ok(items
            .iter()
            .filter_map(|v| {
                let etag = v["@odata.etag"].as_str().unwrap_or("");
                Some((v["id"].as_str()?.to_string(), etag.to_string(), None, None))
            })
            .collect())
    }

    /// One item. `None` if it no longer exists.
    pub async fn get(&self, kind: Kind, id: &str) -> Result<Option<Listed>> {
        let path = match kind {
            Kind::Calendar => format!("/me/events/{id}?$select={EVENT_FIELDS}"),
            Kind::AddressBook => format!("/me/contacts/{id}?$select={CONTACT_FIELDS}"),
        };
        let resp = self.req(reqwest::Method::GET, &path).send().await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(listed(kind, &check(resp).await?))
    }

    /// Items of a collection.
    pub async fn list(&self, kind: Kind, collection: &str) -> Result<Vec<Listed>> {
        let items = match kind {
            Kind::Calendar => {
                self.all(&format!(
                    "/me/calendars/{collection}/events?$select={EVENT_FIELDS}&$top=100"
                ))
                .await?
            }
            Kind::AddressBook => {
                self.all(&format!("/me/contacts?$select={CONTACT_FIELDS}&$top=100")).await?
            }
        };
        Ok(items.iter().filter_map(|v| listed(kind, v)).collect())
    }

    /// Pictures of these contacts: `Some(None)` if they have none, and nothing about those that
    /// could not be known.
    pub async fn photos(&self, ids: &[String]) -> Result<HashMap<String, Option<Vec<u8>>>> {
        let mut out = HashMap::new();
        // Outlook serves at most four requests at once for the same mailbox.
        for ids in ids.chunks(4) {
            let requests: Vec<Value> = ids
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    let url = format!("/me/contacts/{id}/photo/$value");
                    json!({"id": i.to_string(), "method": "GET", "url": url})
                })
                .collect();
            let body = json!({ "requests": requests });
            let v =
                check(self.req(reqwest::Method::POST, "/$batch").json(&body).send().await?).await?;
            for r in v["responses"].as_array().into_iter().flatten() {
                let id = r["id"].as_str().and_then(|i| ids.get(i.parse::<usize>().ok()?));
                let Some(id) = id else { continue };
                match r["status"].as_u64() {
                    Some(200) => {
                        let data = r["body"].as_str().and_then(|b| STANDARD.decode(b).ok());
                        let data = data.filter(|d| photo::media_type(d).is_some());
                        out.insert(id.clone(), data);
                    }
                    Some(404) => {
                        out.insert(id.clone(), None);
                    }
                    status => tracing::warn!(?status, "could not read the picture of a contact"),
                }
            }
        }
        Ok(out)
    }

    pub async fn put_photo(&self, id: &str, data: Vec<u8>) -> Result<()> {
        let kind = photo::media_type(&data).unwrap_or("image/jpeg");
        let req = self.req(reqwest::Method::PUT, &format!("/me/contacts/{id}/photo/$value"));
        check(req.header("Content-Type", kind).body(data).send().await?).await.map(|_| ())
    }

    /// Creates (without `id`) or changes an item. Returns `(id, etag)`.
    pub async fn put(
        &self,
        collection: &str,
        id: Option<&str>,
        etag: Option<&str>,
        item: &Item,
    ) -> Result<(String, Option<String>)> {
        let (body, coll_path, item_path) = match item {
            Item::Event(e) => {
                let body = match id {
                    None => event_to_graph(e),
                    Some(id) => {
                        let path = format!("/me/events/{id}?$select={EVENT_FIELDS}");
                        let resp = self.req(reqwest::Method::GET, &path).send().await?;
                        // Deleted there: the listing will say so.
                        if resp.status() == reqwest::StatusCode::NOT_FOUND {
                            return Err(Error::Conflict);
                        }
                        let now = check(resp).await?;
                        let version = now["@odata.etag"].as_str();
                        if etag.is_some_and(|e| !e.is_empty() && version != Some(e)) {
                            return Err(Error::Conflict);
                        }
                        let changes = event_changes(&now, e);
                        if changes.as_object().is_some_and(|c| c.is_empty()) {
                            return Ok((id.to_string(), version.map(str::to_string)));
                        }
                        changes
                    }
                };
                (body, format!("/me/calendars/{collection}/events"), "/me/events")
            }
            Item::Card(c) => (card_to_graph(c), "/me/contacts".to_string(), "/me/contacts"),
            Item::Todo(_) => {
                return Err(Error::Other(tr("tasks do not go in the calendar").into()));
            }
        };
        let req = match id {
            None => self.req(reqwest::Method::POST, &coll_path),
            Some(id) => {
                let r = self.req(reqwest::Method::PATCH, &format!("{item_path}/{id}"));
                match etag.filter(|e| !e.is_empty()) {
                    Some(e) => r.header("If-Match", e),
                    None => r,
                }
            }
        };
        let resp = req.json(&body).send().await?;
        // Deleted there: the listing will say so.
        if id.is_some() && resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(Error::Conflict);
        }
        let v = check(resp).await?;
        let new_id = v["id"].as_str().map(str::to_string).or(id.map(str::to_string));
        let new_id = new_id.ok_or_else(|| Error::Other(tr("response without id").into()))?;
        Ok((new_id, v["@odata.etag"].as_str().map(str::to_string)))
    }

    pub async fn delete(&self, kind: Kind, id: &str, etag: Option<&str>) -> Result<()> {
        let path = match kind {
            Kind::Calendar => format!("/me/events/{id}"),
            Kind::AddressBook => format!("/me/contacts/{id}"),
        };
        let mut req = self.req(reqwest::Method::DELETE, &path);
        if let Some(e) = etag.filter(|e| !e.is_empty()) {
            req = req.header("If-Match", e);
        }
        let resp = req.send().await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        check(resp).await.map(|_| ())
    }
}

/// Resource of a collection: `(href, etag, data if already included, when it changed there)`.
pub type Listed = (String, String, Option<Item>, Option<DateTime<Utc>>);

fn listed(kind: Kind, v: &Value) -> Option<Listed> {
    let id = v["id"].as_str()?.to_string();
    let etag = v["@odata.etag"].as_str().unwrap_or("").to_string();
    let item = match kind {
        Kind::Calendar => event_from_graph(v).map(Item::Event),
        Kind::AddressBook => Some(Item::Card(card_from_graph(v))),
    };
    let modified = v["lastModifiedDateTime"].as_str().and_then(|m| m.parse().ok());
    Some((id, etag, item, modified))
}

/// Event or contact, already in the common format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Event(IcalEvent),
    Card(Card),
    /// CalDAV only: Graph does not store tasks in the calendar.
    Todo(IcalTodo),
}

fn parse_graph_time(v: &Value) -> Option<DateTime<Utc>> {
    let s = v["dateTime"].as_str()?;
    let s = s.split('.').next()?;
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok().map(|d| d.and_utc())
}

/// Day of an all-day event. Graph gives it as midnight in the event's zone converted to UTC:
/// it is rounded to the nearest day.
fn round_day(d: DateTime<Utc>) -> DateTime<Utc> {
    (d + Duration::hours(12)).date_naive().and_hms_opt(0, 0, 0).unwrap_or_default().and_utc()
}

const DAYS: [(&str, &str); 7] = [
    ("monday", "MO"),
    ("tuesday", "TU"),
    ("wednesday", "WE"),
    ("thursday", "TH"),
    ("friday", "FR"),
    ("saturday", "SA"),
    ("sunday", "SU"),
];
const INDEX: [(&str, i32); 5] =
    [("first", 1), ("second", 2), ("third", 3), ("fourth", 4), ("last", -1)];

/// Graph's `recurrence` → RRULE. `None` if it does not recur or is not understood.
pub fn rrule_from_graph(r: &Value) -> Option<String> {
    let p = &r["pattern"];
    let interval = p["interval"].as_u64().unwrap_or(1).max(1);
    let days: Vec<&str> = p["daysOfWeek"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| d.as_str())
                .filter_map(|d| DAYS.iter().find(|(n, _)| *n == d).map(|(_, c)| *c))
                .collect()
        })
        .unwrap_or_default();
    let index = p["index"].as_str().and_then(|i| INDEX.iter().find(|(n, _)| *n == i)).map(|x| x.1);
    let by_rel = || {
        let n = index.unwrap_or(1);
        days.iter().map(|d| format!("{n}{d}")).collect::<Vec<_>>().join(",")
    };
    let mut parts = match p["type"].as_str()? {
        "daily" => vec!["FREQ=DAILY".to_string()],
        "weekly" => vec!["FREQ=WEEKLY".into(), format!("BYDAY={}", days.join(","))],
        "absoluteMonthly" => {
            vec!["FREQ=MONTHLY".into(), format!("BYMONTHDAY={}", p["dayOfMonth"].as_u64()?)]
        }
        "relativeMonthly" => vec!["FREQ=MONTHLY".into(), format!("BYDAY={}", by_rel())],
        "absoluteYearly" => vec![
            "FREQ=YEARLY".into(),
            format!("BYMONTH={}", p["month"].as_u64()?),
            format!("BYMONTHDAY={}", p["dayOfMonth"].as_u64()?),
        ],
        "relativeYearly" => {
            vec![
                "FREQ=YEARLY".into(),
                format!("BYMONTH={}", p["month"].as_u64()?),
                format!("BYDAY={}", by_rel()),
            ]
        }
        _ => return None,
    };
    if parts.iter().any(|x| x == "BYDAY=") {
        return None;
    }
    if interval > 1 {
        parts.push(format!("INTERVAL={interval}"));
    }
    let range = &r["range"];
    match range["type"].as_str() {
        Some("numbered") => parts.push(format!("COUNT={}", range["numberOfOccurrences"].as_u64()?)),
        Some("endDate") => {
            let d = NaiveDate::parse_from_str(range["endDate"].as_str()?, "%Y-%m-%d").ok()?;
            parts.push(format!("UNTIL={}T235959Z", d.format("%Y%m%d")));
        }
        _ => {}
    }
    Some(parts.join(";"))
}

/// RRULE → Graph's `recurrence`. `None` if it uses something Graph does not support.
pub fn rrule_to_graph(rrule: &str, start: NaiveDate) -> Option<Value> {
    let mut f: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for part in rrule.split(';') {
        let (k, v) = part.split_once('=')?;
        f.insert(k.trim().to_ascii_uppercase(), v.trim().to_ascii_uppercase());
    }
    let interval: u64 = f.get("INTERVAL").map(|i| i.parse().ok()).unwrap_or(Some(1))?;
    // BYDAY can carry a leading number (2TU, -1FR).
    let mut days = Vec::new();
    let mut index = None;
    if let Some(b) = f.get("BYDAY") {
        for d in b.split(',') {
            let code = &d[d.len().saturating_sub(2)..];
            let n = &d[..d.len().saturating_sub(2)];
            days.push(DAYS.iter().find(|(_, c)| *c == code)?.0);
            if !n.is_empty() {
                let n: i32 = n.parse().ok()?;
                index = Some(INDEX.iter().find(|(_, i)| *i == n)?.0);
            }
        }
    }
    let wd = |d: NaiveDate| DAYS[d.weekday().num_days_from_monday() as usize].0;
    let pattern = match f.get("FREQ")?.as_str() {
        "DAILY" => json!({"type": "daily", "interval": interval}),
        "WEEKLY" => {
            let d = if days.is_empty() { vec![wd(start)] } else { days };
            json!({"type": "weekly", "interval": interval, "daysOfWeek": d, "firstDayOfWeek": "monday"})
        }
        "MONTHLY" => match index {
            Some(i) => {
                json!({"type": "relativeMonthly", "interval": interval, "daysOfWeek": days, "index": i})
            }
            None => json!({"type": "absoluteMonthly", "interval": interval,
                "dayOfMonth": f.get("BYMONTHDAY").map(|d| d.parse::<u32>().ok()).unwrap_or(Some(start.day()))?}),
        },
        "YEARLY" => {
            let month =
                f.get("BYMONTH").map(|d| d.parse::<u32>().ok()).unwrap_or(Some(start.month()))?;
            match index {
                Some(i) => json!({"type": "relativeYearly", "interval": interval, "month": month,
                    "daysOfWeek": days, "index": i}),
                None => json!({"type": "absoluteYearly", "interval": interval, "month": month,
                    "dayOfMonth": f.get("BYMONTHDAY").map(|d| d.parse::<u32>().ok()).unwrap_or(Some(start.day()))?}),
            }
        }
        _ => return None,
    };
    let start_s = start.format("%Y-%m-%d").to_string();
    let range = if let Some(c) = f.get("COUNT") {
        json!({"type": "numbered", "startDate": start_s, "numberOfOccurrences": c.parse::<u64>().ok()?})
    } else if let Some(u) = f.get("UNTIL") {
        let d = NaiveDate::parse_from_str(u.get(..8)?, "%Y%m%d").ok()?;
        json!({"type": "endDate", "startDate": start_s, "endDate": d.format("%Y-%m-%d").to_string()})
    } else {
        json!({"type": "noEnd", "startDate": start_s})
    };
    Some(json!({"pattern": pattern, "range": range}))
}

/// Without the fields, the default notice.
fn reminder_from_graph(v: &Value) -> Reminder {
    match (v["isReminderOn"].as_bool(), v["reminderMinutesBeforeStart"].as_i64()) {
        (Some(false), _) => Reminder::None,
        (Some(true), Some(m)) => {
            let max = i64::from(MAX_REMINDER_MINUTES);
            Reminder::Minutes(m.clamp(-max, max) as i32)
        }
        _ => Reminder::Default,
    }
}

/// Graph event → common. Single occurrences of a series are skipped.
pub fn event_from_graph(v: &Value) -> Option<IcalEvent> {
    if matches!(v["type"].as_str(), Some("occurrence" | "exception")) {
        return None;
    }
    let all_day = v["isAllDay"].as_bool().unwrap_or(false);
    let (mut start, mut end) = (parse_graph_time(&v["start"])?, parse_graph_time(&v["end"])?);
    if all_day {
        start = round_day(start);
        end = round_day(end);
    }
    let body = &v["body"];
    let description = match body["contentType"].as_str() {
        Some("html") => strip_html(body["content"].as_str().unwrap_or("")),
        _ => body["content"].as_str().unwrap_or("").to_string(),
    };
    Some(IcalEvent {
        uid: v["iCalUId"].as_str().or(v["id"].as_str())?.to_string(),
        summary: v["subject"].as_str().unwrap_or("").to_string(),
        description: description.trim().to_string(),
        location: v["location"]["displayName"].as_str().unwrap_or("").to_string(),
        start,
        end,
        all_day,
        rrule: v.get("recurrence").filter(|r| !r.is_null()).and_then(rrule_from_graph),
        reminder: reminder_from_graph(v),
    })
}

pub fn event_to_graph(e: &IcalEvent) -> Value {
    let t = |d: DateTime<Utc>| json!({"dateTime": d.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": "UTC"});
    let mut v = json!({
        "subject": e.summary,
        "body": {"contentType": "text", "content": e.description},
        "location": {"displayName": e.location},
        "start": t(e.start),
        "end": t(e.end),
        "isAllDay": e.all_day,
        "recurrence": Value::Null,
    });
    if let Some(r) = e.rrule.as_deref().and_then(|r| rrule_to_graph(r, e.start.date_naive())) {
        v["recurrence"] = r;
    }
    match e.reminder {
        // Left as the server has it (or its own default, if the event is new).
        Reminder::Default => {}
        Reminder::None => v["isReminderOn"] = json!(false),
        Reminder::Minutes(m) => {
            v["isReminderOn"] = json!(true);
            v["reminderMinutesBeforeStart"] = json!(m);
        }
    }
    v
}

/// What has to be sent for the event `now` of the server to be like `e`. The rest is left out:
/// writing it again would lose the format of the description (and with it the link of a Teams
/// meeting), the address of the place, or the days of a series changed on their own.
fn event_changes(now: &Value, e: &IcalEvent) -> Value {
    let mut v = event_to_graph(e);
    let (Some(old), Some(fields)) = (event_from_graph(now), v.as_object_mut()) else { return v };
    let mut same: Vec<&str> = Vec::new();
    let mut keep = |equal: bool, names: &[&'static str]| {
        if equal {
            same.extend(names);
        }
    };
    keep(old.summary == e.summary, &["subject"]);
    keep(old.description == e.description, &["body"]);
    keep(old.location == e.location, &["location"]);
    let times = (old.start, old.end, old.all_day) == (e.start, e.end, e.all_day);
    keep(times, &["start", "end", "isAllDay"]);
    // The rule carries the day it starts. One that cannot be read or said in the way of the other
    // program stays as it was: only a rule that has been removed here is removed there.
    let same_rule = old.rrule == e.rrule;
    let same_day = old.start.date_naive() == e.start.date_naive();
    let unsaid = fields["recurrence"].is_null() && (same_rule || e.rrule.is_some());
    keep(same_rule && same_day || unsaid, &["recurrence"]);
    keep(old.reminder == e.reminder, &["isReminderOn", "reminderMinutesBeforeStart"]);
    fields.retain(|k, _| !same.contains(&k.as_str()));
    v
}

pub fn card_from_graph(v: &Value) -> Card {
    let strs = |k: &str| -> Vec<String> {
        v[k].as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str()).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let mut phones = strs("businessPhones");
    phones.extend(v["mobilePhone"].as_str().map(str::to_string));
    phones.extend(strs("homePhones"));
    phones.retain(|p| !p.trim().is_empty());
    Card {
        uid: v["id"].as_str().unwrap_or("").to_string(),
        full_name: v["displayName"].as_str().unwrap_or("").to_string(),
        emails: v["emailAddresses"]
            .as_array()
            .map(|a| a.iter().filter_map(|e| e["address"].as_str()).map(str::to_string).collect())
            .unwrap_or_default(),
        phones,
        organization: v["companyName"].as_str().unwrap_or("").to_string(),
        notes: v["personalNotes"].as_str().unwrap_or("").to_string(),
        categories: Some(strs("categories")),
        // Graph has no place for them: they stay on this computer.
        custom: None,
        // It is asked for apart: see `Graph::photos`.
        photo: None,
    }
}

pub fn card_to_graph(c: &Card) -> Value {
    let (first, rest) = match c.full_name.trim().split_once(' ') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (c.full_name.trim().to_string(), String::new()),
    };
    let mut v = json!({
        "displayName": c.full_name,
        "givenName": first,
        "surname": rest,
        // Graph allows at most 3 addresses.
        "emailAddresses": c.emails.iter().take(3).map(|e| json!({"address": e, "name": c.full_name})).collect::<Vec<_>>(),
        "businessPhones": c.phones.iter().take(1).collect::<Vec<_>>(),
        "mobilePhone": c.phones.get(1),
        "homePhones": c.phones.iter().skip(2).collect::<Vec<_>>(),
        "companyName": c.organization,
        "personalNotes": c.notes,
    });
    if let Some(l) = &c.categories {
        v["categories"] = json!(l);
    }
    v
}

/// Text of a simple HTML body (Outlook stores the description as HTML).
fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let t = tag.trim_start_matches('/').to_ascii_lowercase();
                if t.starts_with("br") || t.starts_with("p") || t.starts_with("div") {
                    out.push('\n');
                }
            }
            c if in_tag => tag.push(c),
            c => out.push(c),
        }
    }
    let text = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&");
    text.lines().map(str::trim).collect::<Vec<_>>().join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn recurrence_both_ways() {
        let start = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(); // Tuesday
        for r in [
            "FREQ=DAILY",
            "FREQ=WEEKLY;BYDAY=TU,TH;INTERVAL=2",
            "FREQ=MONTHLY;BYMONTHDAY=15;COUNT=6",
            "FREQ=MONTHLY;BYDAY=-1FR",
            "FREQ=YEARLY;BYMONTH=12;BYMONTHDAY=15;UNTIL=20301231T235959Z",
            "FREQ=YEARLY;BYMONTH=3;BYDAY=2SU",
        ] {
            let g = rrule_to_graph(r, start).unwrap();
            assert_eq!(rrule_from_graph(&g).as_deref(), Some(r), "{g}");
        }
        // Weekly without BYDAY: the start day.
        let g = rrule_to_graph("FREQ=WEEKLY", start).unwrap();
        assert_eq!(rrule_from_graph(&g).as_deref(), Some("FREQ=WEEKLY;BYDAY=TU"));
        assert!(rrule_to_graph("FREQ=HOURLY", start).is_none());
    }

    #[test]
    fn events_and_contacts() {
        let v = json!({
            "id": "AAMk1", "iCalUId": "uid-1", "subject": "Revisión", "type": "singleInstance",
            "body": {"contentType": "html", "content": "<p>Hola&nbsp;equipo</p><br>Fin"},
            "location": {"displayName": "Sala 1"},
            "start": {"dateTime": "2026-12-18T09:00:00.0000000", "timeZone": "UTC"},
            "end": {"dateTime": "2026-12-18T10:00:00.0000000", "timeZone": "UTC"},
            "isAllDay": false, "recurrence": null
        });
        let e = event_from_graph(&v).unwrap();
        assert_eq!((e.uid.as_str(), e.description.as_str()), ("uid-1", "Hola equipo\n\nFin"));
        assert_eq!(e.start, Utc.with_ymd_and_hms(2026, 12, 18, 9, 0, 0).unwrap());
        assert_eq!(e.reminder, Reminder::Default);
        for (on, reminder) in [(true, Reminder::Minutes(30)), (false, Reminder::None)] {
            let mut r = v.clone();
            r["isReminderOn"] = json!(on);
            r["reminderMinutesBeforeStart"] = json!(30);
            let e = event_from_graph(&r).unwrap();
            assert_eq!(e.reminder, reminder);
            assert_eq!(event_to_graph(&e)["isReminderOn"], json!(on));
        }
        // All-day in Madrid (23:00 UTC the day before) → that day at 00:00 UTC.
        let mut d = v.clone();
        d["isAllDay"] = json!(true);
        d["start"]["dateTime"] = json!("2026-12-17T23:00:00.0000000");
        d["end"]["dateTime"] = json!("2026-12-18T23:00:00.0000000");
        let e = event_from_graph(&d).unwrap();
        assert_eq!(e.start, Utc.with_ymd_and_hms(2026, 12, 18, 0, 0, 0).unwrap());
        assert_eq!(e.end, Utc.with_ymd_and_hms(2026, 12, 19, 0, 0, 0).unwrap());
        // Only what is different is sent.
        let mut e = event_from_graph(&v).unwrap();
        assert_eq!(event_changes(&v, &e), json!({}));
        e.summary = "Otra".into();
        assert_eq!(event_changes(&v, &e), json!({"subject": "Otra"}));
        let mut series = v.clone();
        series["recurrence"] = rrule_to_graph("FREQ=DAILY", e.start.date_naive()).unwrap();
        let sent = |e: &IcalEvent| -> Vec<String> {
            event_changes(&series, e).as_object().unwrap().keys().cloned().collect()
        };
        let mut e = event_from_graph(&series).unwrap();
        e.start += Duration::minutes(30);
        assert_eq!(sent(&e), ["end", "isAllDay", "start"]);
        e.start += Duration::days(1);
        e.end += Duration::days(1);
        assert_eq!(sent(&e), ["end", "isAllDay", "recurrence", "start"]);
        let e = IcalEvent { rrule: None, ..event_from_graph(&series).unwrap() };
        assert_eq!(event_changes(&series, &e), json!({"recurrence": null}));
        let mut occ = v.clone();
        occ["type"] = json!("occurrence");
        assert!(event_from_graph(&occ).is_none());

        let c = Card {
            uid: "x".into(),
            full_name: "Ana López".into(),
            emails: vec!["ana@example.org".into()],
            phones: vec!["+34 600".into(), "+34 700".into()],
            organization: "ACME".into(),
            notes: "n".into(),
            categories: Some(vec!["Amigos".into()]),
            custom: None,
            photo: None,
        };
        let mut g = card_to_graph(&c);
        assert_eq!(g["givenName"], "Ana");
        g["id"] = json!("x");
        assert_eq!(card_from_graph(&g), c);
    }
}
