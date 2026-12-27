// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal WebDAV client for CalDAV and CardDAV: discover collections, list resources with
//! their ETag, download them in bulk, upload and delete.

use reqwest::{Method, StatusCode, header};
use rustlook_i18n::{tr, trf};
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", trf!("invalid URL: {0}", .0))]
    Url(String),
    #[error("{}", trf!("HTTP error: {0}", .0))]
    Http(#[from] reqwest::Error),
    #[error("{}", tr("the server rejected the username or password"))]
    Auth,
    #[error("{}", trf!("the server responded {0}", .0))]
    Status(StatusCode),
    #[error("{}", tr("the resource changed on the server (conflict)"))]
    Conflict,
    #[error("{}", trf!("invalid XML response: {0}", .0))]
    Xml(String),
}

pub type Result<T> = std::result::Result<T, Error>;

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const CARDDAV: &str = "urn:ietf:params:xml:ns:carddav";
const APPLE: &str = "http://apple.com/ns/ical/";
const CALSERVER: &str = "http://calendarserver.org/ns/";
/// Answers in parts to a single `changes` (more than this is a server going round in circles).
const MAX_PARTS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Calendar,
    AddressBook,
}

/// Remote calendar or address book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    /// Absolute URL, ending in `/`.
    pub url: String,
    pub kind: Kind,
    pub name: String,
    pub color: Option<String>,
    /// Calendar that accepts events (VEVENT). `false` for address books.
    pub events: bool,
    /// Calendar that accepts tasks (VTODO).
    pub tasks: bool,
    /// Changes whenever something in the collection does (CTag), if the server says it.
    pub version: Option<String>,
    /// To ask later only for what has changed since now (sync-token, RFC 6578).
    pub token: Option<String>,
}

/// What has changed in a collection since a sync-token.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// New or modified, without content.
    pub changed: Vec<Resource>,
    /// URLs of those that are gone.
    pub removed: Vec<String>,
    /// To continue from here next time.
    pub token: String,
}

/// Resource (event or card) with its ETag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub url: String,
    pub etag: String,
    pub data: Option<String>,
}

/// How the client identifies itself to the server.
#[derive(Clone)]
pub enum Auth {
    /// Username and password (HTTP Basic).
    Basic { user: String, password: String },
    /// OAuth 2.0 access token (Google).
    Bearer(String),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Auth::Basic { user, .. } => write!(f, "Basic({user})"),
            Auth::Bearer(_) => f.write_str("Bearer(…)"),
        }
    }
}

pub struct Client {
    http: reqwest::Client,
    base: Url,
    auth: Auth,
}

fn method(m: &str) -> Method {
    Method::from_bytes(m.as_bytes()).expect("valid HTTP method")
}

fn check(status: StatusCode) -> Result<()> {
    match status {
        s if s.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Auth),
        StatusCode::PRECONDITION_FAILED => Err(Error::Conflict),
        s => Err(Error::Status(s)),
    }
}

/// Text of a child `ns:name` (at any depth under `node`).
fn find_text<'a>(node: roxmltree::Node<'a, 'a>, ns: &str, name: &str) -> Option<&'a str> {
    node.descendants().find(|n| n.has_tag_name((ns, name))).and_then(|n| n.text())
}

fn hrefs_in<'a>(node: roxmltree::Node<'a, 'a>, ns: &str, name: &str) -> Vec<&'a str> {
    node.descendants()
        .filter(|n| n.has_tag_name((ns, name)))
        .flat_map(|n| n.descendants().filter(|h| h.has_tag_name((DAV, "href"))))
        .filter_map(|h| h.text())
        .map(str::trim)
        .collect()
}

/// `<response>` with status 200 in its propstat (or without a propstat, in multiget with 404).
fn ok_responses<'a>(
    doc: &'a roxmltree::Document<'a>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'a>> {
    doc.descendants().filter(|n| n.has_tag_name((DAV, "response"))).filter(|r| {
        let statuses: Vec<_> = r
            .children()
            .filter(|c| c.has_tag_name((DAV, "status")) || c.has_tag_name((DAV, "propstat")))
            .filter_map(|c| find_text(c, DAV, "status").or(c.text()))
            .collect();
        statuses.is_empty() || statuses.iter().any(|s| s.contains(" 200"))
    })
}

impl Client {
    /// `url`: address of the server or of the account (e.g. `https://dav.example.com/`).
    pub fn new(url: &str, user: &str, password: &str) -> Result<Self> {
        Self::with_auth(url, Auth::Basic { user: user.into(), password: password.into() })
    }

    pub fn with_auth(url: &str, auth: Auth) -> Result<Self> {
        let mut base = Url::parse(url.trim()).map_err(|_| Error::Url(url.into()))?;
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        Ok(Self {
            http: reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).build()?,
            base,
            auth,
        })
    }

    fn authed(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.auth {
            Auth::Basic { user, password } => req.basic_auth(user, Some(password)),
            Auth::Bearer(t) => req.bearer_auth(t),
        }
    }

    fn abs(&self, href: &str) -> Result<Url> {
        self.base.join(href).map_err(|_| Error::Url(href.into()))
    }

    async fn xml(&self, m: &str, url: &Url, depth: &str, body: String) -> Result<String> {
        let resp = self
            .authed(self.http.request(method(m), url.clone()))
            .header("Depth", depth)
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(body)
            .send()
            .await?;
        check(resp.status())?;
        Ok(resp.text().await?)
    }

    async fn propfind(&self, url: &Url, depth: &str, props: &str) -> Result<String> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="{CALDAV}" xmlns:r="{CARDDAV}" xmlns:a="{APPLE}" xmlns:s="{CALSERVER}"><d:prop>{props}</d:prop></d:propfind>"#
        );
        self.xml("PROPFIND", url, depth, body).await
    }

    /// Calendars and address books of the account (RFC 6764: principal → home sets → collections).
    pub async fn discover(&self) -> Result<Vec<Collection>> {
        self.discover_at(&self.base.clone()).await
    }

    /// Like `discover`, starting from several addresses (e.g. Google has one for CalDAV and
    /// another for CardDAV). Merges what is found without duplicates.
    pub async fn discover_from(&self, starts: &[&str]) -> Result<Vec<Collection>> {
        let mut out: Vec<Collection> = Vec::new();
        for s in starts {
            for c in self.discover_at(&self.abs(s)?).await? {
                if !out.iter().any(|o| o.url == c.url) {
                    out.push(c);
                }
            }
        }
        Ok(out)
    }

    async fn discover_at(&self, base: &Url) -> Result<Vec<Collection>> {
        let mut principal = base.clone();
        for start in [base.clone(), self.abs("/.well-known/caldav")?] {
            let x = match self.propfind(&start, "0", "<d:current-user-principal/>").await {
                Ok(x) => x,
                Err(Error::Auth) => return Err(Error::Auth),
                Err(_) => continue,
            };
            let doc = roxmltree::Document::parse(&x).map_err(|e| Error::Xml(e.to_string()))?;
            if let Some(h) = hrefs_in(doc.root(), DAV, "current-user-principal").first() {
                principal = self.abs(h)?;
                break;
            }
        }
        let x = self
            .propfind(&principal, "0", "<c:calendar-home-set/><r:addressbook-home-set/>")
            .await?;
        let doc = roxmltree::Document::parse(&x).map_err(|e| Error::Xml(e.to_string()))?;
        let mut homes: Vec<Url> = Vec::new();
        for h in hrefs_in(doc.root(), CALDAV, "calendar-home-set").into_iter().chain(hrefs_in(
            doc.root(),
            CARDDAV,
            "addressbook-home-set",
        )) {
            let u = self.abs(h)?;
            if !homes.contains(&u) {
                homes.push(u);
            }
        }
        if homes.is_empty() {
            homes.push(principal);
        }
        let mut out = Vec::new();
        for home in homes {
            let x = self
                .propfind(
                    &home,
                    "1",
                    "<d:resourcetype/><d:displayname/><a:calendar-color/><c:supported-calendar-component-set/><s:getctag/><d:sync-token/>",
                )
                .await?;
            let doc = roxmltree::Document::parse(&x).map_err(|e| Error::Xml(e.to_string()))?;
            for r in ok_responses(&doc) {
                let Some(href) = find_text(r, DAV, "href") else { continue };
                let Some(rt) = r.descendants().find(|n| n.has_tag_name((DAV, "resourcetype")))
                else {
                    continue;
                };
                let (kind, events, tasks) =
                    if rt.children().any(|n| n.has_tag_name((CALDAV, "calendar"))) {
                        // Without the list, the server accepts anything.
                        let comps: Vec<String> = r
                            .descendants()
                            .filter(|n| n.has_tag_name((CALDAV, "comp")))
                            .filter_map(|n| n.attribute("name"))
                            .map(str::to_ascii_uppercase)
                            .collect();
                        let has = |c: &str| comps.is_empty() || comps.iter().any(|x| x == c);
                        if !has("VEVENT") && !has("VTODO") {
                            continue; // Only journals (VJOURNAL) or others.
                        }
                        (Kind::Calendar, has("VEVENT"), has("VTODO"))
                    } else if rt.children().any(|n| n.has_tag_name((CARDDAV, "addressbook"))) {
                        (Kind::AddressBook, false, false)
                    } else {
                        continue;
                    };
                let mut url = self.abs(href.trim())?.to_string();
                if !url.ends_with('/') {
                    url.push('/');
                }
                if out.iter().any(|c: &Collection| c.url == url) {
                    continue;
                }
                let name = find_text(r, DAV, "displayname")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        url.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
                    });
                // Apple uses #rrggbbaa: we keep #rrggbb.
                let color = find_text(r, APPLE, "calendar-color")
                    .map(str::trim)
                    .filter(|c| c.starts_with('#') && c.len() >= 7)
                    .map(|c| c[..7].to_string());
                let text =
                    |ns, name| find_text(r, ns, name).map(str::trim).filter(|s| !s.is_empty());
                let token = text(DAV, "sync-token").map(str::to_string);
                let version =
                    text(CALSERVER, "getctag").map(str::to_string).or_else(|| token.clone());
                out.push(Collection { url, kind, name, color, events, tasks, version, token });
            }
        }
        Ok(out)
    }

    /// Resources of a collection with their ETag (without content).
    pub async fn list(&self, collection: &str) -> Result<Vec<Resource>> {
        let url = self.abs(collection)?;
        let x = self.propfind(&url, "1", "<d:getetag/><d:resourcetype/>").await?;
        let doc = roxmltree::Document::parse(&x).map_err(|e| Error::Xml(e.to_string()))?;
        let mut out = Vec::new();
        for r in ok_responses(&doc) {
            let Some(href) = find_text(r, DAV, "href") else { continue };
            let res_url = self.abs(href.trim())?;
            // The collection itself and subcollections are not resources.
            if res_url.path().ends_with('/') {
                continue;
            }
            let Some(etag) = find_text(r, DAV, "getetag") else { continue };
            out.push(Resource {
                url: res_url.to_string(),
                etag: etag.trim().to_string(),
                data: None,
            });
        }
        Ok(out)
    }

    /// What has changed in a collection since `token` (sync-collection, RFC 6578). It fails if the
    /// server does not support it or no longer remembers the token: then `list` is needed.
    pub async fn changes(&self, collection: &str, token: &str) -> Result<Changes> {
        let url = self.abs(collection)?;
        let mut out = Changes { token: token.to_string(), ..Default::default() };
        for _ in 0..MAX_PARTS {
            let body = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><d:sync-collection xmlns:d="DAV:"><d:sync-token>{}</d:sync-token><d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>"#,
                xml_escape(&out.token)
            );
            let x = self.xml("REPORT", &url, "0", body).await?;
            let more = self.read_changes(&url, &x, &mut out)?;
            if !more {
                return Ok(out);
            }
        }
        Err(Error::Xml("sync-collection does not end".into()))
    }

    /// Adds one answer to `out`. Returns whether there is more to ask for.
    fn read_changes(&self, collection: &Url, xml: &str, out: &mut Changes) -> Result<bool> {
        let doc = roxmltree::Document::parse(xml).map_err(|e| Error::Xml(e.to_string()))?;
        let token = doc
            .root_element()
            .children()
            .find(|n| n.has_tag_name((DAV, "sync-token")))
            .and_then(|n| n.text())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| Error::Xml("sync-collection without sync-token".into()))?;
        let mut more = false;
        for r in doc.descendants().filter(|n| n.has_tag_name((DAV, "response"))) {
            let Some(href) = find_text(r, DAV, "href") else { continue };
            let url = self.abs(href.trim())?;
            let status = r
                .children()
                .find(|c| c.has_tag_name((DAV, "status")))
                .and_then(|s| s.text())
                .unwrap_or_default();
            if status.contains(" 507") {
                more = true; // The answer is cut here; it goes on from the new token.
            } else if url.path().ends_with('/') || url == *collection {
                continue;
            } else if status.contains(" 404") {
                out.changed.retain(|c| c.url != url.as_str());
                out.removed.push(url.to_string());
            } else if let Some(etag) = find_text(r, DAV, "getetag") {
                out.changed.retain(|c| c.url != url.as_str());
                out.removed.retain(|u| u != url.as_str());
                let etag = etag.trim().to_string();
                out.changed.push(Resource { url: url.to_string(), etag, data: None });
            } else {
                // Changed, but without saying its version: better to ask for the whole list.
                return Err(Error::Xml("sync-collection without getetag".into()));
            }
        }
        if more && token == out.token {
            return Err(Error::Xml("sync-collection does not move on".into()));
        }
        out.token = token.to_string();
        Ok(more)
    }

    /// Downloads several resources at once (calendar-multiget / addressbook-multiget).
    pub async fn multiget(
        &self,
        collection: &str,
        kind: Kind,
        urls: &[String],
    ) -> Result<Vec<Resource>> {
        if urls.is_empty() {
            return Ok(Vec::new());
        }
        let (ns, report, data) = match kind {
            Kind::Calendar => ("c", "calendar-multiget", "calendar-data"),
            Kind::AddressBook => ("r", "addressbook-multiget", "address-data"),
        };
        let hrefs: String = urls
            .iter()
            .filter_map(|u| Url::parse(u).ok())
            .map(|u| format!("<d:href>{}</d:href>", xml_escape(u.path())))
            .collect();
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><{ns}:{report} xmlns:d="DAV:" xmlns:c="{CALDAV}" xmlns:r="{CARDDAV}"><d:prop><d:getetag/><{ns}:{data}/></d:prop>{hrefs}</{ns}:{report}>"#
        );
        let x = self.xml("REPORT", &self.abs(collection)?, "1", body).await?;
        let doc = roxmltree::Document::parse(&x).map_err(|e| Error::Xml(e.to_string()))?;
        let data_ns = if kind == Kind::Calendar { CALDAV } else { CARDDAV };
        let mut out = Vec::new();
        for r in ok_responses(&doc) {
            let (Some(href), Some(etag)) =
                (find_text(r, DAV, "href"), find_text(r, DAV, "getetag"))
            else {
                continue;
            };
            let body = r
                .descendants()
                .find(|n| n.has_tag_name((data_ns, data)))
                .map(|n| n.descendants().filter_map(|t| t.text()).collect::<String>());
            out.push(Resource {
                url: self.abs(href.trim())?.to_string(),
                etag: etag.trim().to_string(),
                data: body,
            });
        }
        Ok(out)
    }

    /// Uploads a resource. `etag`: `Some` to change an existing one (If-Match), `None` to create
    /// it (If-None-Match: *). Returns the new ETag if the server gives it.
    pub async fn put(
        &self,
        url: &str,
        kind: Kind,
        body: String,
        etag: Option<&str>,
    ) -> Result<Option<String>> {
        let ct = match kind {
            Kind::Calendar => "text/calendar; charset=utf-8",
            Kind::AddressBook => "text/vcard; charset=utf-8",
        };
        let mut req =
            self.authed(self.http.put(self.abs(url)?)).header(header::CONTENT_TYPE, ct).body(body);
        req = match etag {
            Some(e) => req.header(header::IF_MATCH, e),
            None => req.header(header::IF_NONE_MATCH, "*"),
        };
        let resp = req.send().await?;
        check(resp.status())?;
        Ok(resp.headers().get(header::ETAG).and_then(|v| v.to_str().ok()).map(str::to_string))
    }

    /// Deletes a resource. If it no longer exists, that is not an error.
    pub async fn delete(&self, url: &str, etag: Option<&str>) -> Result<()> {
        let mut req = self.authed(self.http.delete(self.abs(url)?));
        if let Some(e) = etag {
            req = req.header(header::IF_MATCH, e);
        }
        let resp = req.send().await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        check(resp.status())
    }

    /// Creates a calendar (MKCALENDAR) or an address book (extended MKCOL).
    pub async fn create_collection(&self, url: &str, kind: Kind, name: &str) -> Result<()> {
        let name = xml_escape(name);
        let (m, body) = match kind {
            Kind::Calendar => (
                "MKCALENDAR",
                format!(
                    r#"<?xml version="1.0" encoding="utf-8"?><c:mkcalendar xmlns:d="DAV:" xmlns:c="{CALDAV}"><d:set><d:prop><d:displayname>{name}</d:displayname><c:supported-calendar-component-set><c:comp name="VEVENT"/><c:comp name="VTODO"/></c:supported-calendar-component-set></d:prop></d:set></c:mkcalendar>"#
                ),
            ),
            Kind::AddressBook => (
                "MKCOL",
                format!(
                    r#"<?xml version="1.0" encoding="utf-8"?><d:mkcol xmlns:d="DAV:" xmlns:r="{CARDDAV}"><d:set><d:prop><d:resourcetype><d:collection/><r:addressbook/></d:resourcetype><d:displayname>{name}</d:displayname></d:prop></d:set></d:mkcol>"#
                ),
            ),
        };
        self.xml(m, &self.abs(url)?, "0", body).await.map(|_| ())
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_in_parts() {
        let c = Client::new("https://h/", "ana", "x").unwrap();
        let url = Url::parse("https://h/ana/cal/").unwrap();
        let mut out = Changes { token: "t0".into(), ..Default::default() };
        let part = |body: &str, token: &str| {
            format!(
                r#"<multistatus xmlns="DAV:">{body}<sync-token>{token}</sync-token></multistatus>"#
            )
        };
        let changed = |name: &str, etag: &str| {
            format!(
                "<response><href>/ana/cal/{name}</href><propstat><prop><getetag>{etag}</getetag>\
                 </prop><status>HTTP/1.1 200 OK</status></propstat></response>"
            )
        };
        let gone = "<response><href>/ana/cal/b.ics</href>\
                    <status>HTTP/1.1 404 Not Found</status></response>";
        let cut = "<response><href>/ana/cal/</href>\
                   <status>HTTP/1.1 507 Insufficient Storage</status></response>";
        let x = part(&format!("{}{}{cut}", changed("a.ics", "1"), changed("b.ics", "1")), "t1");
        assert!(c.read_changes(&url, &x, &mut out).unwrap());
        // The second part changes what the first one said.
        let x = part(&format!("{}{gone}", changed("a.ics", "2")), "t2");
        assert!(!c.read_changes(&url, &x, &mut out).unwrap());
        assert_eq!(out.token, "t2");
        assert_eq!(out.removed, ["https://h/ana/cal/b.ics"]);
        let etags: Vec<_> = out.changed.iter().map(|r| (r.url.as_str(), r.etag.as_str())).collect();
        assert_eq!(etags, [("https://h/ana/cal/a.ics", "2")]);

        // A server that does not move on, or without a token.
        assert!(c.read_changes(&url, &part(cut, "t2"), &mut out).is_err());
        assert!(c.read_changes(&url, r#"<multistatus xmlns="DAV:"/>"#, &mut out).is_err());
    }
}
