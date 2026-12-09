//! Opt-in reporting to the owner's own Sentry (ADR 0033). Nothing here
//! starts without `SENTRY_DSN`: no client, no transport, no tracing layer,
//! and every call below is then a no-op.
//!
//! What is sent: errors and panics, `info` and `warn` lines as Sentry logs,
//! one transaction per request named by its route template, child spans
//! for its database work (the SQL text, whose values are `?` placeholders),
//! outside services and slow local work, a transaction for each Track
//! stream's body, and metrics for how long the server's and the clients'
//! work takes. What is never sent:
//! request URLs, query strings, search queries, ids in paths, headers,
//! client addresses, and URLs or file paths in free text, which
//! [`scrub_text`] replaces before anything leaves the process.

use crate::config::SentryConfig;
use axum::body::Body;
use axum::extract::{MatchedPath, Request};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use futures_util::StreamExt;
use sentry::protocol::{
    Context, Event, Log, LogAttribute, SpanId, SpanStatus, TraceContext, Unit, Value,
};
use sentry::{Hub, SentryFutureExt, TransactionContext, TransactionOrSpan};
use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// The name every event carries instead of the host's name.
const SERVER_NAME: &str = "music-server";

/// What replaces a URL or a file path in text sent to Sentry.
const URL: &str = "<url>";
const PATH: &str = "<path>";
const REDACTED: &str = "<redacted>";
/// What replaces a path segment of an `/api/` path that is not a route word.
const ID: &str = "<id>";

/// Envelopes waiting to be sent. The transport sends one at a time, a few per
/// second through a tunnel, so its default of 30 loses the transactions of a
/// single page load.
const TRANSPORT_QUEUE: usize = 1024;

/// The fixed words of the API's paths (packages/contracts/openapi.yaml).
/// Any other segment of an `/api/` path is an id, a token or a name: an
/// External Track id or an HLS resource token decodes to page and media
/// URLs, and an album key can spell out the album.
const ROUTE_WORDS: &[&str] = &[
    "albums",
    "api",
    "artists",
    "artwork",
    "auth",
    "biography",
    "catalog",
    "client-errors",
    "client-metrics",
    "clock",
    "commands",
    "confirm",
    "countries",
    "cover",
    "deletion",
    "events",
    "external",
    "file",
    "health",
    "heartbeat",
    "import",
    "import-batches",
    "import-history",
    "imports",
    "items",
    "join",
    "leave",
    "library",
    "listen-together",
    "login",
    "logout",
    "lyrics",
    "me",
    "now-playing",
    "online-genres",
    "photo",
    "play-counts",
    "playback",
    "playlist.m3u8",
    "playlists",
    "popular-tracks",
    "preferences",
    "preview",
    "queue",
    "radio",
    "replacement",
    "resources",
    "room",
    "search",
    "session",
    "state",
    "stations",
    "stream",
    "tags",
    "tracks",
    "v1",
    "waveform",
];

/// The client options for `config`; tests swap in a test transport.
pub fn client_options(config: &SentryConfig, version: &str) -> sentry::ClientOptions {
    let mut options = sentry::ClientOptions::new()
        .release(format!("earthly-music-server@{version}"))
        .environment(config.environment.clone())
        .traces_sample_rate(config.traces_sample_rate)
        .send_default_pii(false)
        .server_name(SERVER_NAME)
        .max_request_body_size(sentry::MaxRequestBodySize::None)
        .transport_channel_capacity(TRANSPORT_QUEUE)
        .before_send(|event| Some(scrub_event(event)))
        .before_send_log(|log| Some(scrub_log(log)));
    options.dsn = Some(config.dsn.clone());
    options
}

/// Starts the client when Sentry is configured. Keep the guard until exit:
/// dropping it sends what is still queued.
pub fn init(config: Option<&SentryConfig>, version: &str) -> Option<sentry::ClientInitGuard> {
    config.map(|config| sentry::init(client_options(config, version)))
}

/// The tracing layer that turns `error` lines into Sentry events and
/// `info` and `warn` lines into Sentry logs and breadcrumbs. Only this
/// crate's own spans become Sentry spans; a dependency's span fields could
/// hold URLs.
pub fn tracing_layer<S>() -> sentry::integrations::tracing::SentryLayer<S>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    sentry::integrations::tracing::layer()
        .span_filter(|metadata| metadata.target().starts_with("earthly_music_server"))
}

/// One transaction per request, named `<method> <route template>`, with
/// the request's own hub so concurrent requests keep apart. It holds the
/// method, the route template and the status: never the URL, its query or
/// path ids, headers or the client's address. A stream's transaction ends
/// when its response starts. It joins the trace of a `sentry-trace` header,
/// which ties the Desktop core's load and stream to this request.
pub async fn http_transaction(request: Request, next: Next) -> Response {
    let current = Hub::current();
    if current.client().is_none() {
        return next.run(request).await;
    }
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("fallback", MatchedPath::as_str)
        .to_owned();
    let method = request.method().as_str().to_owned();
    let hub = Arc::new(Hub::new_from_top(current));
    let headers = request
        .headers()
        .iter()
        .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)));
    let transaction = hub.start_transaction(TransactionContext::continue_from_headers(
        &format!("{method} {route}"),
        "http.server",
        headers,
    ));
    transaction.set_origin("auto.http.earthly");
    transaction.set_data("http.request.method", method.into());
    transaction.set_data("http.route", route.clone().into());
    let transaction = TransactionOrSpan::from(transaction);
    hub.configure_scope(|scope| {
        scope.set_span(Some(transaction.clone()));
        scope.set_tag("http.route", &route);
    });
    let mut finish = Finish(Some(transaction));
    let response = next.run(request).bind_hub(hub).await;
    finish.respond(response.status());
    response
}

/// Finishes the request's transaction, as aborted when the client went away
/// before the response.
struct Finish(Option<TransactionOrSpan>);

impl Finish {
    fn respond(&mut self, status: StatusCode) {
        if let Some(transaction) = self.0.take() {
            transaction.set_data("http.response.status_code", status.as_u16().into());
            transaction.set_tag("http.status_code", status.as_u16());
            transaction.set_status(span_status(status));
            transaction.finish();
        }
    }
}

impl Drop for Finish {
    fn drop(&mut self) {
        if let Some(transaction) = self.0.take() {
            transaction.set_status(SpanStatus::Aborted);
            transaction.finish();
        }
    }
}

fn span_status(status: StatusCode) -> SpanStatus {
    match status {
        StatusCode::UNAUTHORIZED => SpanStatus::Unauthenticated,
        StatusCode::NOT_FOUND => SpanStatus::NotFound,
        StatusCode::FORBIDDEN => SpanStatus::PermissionDenied,
        StatusCode::TOO_MANY_REQUESTS => SpanStatus::ResourceExhausted,
        StatusCode::GATEWAY_TIMEOUT => SpanStatus::DeadlineExceeded,
        StatusCode::SERVICE_UNAVAILABLE => SpanStatus::Unavailable,
        status if status.is_client_error() => SpanStatus::InvalidArgument,
        status if status.is_server_error() => SpanStatus::InternalError,
        _ => SpanStatus::Ok,
    }
}

/// One step of timed work, from `offset` after its parent started.
pub struct Step {
    pub op: &'static str,
    pub offset: Duration,
    pub duration: Duration,
}

/// Steps that ran one after the other, skipping those not reached.
pub fn sequential(steps: &[(&'static str, Option<Duration>)]) -> Vec<Step> {
    let mut offset = Duration::ZERO;
    steps
        .iter()
        .filter_map(|(op, duration)| {
            let duration = (*duration)?;
            let step = Step {
                op,
                offset,
                duration,
            };
            offset += duration;
            Some(step)
        })
        .collect()
}

/// Adds work timed elsewhere (`started`, `total`) to the current request's
/// transaction as a span `op` with `steps` as its children. Nothing happens
/// outside a sampled request.
pub fn record_span(
    started: Instant,
    op: &'static str,
    total: Duration,
    data: &[(&'static str, Value)],
    steps: &[Step],
) {
    add_span(started, op, op, total, data, steps);
}

/// A database query as a span of the current request. `sql` is literal: sqlx
/// takes no other text from this crate's queries, and values are `?`, so it
/// names nothing of the Library.
pub fn record_query(started: Instant, sql: &str, idle_connections: usize) {
    add_span(
        started,
        "db.sql.query",
        sql,
        started.elapsed(),
        &[
            ("db.system", "sqlite".into()),
            ("db.pool.idle", idle_connections.into()),
        ],
        &[],
    );
}

fn add_span(
    started: Instant,
    op: &str,
    description: &str,
    total: Duration,
    data: &[(&'static str, Value)],
    steps: &[Step],
) {
    let Some(parent) = sentry::configure_scope(|scope| scope.get_span()) else {
        return;
    };
    let start = SystemTime::now()
        .checked_sub(started.elapsed())
        .unwrap_or_else(SystemTime::now);
    let span = TransactionOrSpan::from(parent.start_child_with_details(
        op,
        description,
        SpanId::default(),
        start,
    ));
    for (key, value) in data {
        span.set_data(key, value.clone());
    }
    for step in steps {
        let step_start = start + step.offset;
        span.start_child_with_details(step.op, step.op, SpanId::default(), step_start)
            .finish_with_timestamp(step_start + step.duration);
    }
    span.finish_with_timestamp(start + total);
}

/// How long an outside service took, as a metric and a span of the current
/// request, by host: the only part of its address that names no Artist,
/// Album, Track or search.
pub fn outbound_request(url: &str, started: Instant, worked: bool) {
    let host = url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    let outcome = if worked { "ok" } else { "failed" };
    let total = started.elapsed();
    distribution_ms(
        "outbound.request.duration",
        total,
        &[("host", host.as_str()), ("outcome", outcome)],
    );
    record_span(
        started,
        "http.client",
        total,
        &[
            ("server.address", host.as_str().into()),
            ("outcome", outcome.into()),
        ],
        &[],
    );
}

/// A duration metric in milliseconds, tied to the current trace.
pub fn distribution_ms(
    name: &'static str,
    duration: Duration,
    attributes: &[(&'static str, &str)],
) {
    distribution(
        name,
        duration.as_secs_f64() * 1000.0,
        Unit::Millisecond,
        attributes,
    );
}

pub fn distribution(
    name: &'static str,
    value: f64,
    unit: Unit,
    attributes: &[(&'static str, &str)],
) {
    if Hub::current().client().is_none() {
        return;
    }
    let mut metric = sentry::metrics::distribution(name, value).unit(unit);
    for (key, value) in attributes {
        metric = metric.attribute(*key, *value);
    }
    metric.capture();
}

pub fn distribution_bytes(name: &'static str, bytes: u64, attributes: &[(&'static str, &str)]) {
    distribution(name, bytes as f64, Unit::Byte, attributes);
}

/// A number a client measured, labelled with which client it was and, when
/// it said, which page or API route.
pub fn client_metric(
    name: &str,
    value: f64,
    is_duration: bool,
    client: &'static str,
    route: Option<&str>,
) {
    if Hub::current().client().is_none() {
        return;
    }
    let mut metric =
        sentry::metrics::distribution(name.to_owned(), value).attribute("client", client);
    if let Some(route) = route {
        metric = metric.attribute("route", route.to_owned());
    }
    if is_duration {
        metric.unit(Unit::Millisecond).capture();
    } else {
        metric.capture();
    }
}

fn outcome(status: StatusCode) -> &'static str {
    if status.is_success() { "ok" } else { "failed" }
}

/// Middleware body: how long a route took, and whether it worked.
pub async fn timed(name: &'static str, request: Request, next: Next) -> Response {
    let started = Instant::now();
    let response = next.run(request).await;
    distribution_ms(
        name,
        started.elapsed(),
        &[("outcome", outcome(response.status()))],
    );
    response
}

/// Where an upload's time went: waiting for the uploader's next bytes
/// (their connection, the network, a proxy or tunnel), the free-space check,
/// writing to disk, and hashing (CPU). The rest is this server's own work.
pub struct UploadPhases {
    started: Instant,
    network: Duration,
    longest_network: Duration,
    pub space: Duration,
    pub disk: Duration,
    pub hash: Duration,
}

impl UploadPhases {
    pub fn start() -> Self {
        Self {
            started: Instant::now(),
            network: Duration::ZERO,
            longest_network: Duration::ZERO,
            space: Duration::ZERO,
            disk: Duration::ZERO,
            hash: Duration::ZERO,
        }
    }

    pub fn network(&mut self, waited: Duration) {
        self.network += waited;
        self.longest_network = self.longest_network.max(waited);
    }

    /// Metrics for every upload, and a span with one child per phase on the
    /// request's transaction.
    pub fn finish(&self, bytes: u64, outcome: &'static str) {
        let total = self.started.elapsed();
        let attributes = [("outcome", outcome)];
        distribution_ms("import.upload.network", self.network, &attributes);
        distribution_ms(
            "import.upload.network_longest",
            self.longest_network,
            &attributes,
        );
        distribution_ms("import.upload.space_check", self.space, &attributes);
        distribution_ms("import.upload.disk", self.disk, &attributes);
        distribution_ms("import.upload.hash", self.hash, &attributes);
        record_span(
            self.started,
            "import.upload.stage",
            total,
            &[
                ("upload.bytes", bytes.into()),
                ("upload.outcome", outcome.into()),
                (
                    "upload.network_longest_ms",
                    (self.longest_network.as_secs_f64() * 1000.0).into(),
                ),
            ],
            &sequential(&[
                ("upload.network", Some(self.network)),
                ("upload.space_check", Some(self.space)),
                ("upload.disk", Some(self.disk)),
                ("upload.hash", Some(self.hash)),
            ]),
        );
    }
}

static UPLOADS_IN_PROGRESS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Uploads whose body is still arriving. They have no database row yet, so
/// a deploy must ask the server before restarting it.
pub fn uploads_in_progress() -> usize {
    UPLOADS_IN_PROGRESS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Counts an upload for as long as it runs, also when its connection drops.
struct UploadInProgress;

impl UploadInProgress {
    fn start() -> Self {
        UPLOADS_IN_PROGRESS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self
    }
}

impl Drop for UploadInProgress {
    fn drop(&mut self) {
        UPLOADS_IN_PROGRESS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Middleware body for an upload: [`timed`], how much arrived, and its
/// speed. Counted in [`uploads_in_progress`] while it runs.
pub async fn timed_upload(
    name: &'static str,
    bytes: &'static str,
    request: Request,
    next: Next,
) -> Response {
    let _counted = UploadInProgress::start();
    let started = Instant::now();
    let length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let response = timed(name, request, next).await;
    if let Some(length) = length.filter(|_| response.status().is_success()) {
        distribution_bytes(bytes, length, &[]);
        let seconds = started.elapsed().as_secs_f64();
        if seconds > 0.0 {
            // Bytes per second; Sentry has no rate unit.
            distribution(
                "import.upload.speed",
                length as f64 / seconds,
                Unit::Byte,
                &[],
            );
        }
    } else if !response.status().is_success() {
        // A dropped connection or a refused file: the duration alone hides it.
        count(
            "import.upload.failed",
            &[("status", response.status().as_str())],
        );
    }
    response
}

#[derive(Default)]
struct Wait {
    total: Duration,
    longest: Duration,
}

impl Wait {
    fn add(&mut self, waited: Duration) {
        self.total += waited;
        self.longest = self.longest.max(waited);
    }
}

/// How a stream's time divides between waiting for its source's next chunk
/// and waiting for its reader to take the last one. This tells a stalled
/// source from a reader that stopped reading, and it counts a stream left
/// open: the reader's last wait ends when the stream does.
struct Turns {
    source: Wait,
    reader: Wait,
    since: Instant,
    at_source: bool,
}

impl Turns {
    fn new() -> Self {
        Self {
            source: Wait::default(),
            reader: Wait::default(),
            since: Instant::now(),
            at_source: false,
        }
    }

    fn turn(&mut self) {
        let waited = self.since.elapsed();
        self.since = Instant::now();
        if self.at_source {
            self.source.add(waited);
        } else {
            self.reader.add(waited);
        }
        self.at_source = !self.at_source;
    }
}

/// Reports a body when it ends, however it ends: its duration and size as
/// metrics, and all of it as a transaction in the trace of the request whose
/// transaction ended when the body started.
struct StreamedBody {
    name: &'static str,
    duration: &'static str,
    bytes: &'static str,
    started: Instant,
    sent: u64,
    /// `Content-Length`: hyper stops at that many bytes without asking for
    /// the end, so reaching it is the end.
    length: Option<u64>,
    turns: Turns,
    /// Until the body ends, the reader may still close it.
    outcome: &'static str,
    request: Option<TraceContext>,
}

impl StreamedBody {
    fn chunk<E>(&mut self, chunk: Option<&Result<bytes::Bytes, E>>) {
        match chunk {
            Some(Ok(chunk)) => {
                self.sent += chunk.len() as u64;
                if self.length == Some(self.sent) {
                    self.outcome = "complete";
                }
            }
            Some(Err(_)) => self.outcome = "failed",
            None => self.outcome = "complete",
        }
    }

    fn trace(&self, request: &TraceContext) {
        let total = self.started.elapsed();
        let start = SystemTime::now()
            .checked_sub(total)
            .unwrap_or_else(SystemTime::now);
        let transaction = sentry::start_transaction_with_timestamp(
            TransactionContext::new_with_details(
                self.name,
                "http.server.body",
                request.trace_id,
                None,
                Some(request.span_id),
            ),
            start,
        );
        transaction.set_tag("outcome", self.outcome);
        transaction.set_data("bytes", self.sent.into());
        for (key, wait) in [
            ("source_wait_ms", self.turns.source.total),
            ("source_wait_longest_ms", self.turns.source.longest),
            ("reader_wait_ms", self.turns.reader.total),
            ("reader_wait_longest_ms", self.turns.reader.longest),
        ] {
            transaction.set_data(key, wait.as_millis().to_string().into());
        }
        transaction.set_status(match self.outcome {
            "complete" => SpanStatus::Ok,
            "failed" => SpanStatus::InternalError,
            _ => SpanStatus::Cancelled,
        });
        transaction.finish_with_timestamp(start + total);
    }
}

impl Drop for StreamedBody {
    fn drop(&mut self) {
        self.turns.turn();
        let outcome = [("outcome", self.outcome)];
        distribution_ms(self.duration, self.started.elapsed(), &outcome);
        distribution_bytes(self.bytes, self.sent, &outcome);
        if let Some(request) = &self.request {
            self.trace(request);
        }
    }
}

/// Measures `response`'s body as `name`: how long it takes to send, how much
/// it sends, what it waited on and how it ended.
pub fn measure_body(
    response: Response,
    name: &'static str,
    duration: &'static str,
    bytes: &'static str,
) -> Response {
    let report = StreamedBody {
        name,
        duration,
        bytes,
        started: Instant::now(),
        sent: 0,
        length: response
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()?.parse().ok()),
        turns: Turns::new(),
        outcome: "reader_closed",
        request: sentry::configure_scope(|scope| scope.get_span())
            .map(|span| span.get_trace_context()),
    };
    let (parts, body) = response.into_parts();
    let stream = futures_util::stream::unfold(
        (body.into_data_stream(), report),
        |(mut body, mut report)| async move {
            report.turns.turn();
            let chunk = body.next().await;
            report.turns.turn();
            report.chunk(chunk.as_ref());
            chunk.map(|chunk| (chunk, (body, report)))
        },
    )
    // `unfold` panics if polled again after its end.
    .fuse();
    Response::from_parts(parts, Body::from_stream(stream))
}

pub fn count(name: &'static str, attributes: &[(&'static str, &str)]) {
    if Hub::current().client().is_none() {
        return;
    }
    let mut metric = sentry::metrics::counter(name, 1);
    for (key, value) in attributes {
        metric = metric.attribute(*key, *value);
    }
    metric.capture();
}

/// A log line or event from the External Source, whose `error` text can
/// repeat yt-dlp's output and with it a search query or a media id.
fn is_external_source(module: Option<&str>) -> bool {
    module.is_some_and(|module| module.contains("::external_source"))
}

fn scrub_event(mut event: Event<'static>) -> Event<'static> {
    event.request = None;
    event.user = None;
    event.server_name = Some(Cow::Borrowed(SERVER_NAME));
    let external = is_external_source(event.logger.as_deref());
    scrub_option(&mut event.message);
    if let Some(entry) = &mut event.logentry {
        scrub_string(&mut entry.message);
        entry.params.iter_mut().for_each(scrub_value);
    }
    for exception in &mut event.exception.values {
        scrub_option(&mut exception.value);
    }
    for breadcrumb in &mut event.breadcrumbs.values {
        scrub_option(&mut breadcrumb.message);
        let external = is_external_source(breadcrumb.category.as_deref());
        scrub_fields(breadcrumb.data.iter_mut(), external);
    }
    scrub_fields(event.extra.iter_mut(), external);
    for value in event.tags.values_mut() {
        scrub_string(value);
    }
    for context in event.contexts.values_mut() {
        if let Context::Other(fields) = context {
            scrub_fields(fields.iter_mut(), external);
        }
    }
    event
}

fn scrub_log(mut log: Log) -> Log {
    scrub_string(&mut log.body);
    let external = is_external_source(
        log.attributes
            .get("code.module.name")
            .and_then(|LogAttribute(value)| value.as_str()),
    );
    for (key, LogAttribute(value)) in &mut log.attributes {
        scrub_field(key, value, external);
    }
    log
}

fn scrub_fields<'a>(fields: impl Iterator<Item = (&'a String, &'a mut Value)>, external: bool) {
    for (key, value) in fields {
        scrub_field(key, value, external);
    }
}

fn scrub_field(key: &str, value: &mut Value, external: bool) {
    if external && key == "error" {
        *value = Value::from(REDACTED);
    } else {
        scrub_value(value);
    }
}

fn scrub_value(value: &mut Value) {
    match value {
        Value::String(text) => scrub_string(text),
        Value::Array(items) => items.iter_mut().for_each(scrub_value),
        Value::Object(fields) => fields.values_mut().for_each(scrub_value),
        _ => {}
    }
}

fn scrub_option(text: &mut Option<String>) {
    if let Some(text) = text {
        scrub_string(text);
    }
}

fn scrub_string(text: &mut String) {
    if let Cow::Owned(scrubbed) = scrub_text(text) {
        *text = scrubbed;
    }
}

/// `text` with each URL replaced by `<url>` and each file path by
/// `<path>`. A file path starts at any word holding a `/` or `\` and
/// runs to the end of the text, since its directories and its file name
/// can hold spaces and punctuation (`Smith, Jane - Guns N' Roses.flac`)
/// and no word tells where it ends; it stops only before a URL or an API
/// path, which are scrubbed on their own. Whatever follows a path in
/// the same text is lost with it.
/// An API path keeps its route words, every other segment becomes
/// `<id>`, and it loses its query.
pub fn scrub_text(text: &str) -> Cow<'_, str> {
    if !text.contains(['/', '\\']) {
        return Cow::Borrowed(text);
    }
    let rest = text.trim_start();
    let mut scrubbed = String::with_capacity(text.len());
    scrubbed.push_str(&text[..text.len() - rest.len()]);
    let words = words(rest);
    let mut index = 0;
    while index < words.len() {
        let (word, space) = words[index];
        let kind = Word::of(word);
        let Word::Path { prefix, lead } = kind else {
            scrubbed.push_str(&kind.scrubbed(word));
            scrubbed.push_str(space);
            index += 1;
            continue;
        };
        let mut last = index;
        for (next, (word, _)) in words.iter().enumerate().skip(index + 1) {
            if matches!(Word::of(word), Word::Url { .. } | Word::Api { .. }) {
                break;
            }
            last = next;
        }
        let (word, space) = words[last];
        scrubbed.push_str(&format!("{prefix}{lead}{PATH}{}", suffix(word)));
        scrubbed.push_str(space);
        index = last + 1;
    }
    if scrubbed == text {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(scrubbed)
    }
}

/// `text`'s words, each with the whitespace after it.
fn words(text: &str) -> Vec<(&str, &str)> {
    let mut words = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(word_end);
        let space_end = after
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(after.len());
        words.push((word, &after[..space_end]));
        rest = &after[space_end..];
    }
    words
}

/// A word's opening punctuation and what follows it, without its closing
/// punctuation.
fn trim(word: &str) -> (&str, &str) {
    const OPENING: &[char] = &['(', '[', '{', '<', '"', '\'', '`'];
    const CLOSING: &[char] = &[')', ']', '}', '>', '"', '\'', '`', ',', '.', ';', ':', '!'];
    let core = word.trim_start_matches(OPENING);
    let prefix = &word[..word.len() - core.len()];
    (prefix, core.trim_end_matches(CLOSING))
}

/// A route template's parameter, such as `{external_track_id}`.
fn is_route_parameter(segment: &str) -> bool {
    // At the end of a word, `}` is trimmed as closing punctuation.
    segment
        .strip_prefix('{')
        .map(|name| name.strip_suffix('}').unwrap_or(name))
        .is_some_and(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic() || c == '_')
        })
}

/// A word's closing punctuation.
fn suffix(word: &str) -> &str {
    let (prefix, core) = trim(word);
    &word[prefix.len() + core.len()..]
}

/// What one word of free text is.
enum Word<'a> {
    Plain,
    /// `before` is what precedes the URL's scheme in the word.
    Url {
        prefix: &'a str,
        before: &'a str,
    },
    Api {
        prefix: &'a str,
        lead: &'a str,
        route: &'a str,
    },
    /// `lead` is a `key=` before the path, which stays.
    Path {
        prefix: &'a str,
        lead: &'a str,
    },
}

impl<'a> Word<'a> {
    fn of(word: &'a str) -> Self {
        if !word.contains(['/', '\\']) {
            return Self::Plain;
        }
        let (prefix, core) = trim(word);
        if let Some(scheme) = core.find("://") {
            // The scheme's own letters go with the URL; `char_indices`
            // keeps the cut on a character boundary.
            let start = core[..scheme]
                .char_indices()
                .rev()
                .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
                .map_or(0, |(index, c)| index + c.len_utf8());
            return Self::Url {
                prefix,
                before: &core[..start],
            };
        }
        let path_start = core.find(['/', '\\', '~']).unwrap_or(0);
        let (lead, path) = core.split_at(path_start);
        // `name=/x/y` or `C:\x`: what precedes a path stays only if it is a key.
        let lead = if lead.ends_with('=') { lead } else { "" };
        if let Some(api) = path.strip_prefix("/api/") {
            let route = api.split(['?', '#']).next().unwrap_or_default();
            if !route.contains('\\') {
                return Self::Api {
                    prefix,
                    lead,
                    route,
                };
            }
        }
        Self::Path { prefix, lead }
    }

    /// `word` scrubbed, when it stands alone.
    fn scrubbed(&self, word: &'a str) -> Cow<'a, str> {
        let suffix = suffix(word);
        match self {
            Self::Plain => Cow::Borrowed(word),
            Self::Url { prefix, before } => Cow::Owned(format!("{prefix}{before}{URL}{suffix}")),
            Self::Api {
                prefix,
                lead,
                route,
            } => {
                let route: Vec<&str> = route
                    .split('/')
                    .map(|segment| {
                        // `<id` is an earlier `<id>` whose `>` was trimmed;
                        // `{external_track_id}` is a route template's.
                        if segment.is_empty()
                            || ROUTE_WORDS.contains(&segment)
                            || segment == "<id"
                            || is_route_parameter(segment)
                        {
                            segment
                        } else {
                            ID
                        }
                    })
                    .collect();
                Cow::Owned(format!("{prefix}{lead}/api/{}{suffix}", route.join("/")))
            }
            Self::Path { prefix, lead } => Cow::Owned(format!("{prefix}{lead}{PATH}{suffix}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_counts_until_it_ends_or_its_connection_drops() {
        // Other tests may upload at the same time: compare with the start.
        let before = uploads_in_progress();
        let finished = UploadInProgress::start();
        let dropped = UploadInProgress::start();
        assert!(uploads_in_progress() >= before + 2);
        drop(finished);
        // A future cancelled mid-upload drops its guard the same way.
        std::mem::drop(dropped);
        assert!(uploads_in_progress() <= before + 1);
    }
    use axum::Router;
    use axum::body::Body;
    use axum::middleware;
    use axum::routing::get;
    use sentry::protocol::EnvelopeItem;
    use tower::ServiceExt;
    use tracing_subscriber::layer::SubscriberExt;

    fn options() -> sentry::ClientOptions {
        let config = SentryConfig {
            dsn: "https://public@sentry.example/1".parse().expect("dsn"),
            environment: "test".to_owned(),
            traces_sample_rate: 1.0,
        };
        client_options(&config, "9.9.9")
    }

    #[test]
    fn nothing_starts_without_a_dsn() {
        assert!(init(None, "0.1.0").is_none());
        assert!(Hub::current().client().is_none());
        // Without a client these are no-ops.
        count("test.count", &[]);
        record_span(Instant::now(), "test", Duration::ZERO, &[], &[]);
    }

    #[test]
    fn scrubs_urls_paths_and_queries_from_text() {
        assert_eq!(scrub_text("no paths here"), Cow::Borrowed("no paths here"));
        assert_eq!(
            scrub_text("error sending request for url (https://cdn.example/a.mp3?sig=1)"),
            "error sending request for url (<url>)"
        );
        assert_eq!(
            scrub_text("open /home/me/Music/Artist/a.flac: denied"),
            "open <path>"
        );
        assert_eq!(scrub_text("path=/srv/music/a.flac."), "path=<path>.");
        assert_eq!(scrub_text(r"C:\Users\me\Music\a.flac"), "<path>");
        assert_eq!(scrub_text("~/Music/a b/c.flac"), "<path>");
        assert_eq!(
            scrub_text("GET /api/v1/library/tracks/7/stream?token=x failed"),
            "GET /api/v1/library/tracks/<id>/stream failed"
        );
        assert_eq!(scrub_text("\"hls+https://a.example/x\""), "\"<url>\"");
        assert_eq!(scrub_text("url=https://a.example/x"), "url=<url>");
    }

    #[test]
    fn api_paths_keep_only_their_route_words() {
        assert_eq!(
            scrub_text(
                "GET /api/v1/playlists/0b8f7c1e-5d2a-4e6b-9c3d-2f1a7b6e8d90/items/42 failed"
            ),
            "GET /api/v1/playlists/<id>/items/<id> failed"
        );
        assert_eq!(
            scrub_text("(/api/v1/albums/daft-punk-discovery/cover?size=1)."),
            "(/api/v1/albums/<id>/cover)."
        );
        assert_eq!(
            scrub_text(
                "/api/v1/external/tracks/eyJ1IjoiaHR0cHM6Ly9hLmV4YW1wbGUvYiJ9.c2ln/playlist.m3u8"
            ),
            "/api/v1/external/tracks/<id>/playlist.m3u8"
        );
        // A route template stays as it is.
        for template in [
            "/api/v1/external/tracks/{external_track_id}/stream",
            "/api/v1/external/tracks/{external_track_id}/resources/{resource}",
        ] {
            assert_eq!(scrub_text(template), template);
        }
        // Scrubbing twice changes nothing.
        let once = scrub_text("/api/v1/library/tracks/7/stream").into_owned();
        assert_eq!(once, "/api/v1/library/tracks/<id>/stream");
        assert_eq!(scrub_text(&once), once);
    }

    /// Every fixed word of the contract's paths is a route word, so a route
    /// keeps its shape; a word missing here would only read `<id>`.
    #[test]
    fn route_words_cover_the_contract() {
        let contract = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../packages/contracts/openapi.yaml"
        ))
        .expect("openapi.yaml");
        let mut checked = 0;
        for line in contract.lines() {
            let Some(path) = line
                .strip_prefix("  /api/")
                .and_then(|path| path.strip_suffix(':'))
            else {
                continue;
            };
            for segment in path.split('/') {
                if !segment.starts_with('{') {
                    assert!(ROUTE_WORDS.contains(&segment), "{segment} in /api/{path}");
                }
            }
            checked += 1;
        }
        assert!(checked > 10, "{checked} paths");
    }

    #[test]
    fn non_ascii_before_a_url_does_not_panic() {
        for (text, scrubbed) in [
            ("‘https://cdn.example/a.mp3’", "‘<url>"),
            ("url：https://cdn.example/a.mp3", "url：<url>"),
            ("取得https://cdn.example/a.mp3", "取得<url>"),
            ("échec«https://cdn.example/a.mp3»", "échec«<url>"),
            ("Ünïcödé https://cdn.example/a.mp3 ok", "Ünïcödé <url> ok"),
        ] {
            assert_eq!(scrub_text(text), scrubbed, "{text}");
        }
    }

    #[test]
    fn scrubbing_any_text_does_not_panic() {
        let pieces = [
            "‘", "’", "：", "取得", "é", "🎵", "\u{200b}", "\u{301}", "://", "/", "\\", "~", "=",
            "C:", "/api/", "x", " ", "\t", "(", ")", ".", "<", ">", "?", "#",
        ];
        // Every run of three pieces, then each with a URL after it.
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    let text = format!("{a}{b}{c}");
                    scrub_text(&text);
                    let text = format!("{text}https://cdn.example/a.mp3");
                    assert!(!scrub_text(&text).contains("cdn.example"), "{text}");
                }
            }
        }
    }

    #[test]
    fn paths_with_spaces_are_redacted_whole() {
        assert_eq!(
            scrub_text(r"open C:\Users\Jane Mary Smith\AppData\Roaming\a.json: denied"),
            "open <path>"
        );
        assert_eq!(
            scrub_text("read /home/jane/Music/Jane Mary Smith/Best Of/a.flac failed"),
            "read <path>"
        );
        // A file name with spaces after the last separator goes with it, up
        // to the end of the clause.
        assert_eq!(
            scrub_text("read /music/Jane Smith - Song Title.flac failed"),
            "read <path>"
        );
        assert_eq!(
            scrub_text("open /music/Jane Smith - Song Title.flac: denied, retrying"),
            "open <path>"
        );
        assert_eq!(scrub_text(r"\\nas\Music\Jane Mary Smith\a.flac"), "<path>");
        // Punctuation inside a file name does not end the path either.
        assert_eq!(
            scrub_text("read /music/Smith, Jane - Song.flac failed"),
            "read <path>"
        );
        assert_eq!(
            scrub_text("read /music/Guns N' Roses: Live.flac failed"),
            "read <path>"
        );
        // Prose with a slash: over-redacting it is acceptable.
        assert_eq!(scrub_text("the a/b ratio is high"), "the <path>");
        assert_eq!(scrub_text("a/b and c/d"), "<path>");
        // A URL or an API route after a path is not part of it.
        assert_eq!(
            scrub_text("read /srv/a b/c.flac for https://a.example/x and /api/v1/search"),
            "read <path> <url> and /api/v1/search"
        );
    }

    #[test]
    fn external_source_errors_are_redacted_and_other_fields_scrubbed() {
        let mut log = Log {
            level: sentry::protocol::LogLevel::Warn,
            body: "External Track not resolved".to_owned(),
            trace_id: None,
            timestamp: SystemTime::now(),
            severity_number: None,
            attributes: Default::default(),
        };
        log.attributes.insert(
            "code.module.name".to_owned(),
            "earthly_music_server::modules::external_source::service".into(),
        );
        log.attributes.insert(
            "error".to_owned(),
            "ERROR: [soundcloud:search] daft punk: not found".into(),
        );
        log.attributes
            .insert("file".to_owned(), "/srv/music/a.flac".into());
        let log = scrub_log(log);
        assert_eq!(log.attributes["error"].0, REDACTED);
        assert_eq!(log.attributes["file"].0, PATH);
    }

    /// A request through the transaction middleware and the tracing layer,
    /// as the server wires them, that logs an error.
    #[test]
    fn a_request_sends_its_route_template_and_a_scrubbed_error_only() {
        let router = Router::new()
            .route(
                "/api/v1/external/tracks/{external_track_id}/stream",
                get(|| async {
                    tracing::error!(
                        error = "upstream https://cdn.example/a.mp3?sig=secret-signature failed for /home/me/Music/a.flac",
                        "External Track stream failed"
                    );
                    StatusCode::BAD_GATEWAY
                }),
            )
            .layer(middleware::from_fn(http_transaction));
        let subscriber = tracing_subscriber::registry().with(tracing_layer());
        let envelopes = sentry::test::with_captured_envelopes_options(
            || {
                tracing::subscriber::with_default(subscriber, || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .build()
                        .expect("runtime");
                    let response = runtime.block_on(
                        router.oneshot(
                            axum::http::Request::get(
                                "/api/v1/external/tracks/secret-track-id/stream?q=secret-query",
                            )
                            .header("host", "127.0.0.1:8090")
                            .header("x-forwarded-for", "203.0.113.9")
                            .body(Body::empty())
                            .expect("request"),
                        ),
                    );
                    assert_eq!(
                        response.expect("response").status(),
                        StatusCode::BAD_GATEWAY
                    );
                });
            },
            options(),
        );

        let mut sent = String::new();
        let mut events = Vec::new();
        let mut transactions = Vec::new();
        for envelope in &envelopes {
            let mut bytes = Vec::new();
            envelope.to_writer(&mut bytes).expect("serialize");
            sent.push_str(&String::from_utf8_lossy(&bytes));
            for item in envelope.items() {
                match item {
                    EnvelopeItem::Event(event) => events.push(event.clone()),
                    EnvelopeItem::Transaction(transaction) => {
                        transactions.push(transaction.clone())
                    }
                    _ => {}
                }
            }
        }
        for secret in [
            "secret-track-id",
            "secret-query",
            "secret-signature",
            "cdn.example",
            "/home/me",
            "203.0.113.9",
            "127.0.0.1",
        ] {
            assert!(!sent.contains(secret), "{secret} was sent");
        }

        let [event] = events.as_slice() else {
            panic!("one event, got {}", events.len());
        };
        assert_eq!(
            event.message.as_deref(),
            Some("External Track stream failed")
        );
        assert_eq!(event.release.as_deref(), Some("earthly-music-server@9.9.9"));
        assert_eq!(event.environment.as_deref(), Some("test"));
        assert_eq!(event.server_name.as_deref(), Some(SERVER_NAME));
        assert!(event.request.is_none() && event.user.is_none());
        assert_eq!(
            event.tags.get("http.route").map(String::as_str),
            Some("/api/v1/external/tracks/{external_track_id}/stream")
        );
        assert!(sent.contains("upstream <url> failed for <path>"), "{sent}");

        let [transaction] = transactions.as_slice() else {
            panic!("one transaction, got {}", transactions.len());
        };
        assert_eq!(
            transaction.name.as_deref(),
            Some("GET /api/v1/external/tracks/{external_track_id}/stream")
        );
        assert!(transaction.request.is_none());
        let Some(Context::Trace(trace)) = transaction.contexts.get("trace") else {
            panic!("trace context");
        };
        assert_eq!(trace.op.as_deref(), Some("http.server"));
        assert_eq!(trace.status, Some(SpanStatus::InternalError));
        assert_eq!(
            trace.data.get("http.response.status_code"),
            Some(&Value::from(502))
        );
        // A tag, so stored transactions can be grouped by status.
        assert_eq!(
            transaction.tags.get("http.status_code").map(String::as_str),
            Some("502")
        );
        // The error belongs to the request's trace.
        let Some(Context::Trace(event_trace)) = event.contexts.get("trace") else {
            panic!("event trace context");
        };
        assert_eq!(event_trace.trace_id, trace.trace_id);
    }

    #[test]
    fn a_missing_sign_in_is_unauthenticated_not_invalid() {
        assert_eq!(
            span_status(StatusCode::UNAUTHORIZED),
            SpanStatus::Unauthenticated
        );
        assert_eq!(
            span_status(StatusCode::BAD_REQUEST),
            SpanStatus::InvalidArgument
        );
    }

    #[test]
    fn spans_timed_elsewhere_join_the_request() {
        let envelopes = sentry::test::with_captured_envelopes_options(
            || {
                let transaction = sentry::start_transaction(TransactionContext::new(
                    "GET /api/v1/external/search",
                    "http.server",
                ));
                sentry::configure_scope(|scope| {
                    scope.set_span(Some(transaction.clone().into()));
                });
                let started = Instant::now();
                record_span(
                    started,
                    "external_source.search",
                    Duration::from_millis(30),
                    &[("outcome", "ok".into())],
                    &sequential(&[
                        ("queue", Some(Duration::from_millis(5))),
                        ("yt_dlp", Some(Duration::from_millis(20))),
                        ("parse", None),
                    ]),
                );
                transaction.finish();
            },
            options(),
        );
        let transaction = envelopes
            .iter()
            .flat_map(|envelope| envelope.items())
            .find_map(|item| match item {
                EnvelopeItem::Transaction(transaction) => Some(transaction.clone()),
                _ => None,
            })
            .expect("transaction");
        let ops: Vec<_> = transaction
            .spans
            .iter()
            .map(|span| span.op.clone().unwrap_or_default())
            .collect();
        assert_eq!(ops.len(), 3, "{ops:?}");
        for op in ["external_source.search", "queue", "yt_dlp"] {
            assert!(ops.iter().any(|candidate| candidate == op), "{ops:?}");
        }
        let parent = transaction
            .spans
            .iter()
            .find(|span| span.op.as_deref() == Some("external_source.search"))
            .expect("parent");
        assert_eq!(parent.data.get("outcome"), Some(&Value::from("ok")));
        let yt_dlp = transaction
            .spans
            .iter()
            .find(|span| span.op.as_deref() == Some("yt_dlp"))
            .expect("yt_dlp");
        assert_eq!(yt_dlp.parent_span_id, Some(parent.span_id));
    }

    fn transactions(envelopes: &[sentry::Envelope]) -> Vec<sentry::protocol::Transaction<'static>> {
        envelopes
            .iter()
            .flat_map(|envelope| envelope.items())
            .filter_map(|item| match item {
                EnvelopeItem::Transaction(transaction) => Some((**transaction).clone()),
                _ => None,
            })
            .collect()
    }

    fn trace_of(transaction: &sentry::protocol::Transaction<'static>) -> TraceContext {
        let Some(Context::Trace(trace)) = transaction.contexts.get("trace") else {
            panic!("trace context");
        };
        (**trace).clone()
    }

    /// A stream through the request middleware, read until `read` chunks.
    fn streamed(read: usize, length: Option<u64>) -> Vec<sentry::protocol::Transaction<'static>> {
        let router = Router::new()
            .route(
                "/stream",
                get(move || async move {
                    let chunks = [Ok::<_, std::convert::Infallible>("ab"), Ok("cd")];
                    let mut response =
                        Response::new(Body::from_stream(futures_util::stream::iter(chunks)));
                    if let Some(length) = length {
                        response
                            .headers_mut()
                            .insert(header::CONTENT_LENGTH, length.into());
                    }
                    measure_body(
                        response,
                        "track.stream.body",
                        "track.stream.duration",
                        "track.stream.bytes",
                    )
                }),
            )
            .layer(middleware::from_fn(http_transaction));
        let envelopes = sentry::test::with_captured_envelopes_options(
            || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .expect("runtime");
                runtime.block_on(async {
                    let request = axum::http::Request::get("/stream")
                        .header(
                            "sentry-trace",
                            "771a43a4192642f0b136d5159a501700-1a2b3c4d5e6f7a8b",
                        )
                        .body(Body::empty())
                        .expect("request");
                    let response = router.oneshot(request).await.expect("response");
                    let mut stream = response.into_body().into_data_stream().boxed();
                    for _ in 0..read {
                        stream.next().await;
                    }
                });
            },
            options(),
        );
        transactions(&envelopes)
    }

    #[test]
    fn a_stream_body_joins_the_trace_it_was_asked_for_in() {
        let sent = streamed(usize::from(u8::MAX), None);
        let [request, body] = sent.as_slice() else {
            panic!("two transactions, got {}", sent.len());
        };
        assert_eq!(request.name.as_deref(), Some("GET /stream"));
        assert_eq!(body.name.as_deref(), Some("track.stream.body"));
        let (request, body) = (trace_of(request), trace_of(body));
        assert_eq!(
            request.trace_id.to_string(),
            "771a43a4192642f0b136d5159a501700"
        );
        assert_eq!(
            request.parent_span_id.map(|id| id.to_string()).as_deref(),
            Some("1a2b3c4d5e6f7a8b")
        );
        assert_eq!(body.trace_id, request.trace_id);
        assert_eq!(body.parent_span_id, Some(request.span_id));
        assert_eq!(body.status, Some(SpanStatus::Ok));
        assert_eq!(body.data.get("bytes"), Some(&Value::from(4)));
    }

    #[test]
    fn a_stream_the_reader_left_says_so() {
        let sent = streamed(1, Some(4));
        let body = sent
            .iter()
            .find(|transaction| transaction.name.as_deref() == Some("track.stream.body"))
            .expect("body transaction");
        assert_eq!(
            body.tags.get("outcome").map(String::as_str),
            Some("reader_closed")
        );
        let body = trace_of(body);
        assert_eq!(body.status, Some(SpanStatus::Cancelled));
        assert_eq!(body.data.get("bytes"), Some(&Value::from(2)));
    }

    /// hyper stops at `Content-Length` and drops the body unasked.
    #[test]
    fn a_body_that_reached_its_length_is_complete_though_never_asked_for_its_end() {
        let sent = streamed(2, Some(4));
        let body = sent
            .iter()
            .find(|transaction| transaction.name.as_deref() == Some("track.stream.body"))
            .expect("body transaction");
        assert_eq!(
            body.tags.get("outcome").map(String::as_str),
            Some("complete")
        );
    }

    #[test]
    fn turns_divide_the_time_between_source_and_reader() {
        let mut turns = Turns::new();
        turns.turn(); // The reader asks.
        std::thread::sleep(Duration::from_millis(20));
        turns.turn(); // The chunk arrives.
        std::thread::sleep(Duration::from_millis(40));
        turns.turn(); // The reader asks again.
        assert!(turns.source.total >= Duration::from_millis(20));
        assert!(turns.source.total < turns.reader.total);
        assert_eq!(turns.source.longest, turns.source.total);
    }

    #[test]
    fn outbound_requests_name_only_their_host() {
        let envelopes = sentry::test::with_captured_envelopes_options(
            || {
                let transaction = sentry::start_transaction(TransactionContext::new(
                    "GET /api/v1/library/tracks/{track_id}/lyrics",
                    "http.server",
                ));
                sentry::configure_scope(|scope| {
                    scope.set_span(Some(transaction.clone().into()));
                });
                outbound_request(
                    "https://lrclib.example/api/get?track_name=secret-title",
                    Instant::now(),
                    true,
                );
                transaction.finish();
            },
            options(),
        );
        let mut sent = Vec::new();
        for envelope in &envelopes {
            envelope.to_writer(&mut sent).expect("serialize");
        }
        assert!(!String::from_utf8_lossy(&sent).contains("secret-title"));
        let transaction = envelopes
            .iter()
            .flat_map(|envelope| envelope.items())
            .find_map(|item| match item {
                EnvelopeItem::Transaction(transaction) => Some(transaction.clone()),
                _ => None,
            })
            .expect("transaction");
        let [span] = transaction.spans.as_slice() else {
            panic!("one span, got {}", transaction.spans.len());
        };
        assert_eq!(span.op.as_deref(), Some("http.client"));
        assert_eq!(
            span.data.get("server.address"),
            Some(&Value::from("lrclib.example"))
        );
    }
}
