// SPDX-License-Identifier: GPL-3.0-or-later
//! Cliente WebDAV mínimo para CalDAV y CardDAV: descubrir colecciones, listar
//! recursos con su ETag, bajarlos en bloque, subir y borrar.

use reqwest::{Method, StatusCode, header};
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("URL no válida: {0}")]
    Url(String),
    #[error("error HTTP: {0}")]
    Http(#[from] reqwest::Error),
    #[error("el servidor rechazó el usuario o la contraseña")]
    Auth,
    #[error("el servidor respondió {0}")]
    Status(StatusCode),
    #[error("el recurso cambió en el servidor (conflicto)")]
    Conflict,
    #[error("respuesta XML no válida: {0}")]
    Xml(String),
}

pub type Result<T> = std::result::Result<T, Error>;

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const CARDDAV: &str = "urn:ietf:params:xml:ns:carddav";
const APPLE: &str = "http://apple.com/ns/ical/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Calendar,
    AddressBook,
}

/// Calendario o libreta remota.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    /// URL absoluta, terminada en `/`.
    pub url: String,
    pub kind: Kind,
    pub name: String,
    pub color: Option<String>,
    /// Calendario que admite eventos (VEVENT). Las libretas, `false`.
    pub events: bool,
    /// Calendario que admite tareas (VTODO).
    pub tasks: bool,
}

/// Recurso (evento o tarjeta) con su ETag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub url: String,
    pub etag: String,
    pub data: Option<String>,
}

/// Cómo se identifica el cliente ante el servidor.
#[derive(Clone)]
pub enum Auth {
    /// Usuario y contraseña (HTTP Basic).
    Basic { user: String, password: String },
    /// Token de acceso OAuth 2.0 (Google).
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
    Method::from_bytes(m.as_bytes()).expect("método HTTP válido")
}

fn check(status: StatusCode) -> Result<()> {
    match status {
        s if s.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Auth),
        StatusCode::PRECONDITION_FAILED => Err(Error::Conflict),
        s => Err(Error::Status(s)),
    }
}

/// Texto de un hijo `ns:name` (en cualquier profundidad bajo `node`).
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

/// `<response>` con status 200 en su propstat (o sin propstat, en multiget con 404).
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
    /// `url`: dirección del servidor o de la cuenta (p. ej. `https://dav.example.com/`).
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
            r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="{CALDAV}" xmlns:r="{CARDDAV}" xmlns:a="{APPLE}"><d:prop>{props}</d:prop></d:propfind>"#
        );
        self.xml("PROPFIND", url, depth, body).await
    }

    /// Calendarios y libretas de la cuenta (RFC 6764: principal → home sets → colecciones).
    pub async fn discover(&self) -> Result<Vec<Collection>> {
        self.discover_at(&self.base.clone()).await
    }

    /// Como `discover`, empezando por varias direcciones (p. ej. Google tiene una para
    /// CalDAV y otra para CardDAV). Junta lo encontrado sin repetir.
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
                    "<d:resourcetype/><d:displayname/><a:calendar-color/><c:supported-calendar-component-set/>",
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
                        // Sin la lista, el servidor admite de todo.
                        let comps: Vec<String> = r
                            .descendants()
                            .filter(|n| n.has_tag_name((CALDAV, "comp")))
                            .filter_map(|n| n.attribute("name"))
                            .map(str::to_ascii_uppercase)
                            .collect();
                        let has = |c: &str| comps.is_empty() || comps.iter().any(|x| x == c);
                        if !has("VEVENT") && !has("VTODO") {
                            continue; // Solo diarios (VJOURNAL) u otros.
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
                // Apple usa #rrggbbaa: nos quedamos con #rrggbb.
                let color = find_text(r, APPLE, "calendar-color")
                    .map(str::trim)
                    .filter(|c| c.starts_with('#') && c.len() >= 7)
                    .map(|c| c[..7].to_string());
                out.push(Collection { url, kind, name, color, events, tasks });
            }
        }
        Ok(out)
    }

    /// Recursos de una colección con su ETag (sin contenido).
    pub async fn list(&self, collection: &str) -> Result<Vec<Resource>> {
        let url = self.abs(collection)?;
        let x = self.propfind(&url, "1", "<d:getetag/><d:resourcetype/>").await?;
        let doc = roxmltree::Document::parse(&x).map_err(|e| Error::Xml(e.to_string()))?;
        let mut out = Vec::new();
        for r in ok_responses(&doc) {
            let Some(href) = find_text(r, DAV, "href") else { continue };
            let res_url = self.abs(href.trim())?;
            // La propia colección y subcolecciones no son recursos.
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

    /// Baja varios recursos de una vez (calendar-multiget / addressbook-multiget).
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

    /// Sube un recurso. `etag`: `Some` para cambiar uno existente (If-Match), `None`
    /// para crear (If-None-Match: *). Devuelve el ETag nuevo si el servidor lo da.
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

    /// Borra un recurso. Si ya no existe, no es un error.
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

    /// Crea un calendario (MKCALENDAR) o una libreta (MKCOL extendido).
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
