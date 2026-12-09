//! HTTP for client metrics: only known names, so a client cannot invent
//! Sentry series, and nothing but a number and which client sent it. And
//! the clients' errors: their Sentry SDK's envelopes, of which only error
//! events go on, through this server's own Sentry client (ADR 0043).

use crate::app::AppState;
use crate::observability;
use crate::respond::ApiError;
use axum::body::Bytes;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use sentry::Hub;
use sentry::protocol::{Envelope, Event};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_METRICS: usize = 32;
/// Anything longer than this is not a measurement.
const MAX_VALUE: f64 = 600_000.0;
/// A page's error with its breadcrumbs is a few KiB.
const MAX_ERROR_ENVELOPE: usize = 256 * 1024;

/// The names a client may report, with `true` for a duration in milliseconds.
const KNOWN_METRICS: &[(&str, bool)] = &[
    ("client.page.ttfb", true),
    ("client.page.fcp", true),
    ("client.page.lcp", true),
    ("client.page.cls", false),
    ("client.interaction.inp", true),
    ("client.playback.start", true),
    ("client.playback.takeover", true),
    ("client.route.change", true),
    ("client.image.load", true),
    ("client.frame.long", true),
    ("client.api.request", true),
    ("client.import.dialog_open", true),
    ("client.import.upload", true),
    ("client.import.stalled", true),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientMetrics {
    client: String,
    metrics: Vec<ClientMetric>,
}

#[derive(Deserialize)]
struct ClientMetric {
    name: String,
    value: f64,
    route: Option<String>,
}

/// A page or API route template; anything else, a concrete ID among them,
/// is dropped so it cannot become a Sentry series of its own.
fn route_label(route: Option<&str>) -> Option<&str> {
    route.filter(|route| {
        route.len() <= 96
            && route.starts_with('/')
            && route
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "/_${}.-".contains(c))
            && !route.split('/').any(looks_like_id)
    })
}

/// A UUID or a long run of digits, which templates never have.
fn looks_like_id(segment: &str) -> bool {
    segment.len() >= 8 && segment.chars().filter(char::is_ascii_digit).count() >= 4
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/client-metrics", post(report))
        .route("/api/v1/client-errors", post(report_errors))
}

fn client_label(client: &str) -> Option<&'static str> {
    match client {
        "web" => Some("web"),
        "desktop" => Some("desktop"),
        _ => None,
    }
}

async fn report(Json(body): Json<ClientMetrics>) -> Result<StatusCode, ApiError> {
    let client = client_label(&body.client).ok_or_else(|| {
        ApiError::bad_request("client must be web or desktop").with_field("client")
    })?;
    if body.metrics.len() > MAX_METRICS {
        return Err(ApiError::bad_request("too many metrics").with_field("metrics"));
    }
    for metric in &body.metrics {
        let known = KNOWN_METRICS.iter().find(|(name, _)| *name == metric.name);
        // An unknown name is a newer client, not a fault.
        let Some((name, is_duration)) = known else {
            continue;
        };
        if metric.value.is_finite() && (0.0..=MAX_VALUE).contains(&metric.value) {
            let route = route_label(metric.route.as_deref());
            observability::client_metric(name, metric.value, *is_duration, client, route);
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn report_errors(body: Bytes) -> Result<StatusCode, ApiError> {
    if body.len() > MAX_ERROR_ENVELOPE {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "error report is too large",
        ));
    }
    forward_errors(&body).ok_or_else(|| ApiError::bad_request("body must be a Sentry envelope"))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sends the envelope's error events with this server's client and DSN, so
/// `before_send` scrubs them like the server's own; the envelope's headers,
/// its DSN among them, are not used, nor the client's environment. Sessions,
/// transactions, attachments and anything else are dropped. Without
/// `SENTRY_DSN` nothing is sent.
fn forward_errors(body: &[u8]) -> Option<usize> {
    let events = event_payloads(body)?
        .into_iter()
        .map(|payload| {
            let mut value: Value = serde_json::from_slice(payload).ok()?;
            let images = sourcemap_images(&mut value);
            let event: Event<'static> = serde_json::from_value(value).ok()?;
            Some((event, images))
        })
        .collect::<Option<Vec<_>>>()?;
    let Some(client) = Hub::current().client() else {
        return Some(0);
    };
    let mut sent = 0;
    for (mut event, images) in events {
        // The SDK says "production"; the deployment's own name wins.
        event.environment = None;
        let Some(event) = client.prepare_event(event, None) else {
            continue;
        };
        let Ok(mut payload) = serde_json::to_value(&event) else {
            continue;
        };
        if !images.is_empty() {
            payload["debug_meta"] = json!({ "images": images });
        }
        let payload = payload.to_string();
        let mut envelope = json!({ "event_id": event.event_id }).to_string();
        envelope.push('\n');
        envelope.push_str(&json!({ "type": "event", "length": payload.len() }).to_string());
        envelope.push('\n');
        envelope.push_str(&payload);
        if let Ok(envelope) = Envelope::from_bytes_raw(envelope.into_bytes()) {
            client.send_envelope(envelope);
            sent += 1;
        }
    }
    Some(sent)
}

/// Takes the event's debug images out, keeping only the `sourcemap` ones by
/// which Sentry finds the uploaded source map (ADR 0043). The Rust SDK's
/// `Event` has no such type and would refuse the whole event.
fn sourcemap_images(event: &mut Value) -> Vec<Value> {
    let Some(debug_meta) = event.as_object_mut().and_then(|e| e.remove("debug_meta")) else {
        return Vec::new();
    };
    let Some(images) = debug_meta.get("images").and_then(Value::as_array) else {
        return Vec::new();
    };
    images
        .iter()
        .filter(|image| image["type"] == "sourcemap")
        .filter_map(|image| {
            let debug_id = image["debug_id"].as_str()?;
            let code_file = image["code_file"].as_str()?;
            Some(json!({ "type": "sourcemap", "debug_id": debug_id, "code_file": code_file }))
        })
        .collect()
}

/// The payloads of an envelope's event items, read here because
/// `Envelope::from_slice` refuses an event with a `sourcemap` debug image.
fn event_payloads(body: &[u8]) -> Option<Vec<&[u8]>> {
    #[derive(Deserialize)]
    struct ItemHeader {
        #[serde(rename = "type")]
        kind: String,
        length: Option<usize>,
    }
    let (header, mut rest) = split_line(body);
    serde_json::from_slice::<serde_json::Map<String, Value>>(header).ok()?;
    let mut events = Vec::new();
    while !rest.is_empty() {
        let (line, after) = split_line(rest);
        if line.is_empty() {
            rest = after;
            continue;
        }
        let item: ItemHeader = serde_json::from_slice(line).ok()?;
        let (payload, after) = match item.length {
            Some(length) => {
                let payload = after.get(..length)?;
                let after = &after[length..];
                (payload, after.strip_prefix(b"\n").unwrap_or(after))
            }
            None => split_line(after),
        };
        if item.kind == "event" {
            events.push(payload);
        }
        rest = after;
    }
    Some(events)
}

fn split_line(bytes: &[u8]) -> (&[u8], &[u8]) {
    match bytes.iter().position(|&byte| byte == b'\n') {
        Some(end) => (&bytes[..end], &bytes[end + 1..]),
        None => (bytes, &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SentryConfig;

    #[test]
    fn only_error_events_go_on_and_are_scrubbed() {
        let config = SentryConfig {
            dsn: "https://public@sentry.example/1".parse().expect("dsn"),
            environment: "test".to_owned(),
            traces_sample_rate: 1.0,
        };
        let body = concat!(
            r#"{"event_id":"9ec79c33ec9942ab8353589fcb2e04dc","dsn":"https://key@elsewhere.example/9"}"#,
            "\n",
            r#"{"type":"event"}"#,
            "\n",
            r#"{"event_id":"9ec79c33ec9942ab8353589fcb2e04dc","platform":"javascript","environment":"production","message":"failed GET /api/v1/library/albums/abc123","request":{"url":"https://music.example/albums/abc123?q=x"},"tags":{"client":"web"},"debug_meta":{"images":[{"type":"sourcemap","code_file":"https://music.example/assets/index.js","debug_id":"751ea446-ec7d-4527-a0cd-c763e70c59f5"}]}}"#,
            "\n",
            r#"{"type":"attachment","length":5,"filename":"a.txt"}"#,
            "\n",
            "hello\n",
        );
        let envelopes = sentry::test::with_captured_envelopes_options(
            || assert_eq!(forward_errors(body.as_bytes()), Some(1)),
            crate::observability::client_options(&config, "9.9.9"),
        );
        let [envelope] = envelopes.as_slice() else {
            panic!("one envelope, got {}", envelopes.len());
        };
        let mut bytes = Vec::new();
        envelope.to_writer(&mut bytes).expect("envelope bytes");
        let text = String::from_utf8(bytes).expect("utf-8");
        let event: Value =
            serde_json::from_str(text.lines().nth(2).expect("event line")).expect("event");
        assert_eq!(event["platform"], "javascript");
        assert_eq!(event["environment"], "test");
        assert_eq!(event["tags"]["client"], "web");
        assert_eq!(event.get("request"), None);
        assert_eq!(event["message"], "failed GET /api/v1/library/albums/<id>");
        // Sentry finds the uploaded source map by this debug ID (ADR 0043).
        assert_eq!(
            event["debug_meta"]["images"],
            json!([{
                "type": "sourcemap",
                "code_file": "https://music.example/assets/index.js",
                "debug_id": "751ea446-ec7d-4527-a0cd-c763e70c59f5",
            }])
        );
    }

    #[test]
    fn anything_but_an_envelope_is_refused_and_nothing_goes_without_sentry() {
        assert_eq!(forward_errors(b"not an envelope"), None);
        let empty = br#"{"event_id":"9ec79c33ec9942ab8353589fcb2e04dc"}"#;
        assert_eq!(forward_errors(empty), Some(0));
    }

    #[test]
    fn only_the_two_clients_are_labels() {
        assert_eq!(client_label("web"), Some("web"));
        assert_eq!(client_label("desktop"), Some("desktop"));
        assert_eq!(client_label("anything else"), None);
    }

    #[test]
    fn only_route_templates_are_labels() {
        for route in [
            "/library/albums/$albumId",
            "/api/v1/library/albums/{id}/cover",
            "/",
        ] {
            assert_eq!(route_label(Some(route)), Some(route));
        }
        for route in [
            "/api/v1/library/albums/3f2a9c1e-7b4d-4e8a-9c2f-1a2b3c4d5e6f",
            "/search?q=private",
            "library",
            &format!("/{}", "a".repeat(96)),
        ] {
            assert_eq!(route_label(Some(route)), None, "{route}");
        }
        assert_eq!(route_label(None), None);
    }
}
