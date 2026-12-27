// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps `openapi/rustlook.yaml` and the code together. In tests, every request that goes
//! through the router is compared with the document: the operation, the status and all the
//! fields of the bodies must be in it. Another test compares the list of routes.

use crate::OPENAPI_YAML;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

static SPEC: LazyLock<Value> =
    LazyLock::new(|| serde_norway::from_str(OPENAPI_YAML).expect("the document is valid YAML"));

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

/// Follows `$ref`.
fn resolve(mut v: &'static Value) -> &'static Value {
    while let Some(r) = v.get("$ref").and_then(Value::as_str) {
        let pointer = r.strip_prefix('#').expect("references are inside the document");
        v = SPEC.pointer(pointer).unwrap_or_else(|| panic!("{r} does not exist"));
    }
    v
}

fn paths() -> &'static Map<String, Value> {
    SPEC["paths"].as_object().unwrap()
}

/// Documented path of a request. A literal segment wins over a parameter.
fn template(path: &str) -> Option<&'static str> {
    let segments: Vec<&str> = path.split('/').collect();
    let fits = |t: &&String| {
        let t: Vec<&str> = t.split('/').collect();
        t.len() == segments.len()
            && t.iter().zip(&segments).all(|(t, s)| t.starts_with('{') || t == s)
    };
    paths().keys().filter(fits).min_by_key(|t| t.matches('{').count()).map(String::as_str)
}

/// Which body is being checked: some properties only go one way.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Request,
    Response,
}

/// Properties and required fields of an object schema, joining its `allOf`.
fn fields(schema: &'static Value, all: &mut BTreeMap<&str, &'static Value>, req: &mut Vec<&str>) {
    let schema = resolve(schema);
    for (name, property) in schema["properties"].as_object().into_iter().flatten() {
        all.insert(name, property);
    }
    req.extend(schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str));
    for part in schema["allOf"].as_array().into_iter().flatten() {
        fields(part, all, req);
    }
}

fn is_type(v: &Value, name: &str) -> bool {
    match name {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        other => panic!("unknown type {other}"),
    }
}

/// Compares a value with its schema. Stricter than JSON Schema: a property that is not
/// documented is an error.
fn check(v: &Value, schema: &'static Value, way: Way, at: &str) -> Result<(), String> {
    let schema = resolve(schema);
    // `{}` accepts anything.
    if schema.as_object().is_some_and(Map::is_empty) {
        return Ok(());
    }
    if let Some(options) = schema["oneOf"].as_array() {
        let errors: Vec<String> =
            options.iter().filter_map(|o| check(v, o, way, at).err()).collect();
        return if errors.len() < options.len() { Ok(()) } else { Err(errors.join(" / ")) };
    }
    let types: Vec<&str> = match &schema["type"] {
        Value::String(t) => vec![t],
        Value::Array(t) => t.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    if !types.is_empty() && !types.iter().any(|t| is_type(v, t)) {
        return Err(format!("{at}: {v} is not {types:?}"));
    }
    if schema["enum"].as_array().is_some_and(|e| !e.contains(v)) {
        return Err(format!("{at}: {v} is not in the enum"));
    }
    if schema.get("const").is_some_and(|c| c != v) {
        return Err(format!("{at}: {v} is not {}", schema["const"]));
    }
    if let (Some("date-time"), Some(s)) = (schema["format"].as_str(), v.as_str())
        && chrono::DateTime::parse_from_rfc3339(s).is_err()
    {
        return Err(format!("{at}: {s} is not a date-time"));
    }
    if let (Some(list), Some(items)) = (v.as_array(), schema.get("items")) {
        for (i, item) in list.iter().enumerate() {
            check(item, items, way, &format!("{at}[{i}]"))?;
        }
    }
    if let Some(object) = v.as_object() {
        let (mut known, mut required) = (BTreeMap::new(), Vec::new());
        fields(schema, &mut known, &mut required);
        if let Some(missing) = required.iter().find(|r| !object.contains_key(**r)) {
            return Err(format!("{at}: {missing} is missing"));
        }
        for (name, value) in object {
            let at = format!("{at}.{name}");
            match known.get(name.as_str()).or(schema.get("additionalProperties").as_ref()) {
                Some(p) if way == Way::Response && resolve(p)["writeOnly"] == true => {
                    return Err(format!("{at} must not be returned"));
                }
                Some(p) => check(value, p, way, &at)?,
                None => return Err(format!("{at} is not documented")),
            }
        }
    }
    Ok(())
}

fn is_json(headers: &HeaderMap) -> bool {
    headers.get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"application/json"))
}

/// Layer of the router in tests: panics if something is not as documented.
pub(crate) async fn compare(req: Request, next: Next) -> Response {
    let (parts, body) = req.into_parts();
    let sent = to_bytes(body, usize::MAX).await.unwrap();
    let (method, path) = (parts.method.as_str().to_lowercase(), parts.uri.path().to_string());
    let sent_json = is_json(&parts.headers) && !sent.is_empty();
    let res = next.run(Request::from_parts(parts, Body::from(sent.clone()))).await;
    let (parts, body) = res.into_parts();
    let got = to_bytes(body, usize::MAX).await.unwrap();
    let what = format!("{method} {path}: {}", parts.status);
    match template(&path).map(|t| &paths()[t][&method]) {
        Some(op) if !op.is_null() => {
            if parts.status.is_success() && sent_json {
                let schema = &op["requestBody"]["content"]["application/json"]["schema"];
                compare_body(&sent, schema, Way::Request, &what);
            }
            let documented = resolve(&op["responses"][parts.status.as_str()]);
            assert!(!documented.is_null(), "{what} is not documented");
            let content = &documented["content"];
            if got.is_empty() {
                assert!(content.is_null(), "{what}: an empty answer is not documented");
            } else if is_json(&parts.headers) {
                let schema = &content["application/json"]["schema"];
                compare_body(&got, schema, Way::Response, &what);
            } else {
                assert!(content.is_object(), "{what}: the answer is not documented");
            }
        }
        _ => assert!(parts.status.is_client_error(), "{what} is not documented"),
    }
    Response::from_parts(parts, Body::from(got))
}

fn compare_body(bytes: &Bytes, schema: &'static Value, way: Way, what: &str) {
    assert!(!schema.is_null(), "{what}: the body is not documented");
    let v: Value = serde_json::from_slice(bytes).unwrap();
    if let Err(e) = check(&v, schema, way, "body") {
        panic!("{what}, not as documented: {e}");
    }
}

/// Paths written in the code with `.route("…"`.
fn routes_in_code() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if name == "spec.rs" || name.ends_with("tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for after in text.split(".route(").skip(1) {
            let Some(route) = after.trim_start().strip_prefix('"') else { continue };
            let route = route.split('"').next().unwrap();
            let system = ["/health", "/openapi.yaml"].contains(&route);
            found.insert(if system { route.into() } else { format!("/v1{route}") });
        }
    }
    found
}

#[tokio::test]
async fn every_route_is_documented() {
    use tower::ServiceExt;
    let secrets = std::sync::Arc::new(rustlook_secrets::MemorySecrets::default());
    let service = std::sync::Arc::new(rustlook_service::Service::in_memory(secrets).unwrap());
    let app = crate::router(crate::AppState { service, require_token: false });
    let in_code = routes_in_code();
    let documented: BTreeSet<String> = paths().keys().cloned().collect();
    assert_eq!(in_code, documented);
    for path in in_code {
        // No route has this method, so the answer says which ones there are.
        let uri = path.replace("{id}", "1").replace("{role}", "inbox");
        let req = Request::builder().method("TRACE").uri(uri).body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        let allowed = res.headers()[header::ALLOW].to_str().unwrap().to_lowercase();
        let allowed: BTreeSet<&str> = allowed.split(',').filter(|m| *m != "head").collect();
        let item = paths()[&path].as_object().unwrap();
        let methods = item.keys().map(String::as_str).filter(|k| METHODS.contains(k)).collect();
        assert_eq!(allowed, methods, "{path}");
    }
}

/// Every reference exists and every operation says what is needed to use it.
#[test]
fn the_document_is_complete() {
    fn references(v: &'static Value, seen: &mut BTreeSet<&'static str>) {
        if let Some(r) = v.get("$ref").and_then(Value::as_str) {
            resolve(v);
            seen.insert(r);
        }
        match v {
            Value::Object(o) => o.values().for_each(|v| references(v, seen)),
            Value::Array(a) => a.iter().for_each(|v| references(v, seen)),
            _ => {}
        }
    }
    let mut used = BTreeSet::new();
    references(&SPEC, &mut used);
    for kind in ["schemas", "responses", "parameters"] {
        for name in SPEC["components"][kind].as_object().unwrap().keys() {
            let r = format!("#/components/{kind}/{name}");
            assert!(used.contains(r.as_str()), "{r} is not used");
        }
    }

    assert_eq!(SPEC["info"]["version"], env!("CARGO_PKG_VERSION"));
    let tags: Vec<&Value> = SPEC["tags"].as_array().unwrap().iter().map(|t| &t["name"]).collect();
    let mut ids = BTreeSet::new();
    for (path, item) in paths() {
        for (method, op) in item.as_object().unwrap() {
            if !METHODS.contains(&method.as_str()) {
                continue;
            }
            let what = format!("{method} {path}");
            assert!(ids.insert(op["operationId"].as_str().unwrap()), "{what}: repeated id");
            assert!(op["summary"].is_string(), "{what} has no summary");
            assert!(tags.contains(&&op["tags"][0]), "{what} has no known tag");
            if path.starts_with("/v1/") {
                assert!(op["responses"]["401"].is_object(), "{what}: 401 is missing");
                assert!(op["responses"]["403"].is_object(), "{what}: 403 is missing");
            }
            let parameters: Vec<&Value> = [&item["parameters"], &op["parameters"]]
                .into_iter()
                .flat_map(|p| p.as_array().into_iter().flatten())
                .map(resolve)
                .collect();
            if parameters.iter().any(|p| p["in"] == "query") {
                assert!(op["responses"]["400"].is_object(), "{what}: 400 is missing");
            }
            for name in path.split(['{', '}']).skip(1).step_by(2) {
                assert!(parameters.iter().any(|p| p["name"] == name), "{what}: {name} is missing");
            }
        }
    }
}

/// Types that only a real server returns: every field is in the document.
#[test]
fn types_that_need_a_server() {
    use rustlook_service::{folders::FolderDeletion, import::ImportReport, storage::StorageReport};
    use serde_json::json;
    let answer = |path: &str, method: &str, code: &str| {
        let r = resolve(&paths()[path][method]["responses"][code]);
        &r["content"]["application/json"]["schema"]
    };
    let same = |v: Value, schema: &'static Value| {
        check(&v, schema, Way::Response, "value").unwrap();
    };
    same(json!(FolderDeletion::default()), answer("/v1/folders/{id}/deletion", "get", "200"));
    same(json!(StorageReport::default()), answer("/v1/storage/sync", "post", "200"));
    let moved = json!(rustlook_service::storage_move::MoveReport::default());
    same(moved.clone(), answer("/v1/storage/restore", "post", "200"));
    same(moved, answer("/v1/storage/move", "post", "200"));
    same(json!(ImportReport::default()), answer("/v1/import", "post", "200"));
    let sync = json!(rustlook_service::dav::DavSyncReport::default());
    same(sync.clone(), answer("/v1/dav-accounts/{id}/sync", "post", "200"));
    let account = rustlook_core::DavAccount {
        id: 1,
        name: "Nube".into(),
        url: "https://cloud.example.com/dav/".into(),
        username: "ana".into(),
        last_sync: Some("2026-12-01T08:00:00Z".into()),
        mail_account_id: Some(1),
    };
    for path in ["/v1/dav-accounts", "/v1/dav-accounts/cloud"] {
        same(json!({"account": account, "sync": sync}), answer(path, "post", "201"));
    }
    let shared = rustlook_core::SharedFile {
        id: 1,
        key: "rustlook/shared/x/a.pdf".into(),
        filename: "a.pdf".into(),
        size: 3,
        url: "https://s3.example.com/a.pdf".into(),
        created_at: chrono::Utc::now(),
        expires_at: Some(chrono::Utc::now()),
    };
    same(json!(shared), answer("/v1/shared-files", "post", "201"));
}

/// The settings in the document are those of the code, with the same default values.
#[test]
fn settings_and_their_defaults() {
    fn same(schema: &'static Value, value: &Value, at: &str) {
        let schema = resolve(schema);
        let Some(properties) = schema["properties"].as_object() else {
            // It depends on the language.
            if let Some(default) = schema.get("default").filter(|_| at != ".import.root_folder") {
                assert_eq!(default, value, "default of {at}");
            }
            return;
        };
        let names: BTreeSet<&String> = properties.keys().collect();
        assert_eq!(names, value.as_object().unwrap().keys().collect(), "{at}");
        for (name, schema) in properties {
            same(schema, &value[name], &format!("{at}.{name}"));
        }
    }
    let defaults = serde_json::to_value(rustlook_core::config::Config::default()).unwrap();
    same(&SPEC["components"]["schemas"]["Settings"], &defaults, "");
}

/// The list of events, and what is really sent.
#[test]
fn webhook_events() {
    let schemas = &SPEC["components"]["schemas"];
    let names = rustlook_core::WEBHOOK_GROUPS.iter().flat_map(|(_, e)| e.iter().map(|(n, _)| *n));
    let names: Vec<&str> = names.collect();
    assert_eq!(schemas["WebhookEvent"]["enum"], serde_json::json!(names));

    let st = crate::tests::state(false);
    for detail in ["minimal", "summary", "full"] {
        let new = serde_json::json!({"url": "https://example.com", "events": names,
                                     "detail": detail});
        st.service.add_webhook(serde_json::from_value(new).unwrap(), None).unwrap();
    }
    let store = st.service.store();
    let seen = rustlook_core::Flags { seen: true, ..Default::default() };
    store.set_flags(1, seen).unwrap();
    for w in store.webhooks().unwrap() {
        let sent = store.next_delivery(w.id, chrono::Utc::now()).unwrap().unwrap();
        let v: Value = serde_json::from_str(&sent.payload).unwrap();
        check(&v, &schemas["WebhookPayload"], Way::Request, "payload").unwrap();
    }
}
