// SPDX-License-Identifier: GPL-3.0-or-later
//! Client for S3-compatible storage (Amazon S3, MinIO, Cloudflare R2, Backblaze B2, Wasabi...).
//!
//! Only what Rustlook needs: upload, download, check and delete objects of one bucket, and
//! create links that work for a limited time without making the bucket public.

mod sign;

use chrono::Utc;
use reqwest::{Method, Response, StatusCode, header};
use rustlook_i18n::{tr, trf};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use url::Url;

pub use sign::{MAX_EXPIRY_SECS, encode};

/// Largest object a single request can upload.
pub const MAX_UPLOAD_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Slowest transfer that is still waited for.
const MIN_BYTES_PER_SEC: u64 = 32 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", trf!("invalid storage address: {0}", .0))]
    Url(String),
    #[error("{}", trf!("could not reach the storage: {0}", .0))]
    Http(#[from] reqwest::Error),
    #[error("{}", tr("the storage rejected the access key or the secret key"))]
    Auth,
    #[error("{}", tr("the storage does not allow this operation with these keys"))]
    Denied,
    #[error("{}", tr("the bucket does not exist"))]
    NoBucket,
    #[error("{}", tr("the file is not in the storage"))]
    NotFound,
    #[error("{}", tr("the file is larger than 5 GB, the most that can be uploaded"))]
    TooLarge,
    #[error("{}", trf!("the storage responded {0}: {1}", .0, .1))]
    Status(StatusCode, String),
    #[error("{}", trf!("could not read the file: {0}", .0))]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Where the bucket is and how to get in.
#[derive(Clone, Default)]
pub struct Options {
    /// Server address, without the bucket. `https://` is assumed.
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// `true`: `server/bucket/key`. `false`: `bucket.server/key`.
    pub path_style: bool,
    pub access_key: String,
    pub secret_key: String,
    /// Accepts any TLS certificate (tests only).
    pub insecure_tls: bool,
}

pub struct Client {
    opts: Options,
    /// `scheme://host[:port]`.
    origin: String,
    host: String,
    /// Encoded path before the key, ending in `/`.
    base_path: String,
    http: reqwest::Client,
}

impl Client {
    pub fn new(mut opts: Options) -> Result<Self> {
        let bad = |m: &str| Error::Url(m.to_string());
        opts.bucket = opts.bucket.trim().to_string();
        opts.region = match opts.region.trim() {
            "" => "us-east-1".into(),
            r => r.to_string(),
        };
        if opts.bucket.is_empty() || opts.bucket.contains('/') {
            return Err(bad(tr("the bucket name is missing or not valid")));
        }
        let text = opts.endpoint.trim().trim_end_matches('/');
        let text = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
        let url = Url::parse(&text).map_err(|e| bad(&e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(bad(url.scheme()));
        }
        let mut host = url.host_str().ok_or_else(|| bad(&text))?.to_string();
        if !opts.path_style {
            host = format!("{}.{host}", opts.bucket);
        }
        // `port` is `None` for the scheme's default one, just as the Host header omits it.
        if let Some(p) = url.port() {
            host = format!("{host}:{p}");
        }
        let mut base_path = format!("{}/", url.path().trim_end_matches('/'));
        if opts.path_style {
            base_path = format!("{base_path}{}/", encode(&opts.bucket, false));
        }
        let http = reqwest::Client::builder()
            .user_agent(concat!("Rustlook/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            // A signed request is only valid for its own address.
            .redirect(reqwest::redirect::Policy::none())
            .danger_accept_invalid_certs(opts.insecure_tls)
            .build()?;
        Ok(Self { origin: format!("{}://{host}", url.scheme()), host, base_path, http, opts })
    }

    fn signer(&self) -> sign::Signer<'_> {
        sign::Signer {
            region: &self.opts.region,
            access_key: &self.opts.access_key,
            secret_key: &self.opts.secret_key,
        }
    }

    fn path(&self, key: &str) -> String {
        format!("{}{}", self.base_path, encode(key, true))
    }

    fn request(&self, method: Method, key: &str, sha256: &str) -> reqwest::RequestBuilder {
        self.request_path(method, &self.path(key), "", sha256)
    }

    /// `path` and `query` go already encoded, and the parameters in alphabetical order.
    fn request_path(
        &self,
        method: Method,
        path: &str,
        query: &str,
        sha256: &str,
    ) -> reqwest::RequestBuilder {
        let now = Utc::now();
        let date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let auth = self.signer().authorization(
            now,
            method.as_str(),
            path,
            query,
            &[("host", &self.host), ("x-amz-content-sha256", sha256), ("x-amz-date", &date)],
            sha256,
        );
        let query = if query.is_empty() { String::new() } else { format!("?{query}") };
        self.http
            .request(method, format!("{}{path}{query}", self.origin))
            .header("x-amz-content-sha256", sha256)
            .header("x-amz-date", date)
            .header(header::AUTHORIZATION, auth)
            .timeout(Duration::from_secs(60))
    }

    async fn put_body(
        &self,
        key: &str,
        body: reqwest::Body,
        len: u64,
        sha256: &str,
        meta: &Meta<'_>,
    ) -> Result<()> {
        if len > MAX_UPLOAD_BYTES {
            return Err(Error::TooLarge);
        }
        let mut req = self
            .request(Method::PUT, key, sha256)
            .timeout(transfer_time(len))
            .header(header::CONTENT_LENGTH, len)
            .header(header::CONTENT_TYPE, clean(meta.content_type, "application/octet-stream"));
        if let Some(name) = meta.download_as {
            req = req.header(header::CONTENT_DISPOSITION, disposition(name));
        }
        check(req.body(body).send().await?).await?;
        Ok(())
    }

    pub async fn put(&self, key: &str, data: Vec<u8>, meta: &Meta<'_>) -> Result<()> {
        let (sha, len) = (sign::sha256_hex(&data), data.len() as u64);
        self.put_body(key, data.into(), len, &sha, meta).await
    }

    /// Uploads a file from disk without loading it in memory. Returns its size.
    pub async fn put_file(&self, key: &str, path: &Path, meta: &Meta<'_>) -> Result<u64> {
        let mut file = tokio::fs::File::open(path).await?;
        let len = file.metadata().await?.len();
        if len > MAX_UPLOAD_BYTES {
            return Err(Error::TooLarge);
        }
        let mut hash = Sha256::new();
        let mut buf = vec![0; 256 * 1024];
        loop {
            match file.read(&mut buf).await? {
                0 => break,
                n => hash.update(&buf[..n]),
            }
        }
        let sha = sign::hex(&hash.finalize());
        let body = tokio::fs::File::open(path).await?;
        self.put_body(key, body.into(), len, &sha, meta).await?;
        Ok(len)
    }

    /// Downloads an object. `size` is what it should take, to know how long to wait.
    pub async fn get(&self, key: &str, size: u64) -> Result<Vec<u8>> {
        let req =
            self.request(Method::GET, key, &sign::sha256_hex(b"")).timeout(transfer_time(size));
        Ok(check(req.send().await?).await?.bytes().await?.to_vec())
    }

    /// Copies an object to another bucket, which may be on another server, without keeping it in
    /// memory or on disk. `size` is what it should take, to know how long to wait.
    pub async fn copy_to(&self, key: &str, size: u64, to: &Client, to_key: &str) -> Result<()> {
        // Received and sent at the same time: the slowest of both sets the pace.
        let time = transfer_time(size);
        let empty = sign::sha256_hex(b"");
        let r = check(self.request(Method::GET, key, &empty).timeout(time).send().await?).await?;
        let len = r
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()?.parse().ok())
            .unwrap_or(size);
        // The content is not known when signing.
        let mut req = to
            .request(Method::PUT, to_key, "UNSIGNED-PAYLOAD")
            .timeout(time)
            .header(header::CONTENT_LENGTH, len);
        for name in [header::CONTENT_TYPE, header::CONTENT_DISPOSITION] {
            if let Some(v) = r.headers().get(&name) {
                req = req.header(name, v);
            }
        }
        check(req.body(r).send().await?).await?;
        Ok(())
    }

    pub async fn exists(&self, key: &str) -> Result<bool> {
        let r = self.request(Method::HEAD, key, &sign::sha256_hex(b"")).send().await?;
        match check(r).await {
            Ok(_) => Ok(true),
            Err(Error::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Objects whose key starts with `prefix`, with their ETag, which changes with the content.
    /// The first thousand, which is all that a single request returns.
    pub async fn list(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let query = format!("list-type=2&prefix={}", encode(prefix, false));
        // Without a key, the address of the bucket has no slash at the end.
        let path = match self.opts.path_style {
            true => self.base_path.trim_end_matches('/'),
            false => &self.base_path,
        };
        let empty = sign::sha256_hex(b"");
        let r = self.request_path(Method::GET, path, &query, &empty).send().await?;
        let text = check(r).await?.text().await?;
        parse_list(&text).ok_or_else(|| Error::Status(StatusCode::OK, "ListBucketResult?".into()))
    }

    /// Deletes an object. It is not an error if it was already gone.
    pub async fn delete(&self, key: &str) -> Result<()> {
        let r = self.request(Method::DELETE, key, &sign::sha256_hex(b"")).send().await?;
        match check(r).await {
            Ok(_) | Err(Error::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Link that downloads the object for `secs` seconds (at most [`MAX_EXPIRY_SECS`]).
    pub fn presigned(&self, key: &str, secs: u64) -> String {
        let path = self.path(key);
        let query = self.signer().presign_get(Utc::now(), &self.host, &path, secs);
        format!("{}{path}?{query}", self.origin)
    }

    /// Address of the object without a signature.
    pub fn plain_url(&self, key: &str) -> String {
        format!("{}{}", self.origin, self.path(key))
    }

    /// Uploads, reads through a link and deletes a small object under `prefix`.
    pub async fn test(&self, prefix: &str) -> Result<()> {
        const TEXT: &[u8] = b"Rustlook";
        let key = format!("{prefix}rustlook-test-{}.txt", Utc::now().timestamp_micros());
        let meta = Meta { content_type: "text/plain", download_as: None };
        self.put(&key, TEXT.to_vec(), &meta).await?;
        let read = async {
            let url = self.presigned(&key, 60);
            let r = self.http.get(url).timeout(Duration::from_secs(60)).send().await?;
            check(r).await?.bytes().await.map_err(Error::from)
        }
        .await;
        self.delete(&key).await?;
        match read? {
            b if b == TEXT => Ok(()),
            _ => Err(Error::NotFound),
        }
    }
}

/// What the object says about itself when downloaded.
pub struct Meta<'a> {
    pub content_type: &'a str,
    /// Name offered by the browser; it also makes it save the file instead of opening it.
    pub download_as: Option<&'a str>,
}

fn transfer_time(len: u64) -> Duration {
    Duration::from_secs(60 + len / MIN_BYTES_PER_SEC)
}

/// Header-safe value, or `default`.
fn clean(v: &str, default: &str) -> String {
    let ok = !v.is_empty() && v.bytes().all(|b| (0x20..0x7f).contains(&b));
    if ok { v.to_string() } else { default.to_string() }
}

fn disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| if c.is_ascii_graphic() && !"\"\\".contains(c) || c == ' ' { c } else { '_' })
        .collect();
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", encode(name, false))
}

/// Turns an error response into an [`Error`], with the code and message from its XML.
async fn check(r: Response) -> Result<Response> {
    let status = r.status();
    if status.is_success() {
        return Ok(r);
    }
    let text = r.text().await.unwrap_or_default();
    let (code, message) = parse_error(&text);
    Err(match (code.as_str(), status) {
        ("InvalidAccessKeyId" | "SignatureDoesNotMatch", _) | (_, StatusCode::UNAUTHORIZED) => {
            Error::Auth
        }
        ("NoSuchBucket", _) => Error::NoBucket,
        ("AccessDenied", _) => Error::Denied,
        // HEAD has no body to explain itself.
        ("", StatusCode::FORBIDDEN) => Error::Denied,
        (_, StatusCode::NOT_FOUND) => Error::NotFound,
        _ => Error::Status(status, if message.is_empty() { code } else { message }),
    })
}

fn parse_list(xml: &str) -> Option<Vec<(String, String)>> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    if doc.root_element().tag_name().name() != "ListBucketResult" {
        return None;
    }
    let objects = doc.descendants().filter(|n| n.tag_name().name() == "Contents");
    let text = |n: roxmltree::Node, name: &str| {
        let child = n.children().find(|c| c.tag_name().name() == name)?;
        child.text().map(str::to_string)
    };
    Some(objects.filter_map(|n| Some((text(n, "Key")?, text(n, "ETag")?))).collect())
}

fn parse_error(xml: &str) -> (String, String) {
    let Ok(doc) = roxmltree::Document::parse(xml) else { return Default::default() };
    let text = |name: &str| {
        let node = doc.descendants().find(|n| n.has_tag_name(name));
        node.and_then(|n| n.text()).unwrap_or_default().to_string()
    };
    (text("Code"), text("Message"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(endpoint: &str, path_style: bool) -> Options {
        Options {
            endpoint: endpoint.into(),
            bucket: "correo".into(),
            path_style,
            access_key: "k".into(),
            secret_key: "s".into(),
            ..Default::default()
        }
    }

    #[test]
    fn addresses() {
        let url = |e: &str, p| Client::new(options(e, p)).unwrap().plain_url("a/b c.pdf");
        assert_eq!(url("s3.example.com", true), "https://s3.example.com/correo/a/b%20c.pdf");
        assert_eq!(
            url("https://s3.example.com/", false),
            "https://correo.s3.example.com/a/b%20c.pdf"
        );
        assert_eq!(url("http://127.0.0.1:9000", true), "http://127.0.0.1:9000/correo/a/b%20c.pdf");
        assert_eq!(url("https://s3.example.com:443", true), url("s3.example.com", true));
        assert!(Client::new(options("ftp://x", true)).is_err());
        assert!(Client::new(options("", true)).is_err());
        let no_bucket = Options { bucket: " ".into(), ..options("s3.example.com", true) };
        assert!(Client::new(no_bucket).is_err());
    }

    #[test]
    fn names_in_headers() {
        assert_eq!(
            disposition("año \"1\"\r\n.pdf"),
            "attachment; filename=\"a_o _1___.pdf\"; filename*=UTF-8''a%C3%B1o%20%221%22%0D%0A.pdf"
        );
        assert_eq!(
            clean("text/plain\r\nX: y", "application/octet-stream"),
            "application/octet-stream"
        );
    }

    #[test]
    fn reads_the_list_of_objects() {
        let xml = r#"<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
            <Name>b</Name><Prefix>p/</Prefix>
            <Contents><Key>p/a&amp;b</Key><ETag>&quot;1&quot;</ETag></Contents>
            </ListBucketResult>"#;
        assert_eq!(parse_list(xml), Some(vec![("p/a&b".into(), "\"1\"".into())]));
        assert_eq!(parse_list("<html/>"), None);
    }

    #[test]
    fn reads_error_xml() {
        let xml =
            "<?xml version=\"1.0\"?><Error><Code>NoSuchBucket</Code><Message>No</Message></Error>";
        assert_eq!(parse_error(xml), ("NoSuchBucket".into(), "No".into()));
        assert_eq!(parse_error("<html>"), Default::default());
    }
}
