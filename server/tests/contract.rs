//! The assembled router against packages/contracts/openapi.yaml (the Go
//! server's contract tests): every documented operation is mounted, the
//! health response advertises only documented capabilities, and CORS
//! preflight allows every documented request header. The API reference at
//! /api/docs is served, with its scripts, by this server alone.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use earthly_music_server::app::{self, AppState};
use earthly_music_server::config::Config;
use earthly_music_server::{db, dependencies};
use http_body_util::BodyExt;
use serde_json::Value;
use std::path::Path;
use tower::ServiceExt;

const ORIGIN: &str = "https://app.example";

fn contract() -> Value {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../packages/contracts/openapi.yaml"),
    )
    .expect("read contract");
    serde_yaml_ng::from_str(&text).expect("parse contract")
}

async fn router(directory: &Path) -> axum::Router {
    let migrations = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let pool = db::open_and_migrate(directory.join("app.db").to_str().unwrap(), &migrations)
        .await
        .expect("database");
    let managed = directory.join("managed");
    let config = Config::from_lookup(|name| match name {
        "MANAGED_STORAGE_PATH" => Some(managed.to_string_lossy().into_owned()),
        "APP_VERSION" => Some("contract-test".to_owned()),
        // Nothing here may reach the real Radio Browser catalog.
        "RADIO_BROWSER_BASE_URL" => Some("http://127.0.0.1:9".to_owned()),
        "ARTIST_INFO_ENABLED" => Some("false".to_owned()),
        _ => None,
    })
    .expect("config");
    let mut config = config;
    config.cors_origins = vec![ORIGIN.to_owned()];
    app::router(AppState::new(
        config,
        dependencies::probe_system().await,
        pool,
    ))
}

async fn send(
    router: &axum::Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    // Streams such as the Queue event feed never end; a status and the
    // first second of body are enough here.
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        response.into_body().collect(),
    )
    .await
    .map(|collected| collected.expect("body").to_bytes().to_vec())
    .unwrap_or_default();
    (status, headers, body)
}

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

#[tokio::test(flavor = "multi_thread")]
async fn mounts_every_documented_operation() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    let contract = contract();
    let mut missing = Vec::new();
    let mut checked = 0;
    let parameter = regex::Regex::new(r"\{[^}]+\}").unwrap();
    for (path, item) in contract["paths"].as_object().expect("paths") {
        for method in METHODS {
            let Some(operation) = item.get(method) else {
                continue;
            };
            checked += 1;
            let uri = parameter.replace_all(path, "contract-probe");
            let request = Request::builder()
                .method(method.to_uppercase().as_str())
                .uri(uri.as_ref())
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(if method == "get" { "" } else { "{}" }))
                .unwrap();
            let (status, headers, body) = send(&router, request).await;
            let is_spa = headers
                .get(header::CONTENT_TYPE)
                .is_some_and(|value| value.to_str().unwrap_or_default().starts_with("text/html"))
                && path.starts_with("/api/");
            if status == StatusCode::METHOD_NOT_ALLOWED
                || is_spa
                || (status == StatusCode::NOT_FOUND && body.is_empty() && !path.contains("/stream"))
            {
                missing.push(format!(
                    "{} {path} ({})",
                    method.to_uppercase(),
                    operation["operationId"]
                ));
            }
        }
    }
    assert!(checked > 50, "only {checked} operations documented");
    let mut ids = std::collections::HashSet::new();
    for item in contract["paths"].as_object().unwrap().values() {
        for method in METHODS {
            if let Some(id) = item
                .get(method)
                .and_then(|operation| operation["operationId"].as_str())
            {
                assert!(ids.insert(id.to_owned()), "operationId {id} is used twice");
            }
        }
    }
    assert!(
        missing.is_empty(),
        "documented but not mounted: {missing:#?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn advertises_only_documented_capabilities() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    let request = Request::get("/api/v1/health").body(Body::empty()).unwrap();
    let (status, _, body) = send(&router, request).await;
    assert_eq!(status, StatusCode::OK);
    let health: Value = serde_json::from_slice(&body).unwrap();
    // The deploy script reads this before restarting the server.
    assert_eq!(health["uploadsInProgress"], 0);
    let advertised: Vec<&str> = health["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    let contract = contract();
    let documentation = contract["components"]["schemas"]["HealthResponse"]["properties"]["capabilities"]["description"]
        .as_str()
        .expect("capabilities description");
    // Conditional capabilities are documented even when this server does
    // not advertise them.
    for capability in advertised.iter().copied().chain([
        earthly_music_server::api::TRACK_WAVEFORM_CAPABILITY,
        earthly_music_server::api::EXTERNAL_SOURCE_CAPABILITY,
    ]) {
        assert!(
            documentation.contains(capability),
            "capability {capability:?} is not documented"
        );
    }
    for required in [
        "managed-import.v1",
        "managed-import-batches.v1",
        "managed-track-deletion.v1",
        "managed-track-replacement.v1",
        "managed-album-deletion.v1",
    ] {
        assert!(
            advertised.contains(&required),
            "capability {required:?} is missing"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cors_allows_every_documented_request_header() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    let contract = contract();
    let mut names = std::collections::BTreeSet::new();
    for item in contract["paths"].as_object().unwrap().values() {
        let operations = METHODS.iter().filter_map(|method| item.get(*method));
        for parameters in std::iter::once(item)
            .chain(operations)
            .filter_map(|value| value["parameters"].as_array())
        {
            for parameter in parameters {
                let parameter = match parameter.get("$ref").and_then(Value::as_str) {
                    Some(reference) => {
                        let name = reference.rsplit('/').next().unwrap();
                        &contract["components"]["parameters"][name]
                    }
                    None => parameter,
                };
                if parameter["in"] == "header" {
                    names.insert(parameter["name"].as_str().unwrap().to_owned());
                }
            }
        }
    }
    assert!(
        !names.is_empty(),
        "the contract documents no request headers"
    );
    for name in names {
        let request = Request::builder()
            .method(Method::OPTIONS)
            .uri("/api/v1/contract")
            .header(header::ORIGIN, ORIGIN)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, &name)
            .body(Body::empty())
            .unwrap();
        let (status, headers, _) = send(&router, request).await;
        let allowed = headers
            .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
            .map(|value| value.to_str().unwrap().to_lowercase())
            .unwrap_or_default();
        assert!(
            status.is_success() && allowed.contains(&name.to_lowercase()),
            "documented header {name} is not allowed by CORS preflight (status {status}, allow {allowed:?})"
        );
    }
}

/// Every `/api/v1` route the server source registers is in the contract.
/// Routes are always registered as `.route("<path>", …)`, so the paths can
/// be read from the source even when a call spans lines.
#[test]
fn documents_every_mounted_api_path() {
    let parameter = regex::Regex::new(r"\{[^}]+\}").unwrap();
    let normalize = |path: &str| parameter.replace_all(path, "{}").into_owned();
    let contract = contract();
    let documented: std::collections::HashSet<String> = contract["paths"]
        .as_object()
        .unwrap()
        .keys()
        .map(|path| normalize(path))
        .collect();
    let route = regex::Regex::new(r#"\.route\(\s*"(/api/v1/[^"]*)""#).unwrap();
    let mut mounted = std::collections::BTreeSet::new();
    let mut stack = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && !path.to_string_lossy().ends_with("_test.rs")
            {
                let text = std::fs::read_to_string(&path).unwrap();
                mounted.extend(route.captures_iter(&text).map(|found| normalize(&found[1])));
            }
        }
    }
    assert!(
        mounted.len() > 40,
        "found only {} mounted paths",
        mounted.len()
    );
    let undocumented: Vec<_> = mounted
        .iter()
        .filter(|path| !documented.contains(*path))
        .collect();
    assert!(
        undocumented.is_empty(),
        "mounted but not documented: {undocumented:#?}"
    );
}

// A page on another domain rebound to 127.0.0.1 sends its own Host; only
// loopback names reach the API (DNS rebinding).
#[tokio::test(flavor = "multi_thread")]
async fn only_loopback_hosts_are_answered() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    for (host, expected) in [
        ("127.0.0.1:8090", StatusCode::OK),
        ("localhost:5173", StatusCode::OK),
        ("[::1]:8090", StatusCode::OK),
        ("attacker.example:8090", StatusCode::FORBIDDEN),
        ("127.0.0.1.attacker.example", StatusCode::FORBIDDEN),
    ] {
        let request = Request::get("/api/v1/health")
            .header(header::HOST, host)
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = send(&router, request).await;
        assert_eq!(status, expected, "{host}");
    }
}

// A cross-site form can POST text/plain without a CORS preflight; such
// bodies are refused before any handler reads them as JSON.
#[tokio::test(flavor = "multi_thread")]
async fn form_bodies_are_refused_on_writes() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    let body = r#"{"result":{"stationUuid":"x","streamUrl":"https://evil.example/p","pad":"="}}"#;
    for content_type in [
        Some("text/plain"),
        Some("application/x-www-form-urlencoded"),
        Some("multipart/form-data; boundary=x"),
        None,
    ] {
        let mut request = Request::post("/api/v1/radio/preview");
        if let Some(content_type) = content_type {
            request = request.header(header::CONTENT_TYPE, content_type);
        }
        let request = request
            .header(header::CONTENT_LENGTH, body.len())
            .body(Body::from(body))
            .unwrap();
        let (status, _, _) = send(&router, request).await;
        assert_eq!(
            status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "{content_type:?}"
        );
    }
    let request = Request::patch("/api/v1/preferences")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let (status, _, _) = send(&router, request).await;
    assert_ne!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

// A body-less no-cors POST needs no preflight and carries no Content-Type,
// but the browser still names the page's Origin; only this server's own
// pages and the CORS allowlist may change state.
#[tokio::test(flavor = "multi_thread")]
async fn writes_from_other_origins_are_refused() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    for (origin, expected_forbidden) in [
        (Some("https://evil.example"), true),
        (Some("null"), true),
        (Some(ORIGIN), false),
        (Some("http://127.0.0.1:8090"), false),
        (None, false),
    ] {
        let mut request =
            Request::post("/api/v1/import-batches").header(header::HOST, "127.0.0.1:8090");
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        let (status, _, _) = send(&router, request.body(Body::empty()).unwrap()).await;
        assert_eq!(
            status == StatusCode::FORBIDDEN,
            expected_forbidden,
            "{origin:?}: {status}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_web_client_fallback_serves_only_reads_of_its_own_paths() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    for (method, path) in [
        (Method::GET, "/api/nonexistent"),
        (Method::GET, "/api"),
        (Method::PUT, "/api/v1/nothing"),
    ] {
        let request = Request::builder()
            .method(&method)
            .uri(path)
            .header(header::HOST, "127.0.0.1:8090")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::empty())
            .unwrap();
        let (status, _, body) = send(&router, request).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
        let body: Value = serde_json::from_slice(&body).expect("JSON error");
        assert_eq!(body["code"], "not_found", "{method} {path}");
    }
    for method in [Method::PUT, Method::DELETE, Method::POST] {
        let request = Request::builder()
            .method(&method)
            .uri("/")
            .header(header::HOST, "127.0.0.1:8090")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::empty())
            .unwrap();
        let (status, headers, _) = send(&router, request).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert_eq!(headers[header::ALLOW], "GET, HEAD", "{method}");
    }
    // Without a built Web Client the handler answers an empty 404 instead.
    for path in ["/", "/library/albums"] {
        let (status, _, _) = get(&router, path).await;
        assert!(
            matches!(status, StatusCode::OK | StatusCode::NOT_FOUND),
            "{path}: {status}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn library_lists_refuse_what_the_contract_does_not_allow() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    for path in [
        "/api/v1/library/tracks?limit=abc",
        "/api/v1/library/tracks?offset=-1",
        "/api/v1/library/tracks?artistId=abc",
        "/api/v1/library/albums?limit=501",
        "/api/v1/library/albums?artistId=abc",
        "/api/v1/library/artists?offset=1.5",
    ] {
        let (status, _, body) = get(&router, path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        let body: Value = serde_json::from_slice(&body).expect("JSON error");
        assert_eq!(body["code"], "bad_request", "{path}");
    }
    let (status, _, _) = get(
        &router,
        "/api/v1/library/tracks?limit=500&offset=0&artistId=67e55044-10b1-426f-9247-bb680e5fe0c8",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

async fn get(router: &axum::Router, path: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let request = Request::get(path)
        .header(header::HOST, "127.0.0.1:8090")
        .body(Body::empty())
        .unwrap();
    send(router, request).await
}

// Scalar's API reference (ADR 0035): the page and every script it loads come
// from this server, and its Content-Security-Policy allows no other origin.
#[tokio::test(flavor = "multi_thread")]
async fn api_reference_is_served_with_its_scripts() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(directory.path()).await;
    let (status, headers, body) = get(&router, "/api/docs").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    let html = String::from_utf8(body).unwrap();
    assert!(html.contains(r#"<div id="app">"#), "{html}");
    assert!(
        !html.contains("https://"),
        "the page links another host: {html}"
    );

    let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    for directive in [
        "default-src 'none'",
        "script-src 'self'",
        "connect-src 'self'",
        "font-src 'self'",
        "style-src 'self' 'unsafe-inline'",
    ] {
        assert!(
            policy.split(';').any(|part| part.trim() == directive),
            "{directive} missing from {policy}"
        );
    }
    let scripts: Vec<String> = regex::Regex::new(r#"<script src="([^"]+)""#)
        .unwrap()
        .captures_iter(&html)
        .map(|found| found[1].to_owned())
        .collect();
    assert!(
        scripts.contains(&"/api/docs/scalar/standalone.js".to_owned()),
        "{scripts:?}"
    );
    for script in scripts {
        let (status, headers, body) = get(&router, &script).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{script}; run `bash scripts/sync-static.sh api-reference` (after pnpm install)"
        );
        let content_type = headers[header::CONTENT_TYPE].to_str().unwrap();
        assert!(
            content_type.starts_with("text/javascript")
                || content_type.starts_with("application/javascript"),
            "{script}: {content_type}"
        );
        assert!(!body.is_empty(), "{script} is empty");
    }
    let (status, _, _) = get(&router, "/api/docs/scalar/missing.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
