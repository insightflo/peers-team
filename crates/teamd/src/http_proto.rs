//! Pure-stdlib HTTP/1.1 request parser, response writer, and multi-threaded SSE EventBus.

use serde::Serialize;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum allowed HTTP request body size (4 MiB).
pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Maximum allowed HTTP request line + header block size (32 KiB).
pub const MAX_HEADER_BYTES: usize = 32 * 1024;

/// Maximum allowed number of HTTP request header lines.
pub const MAX_HEADER_COUNT: usize = 128;

/// Default total time allowed to receive the HTTP request line and headers (10 seconds).
pub const DEFAULT_HEADER_READ_TIMEOUT_SEC: u64 = 10;

/// Default total time allowed to receive the HTTP request body after headers complete (30 seconds).
pub const DEFAULT_BODY_READ_TIMEOUT_SEC: u64 = 30;

/// Default SSE keepalive interval (15 seconds).
pub const DEFAULT_SSE_KEEPALIVE_SEC: u64 = 15;

const SSE_CHANNEL_CAPACITY: usize = 128;

/// Supported HTTP methods for teamd.
const ALLOWED_METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// Errors returned while parsing an HTTP/1.1 request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpParseError {
    EmptyRequest,
    MalformedRequestLine(String),
    UnsupportedMethod(String),
    MalformedHeader(String),
    HeadersTooLarge(String),
    RequestTimeout(String),
    InvalidContentLength(String),
    BodyTooLarge(usize),
    Io(String),
}

impl std::fmt::Display for HttpParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyRequest => write!(f, "empty HTTP request"),
            Self::MalformedRequestLine(s) => write!(f, "malformed request line: {s}"),
            Self::UnsupportedMethod(m) => write!(f, "unsupported HTTP method: {m}"),
            Self::MalformedHeader(h) => write!(f, "malformed header: {h}"),
            Self::HeadersTooLarge(msg) => write!(f, "{msg}"),
            Self::RequestTimeout(msg) => write!(f, "{msg}"),
            Self::InvalidContentLength(v) => write!(f, "invalid Content-Length: {v}"),
            Self::BodyTooLarge(n) => {
                write!(f, "request body size {n} exceeds limit of {MAX_BODY_BYTES} bytes")
            }
            Self::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for HttpParseError {}

/// Parsed HTTP/1.1 request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    /// Parse a single HTTP/1.1 request from any `Read` stream (e.g., `&mut TcpStream`).
    pub fn parse<R: Read>(stream: R) -> Result<Self, HttpParseError> {
        Self::parse_inner(stream, None, |_| None)
    }

    /// Parse a single HTTP/1.1 request from a `TcpStream`, enforcing a total wall-clock
    /// deadline from entry until the end of the header block (`\r\n\r\n`), and then a
    /// separate total wall-clock deadline (`body_timeout`) while reading the request body.
    pub fn parse_tcp_with_header_deadline(
        stream: &mut TcpStream,
        header_timeout: Duration,
        body_timeout: Option<Duration>,
    ) -> Result<Self, HttpParseError> {
        Self::parse_tcp_with_header_deadline_at(
            stream,
            Instant::now() + header_timeout,
            body_timeout,
        )
    }

    /// Same as [`Self::parse_tcp_with_header_deadline`], anchored at an already-captured
    /// `header_deadline` (for example, computed when the TCP connection was accepted).
    pub fn parse_tcp_with_header_deadline_at(
        stream: &mut TcpStream,
        header_deadline: Instant,
        body_timeout: Option<Duration>,
    ) -> Result<Self, HttpParseError> {
        let wrapper = DeadlineStream {
            stream,
            deadline: Some(header_deadline),
            body_timeout,
            timeout_message: "request header read timed out",
        };
        Self::parse_inner(wrapper, Some(header_deadline), DeadlineStream::finish_headers)
    }

    fn parse_inner<R: Read>(
        stream: R,
        header_deadline: Option<Instant>,
        on_headers_done: impl FnOnce(&mut R) -> Option<Instant>,
    ) -> Result<Self, HttpParseError> {
        let mut reader = BufReader::new(stream);
        let Some(request_line) =
            read_line_bounded(&mut reader, MAX_HEADER_BYTES, header_deadline)?
        else {
            return Err(HttpParseError::EmptyRequest);
        };

        let trimmed = request_line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            return Err(HttpParseError::EmptyRequest);
        }

        let mut parts = trimmed.split_whitespace();
        let method = parts
            .next()
            .ok_or_else(|| HttpParseError::MalformedRequestLine(trimmed.to_string()))?
            .to_ascii_uppercase();
        let raw_target = parts
            .next()
            .ok_or_else(|| HttpParseError::MalformedRequestLine(trimmed.to_string()))?;
        let _version = parts
            .next()
            .ok_or_else(|| HttpParseError::MalformedRequestLine(trimmed.to_string()))?;

        if !ALLOWED_METHODS.contains(&method.as_str()) {
            return Err(HttpParseError::UnsupportedMethod(method));
        }

        let (raw_path, raw_query) = match raw_target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (raw_target, None),
        };
        let path = percent_decode(raw_path, false);
        let query = match raw_query {
            Some(q) => parse_query_string(q),
            None => HashMap::new(),
        };

        let mut headers = HashMap::new();
        let mut header_bytes = request_line.len();
        let mut header_count = 0usize;
        loop {
            let remaining = MAX_HEADER_BYTES.saturating_sub(header_bytes);
            let Some(raw_line) =
                read_line_bounded(&mut reader, remaining.max(2), header_deadline)?
            else {
                break;
            };
            let line = raw_line.trim_end_matches(&['\r', '\n'][..]);
            if line.is_empty() {
                break;
            }
            header_bytes = header_bytes.saturating_add(raw_line.len());
            if header_bytes > MAX_HEADER_BYTES {
                return Err(HttpParseError::HeadersTooLarge(format!(
                    "request headers exceed limit of {MAX_HEADER_BYTES} bytes"
                )));
            }
            header_count += 1;
            if header_count > MAX_HEADER_COUNT {
                return Err(HttpParseError::HeadersTooLarge(format!(
                    "request header count exceeds limit of {MAX_HEADER_COUNT}"
                )));
            }
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| HttpParseError::MalformedHeader(line.to_string()))?;
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }

        let content_length = match headers.get("content-length") {
            Some(raw_len) => {
                let len = raw_len
                    .parse::<usize>()
                    .map_err(|_| HttpParseError::InvalidContentLength(raw_len.clone()))?;
                if len > MAX_BODY_BYTES {
                    return Err(HttpParseError::BodyTooLarge(len));
                }
                len
            }
            None => 0,
        };

        let body_deadline = on_headers_done(reader.get_mut());

        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            read_exact_bounded(&mut reader, &mut body, body_deadline)?;
        }

        Ok(Self {
            method,
            path,
            query,
            headers,
            body,
        })
    }

    /// Case-insensitive header lookup.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(String::as_str)
    }

    /// Return a trimmed non-empty query parameter value.
    pub fn query_param(&self, key: &str) -> Option<&str> {
        self.query
            .get(key)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
    }

    /// Extract a `Bearer <token>` credential from the `Authorization` header.
    pub fn bearer_token(&self) -> Option<&str> {
        let auth = self.header("authorization")?.trim();
        let (scheme, token) = auth.split_once(char::is_whitespace)?;
        if scheme.eq_ignore_ascii_case("bearer") {
            let tok = token.trim();
            if !tok.is_empty() {
                return Some(tok);
            }
        }
        None
    }

    /// Parse the request body as JSON (empty body returns `{}`).
    pub fn json_body(&self) -> Result<serde_json::Value, String> {
        if self.body.is_empty() {
            return Ok(serde_json::json!({}));
        }
        serde_json::from_slice(&self.body).map_err(|e| format!("invalid JSON payload: {e}"))
    }
}

struct DeadlineStream<'a> {
    stream: &'a mut TcpStream,
    deadline: Option<Instant>,
    body_timeout: Option<Duration>,
    timeout_message: &'static str,
}

impl DeadlineStream<'_> {
    fn finish_headers(&mut self) -> Option<Instant> {
        let body_deadline = self.body_timeout.map(|d| Instant::now() + d);
        self.deadline = body_deadline;
        self.timeout_message = "request body read timed out";
        let _ = self.stream.set_read_timeout(self.body_timeout);
        body_deadline
    }
}

impl Read for DeadlineStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or(Duration::ZERO);
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    self.timeout_message,
                ));
            }
            // Clamp non-zero sub-millisecond remainders to 1 ms so POSIX timeval
            // never truncates to 0 (which means infinite timeout on some platforms).
            let _ = self
                .stream
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))));
        }
        self.stream.read(buf)
    }
}

fn read_exact_bounded<R: Read>(
    reader: &mut R,
    mut buf: &mut [u8],
    deadline: Option<Instant>,
) -> Result<(), HttpParseError> {
    while !buf.is_empty() {
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                return Err(HttpParseError::RequestTimeout(
                    "request body read timed out".to_string(),
                ));
            }
        }
        match reader.read(buf) {
            Ok(0) => {
                return Err(HttpParseError::Io("unexpected EOF while reading body".to_string()));
            }
            Ok(n) => {
                let tmp = buf;
                buf = &mut tmp[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if deadline.is_some()
                    && matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
            {
                return Err(HttpParseError::RequestTimeout(
                    "request body read timed out".to_string(),
                ));
            }
            Err(e) => return Err(HttpParseError::Io(e.to_string())),
        }
    }
    Ok(())
}

fn read_line_bounded<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
    deadline: Option<Instant>,
) -> Result<Option<String>, HttpParseError> {
    let mut buf = Vec::new();
    loop {
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                return Err(HttpParseError::RequestTimeout(
                    "request header read timed out".to_string(),
                ));
            }
        }
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if deadline.is_some()
                    && matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
            {
                return Err(HttpParseError::RequestTimeout(
                    "request header read timed out".to_string(),
                ));
            }
            Err(e) => return Err(HttpParseError::Io(e.to_string())),
        };
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len().saturating_add(take) > max_bytes {
                return Err(HttpParseError::HeadersTooLarge(format!(
                    "request headers exceed limit of {MAX_HEADER_BYTES} bytes"
                )));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        }
        let len = available.len();
        if buf.len().saturating_add(len) > max_bytes {
            return Err(HttpParseError::HeadersTooLarge(format!(
                "request headers exceed limit of {MAX_HEADER_BYTES} bytes"
            )));
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| HttpParseError::Io(e.to_string()))
}

/// Percent-decode a URL component. When `plus_as_space` is true, `+` becomes `' '`.
pub fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parse an application/x-www-form-urlencoded query string into a `HashMap`.
pub fn parse_query_string(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k, true), percent_decode(v, true)),
            None => (percent_decode(pair, true), String::new()),
        };
        if !k.is_empty() {
            map.insert(k, v);
        }
    }
    map
}

/// HTTP/1.1 response builder and writer with automatic CORS headers.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub extra_headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Construct a JSON response (`application/json; charset=utf-8`).
    pub fn json<T: Serialize>(status: u16, value: T) -> Self {
        let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            status,
            content_type: Some("application/json; charset=utf-8".to_string()),
            extra_headers: Vec::new(),
            body,
        }
    }

    /// Construct an HTML response (`text/html; charset=utf-8`).
    pub fn html(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type: Some("text/html; charset=utf-8".to_string()),
            extra_headers: Vec::new(),
            body: body.into(),
        }
    }

    /// Construct an empty response (e.g., `204 No Content` for CORS `OPTIONS`).
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: None,
            extra_headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Append an additional HTTP response header.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_headers.push((name.into(), value.into()));
        self
    }

    /// Write the full HTTP/1.1 response (including CORS headers) to `stream`.
    pub fn write_to<W: Write>(&self, stream: &mut W) -> io::Result<()> {
        let reason = status_reason(self.status);
        write!(
            stream,
            "HTTP/1.1 {} {}\r\n\
             Access-Control-Allow-Origin: *\r\n\
             Access-Control-Allow-Methods: GET, POST, PATCH, DELETE, OPTIONS\r\n\
             Access-Control-Allow-Headers: Content-Type, Authorization, Mcp-Session-Id, X-Device-Token\r\n\
             Access-Control-Expose-Headers: Mcp-Session-Id\r\n",
            self.status, reason
        )?;
        if let Some(ct) = &self.content_type {
            write!(stream, "Content-Type: {ct}\r\n")?;
        }
        for (name, val) in &self.extra_headers {
            write!(stream, "{name}: {val}\r\n")?;
        }
        write!(
            stream,
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            self.body.len()
        )?;
        if !self.body.is_empty() {
            stream.write_all(&self.body)?;
        }
        stream.flush()
    }
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Default)]
struct EventBusInner {
    subscribers: Vec<SyncSender<String>>,
    closed: bool,
}

/// Multi-threaded pub/sub broadcast bus for Server-Sent Events.
#[derive(Clone, Default)]
pub struct EventBus {
    inner: Arc<Mutex<EventBusInner>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Subscribe to receive formatted SSE `event: update` frames.
    pub fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = mpsc::sync_channel(SSE_CHANNEL_CAPACITY);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.closed {
            guard.subscribers.push(tx);
        }
        rx
    }

    /// Broadcast an SSE update frame to all live subscribers, pruning disconnected ones.
    pub fn broadcast(&self, reason: &str) {
        self.broadcast_with_extra(reason, None);
    }

    /// Broadcast an SSE update frame with optional extra JSON fields.
    pub fn broadcast_with_extra(
        &self,
        reason: &str,
        extra: Option<&serde_json::Map<String, serde_json::Value>>,
    ) {
        let mut payload = serde_json::Map::new();
        payload.insert("ts".to_string(), serde_json::json!(now_ms()));
        payload.insert("reason".to_string(), serde_json::json!(reason));
        if let Some(extra_map) = extra {
            for (k, v) in extra_map {
                payload.insert(k.clone(), v.clone());
            }
        }
        let json_str = serde_json::Value::Object(payload).to_string();
        let frame = format!("event: update\ndata: {json_str}\n\n");

        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.subscribers.retain(|tx| match tx.try_send(frame.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
        });
    }

    /// Current number of registered subscribers (before next prune).
    pub fn subscriber_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .subscribers
            .len()
    }

    /// Close the bus, disconnecting all active SSE streams.
    pub fn close(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed = true;
        guard.subscribers.clear();
    }
}

/// Serve a long-lived SSE response on `stream` using the default 15-second keepalive.
pub fn serve_sse(stream: &mut TcpStream, bus: &EventBus) {
    serve_sse_with_keepalive(stream, bus, Duration::from_secs(DEFAULT_SSE_KEEPALIVE_SEC));
}

/// Serve a long-lived SSE response on `stream` with a configurable keepalive duration.
pub fn serve_sse_with_keepalive<W: Write>(stream: &mut W, bus: &EventBus, keepalive: Duration) {
    let header = "HTTP/1.1 200 OK\r\n\
        Access-Control-Allow-Origin: *\r\n\
        Access-Control-Allow-Methods: GET, POST, PATCH, DELETE, OPTIONS\r\n\
        Access-Control-Allow-Headers: Content-Type, Authorization\r\n\
        Content-Type: text/event-stream; charset=utf-8\r\n\
        Cache-Control: no-cache\r\n\
        Connection: keep-alive\r\n\r\n\
        : connected\n\n";

    if stream.write_all(header.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    let rx = bus.subscribe();
    loop {
        match rx.recv_timeout(keepalive) {
            Ok(frame) => {
                if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if stream.write_all(b": ping\n\n").is_err() || stream.flush().is_err() {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn parses_query_decode_and_case_insensitive_headers() {
        let raw = "GET /api/tasks?project_id=proj%2D1&q=hello+world%20%ED%85%8C%EC%8A%A4%ED%8A%B8 HTTP/1.1\r\n\
                   Host: localhost:7878\r\n\
                   X-Custom-Header:  Value123 \r\n\
                   Authorization: Bearer tok-secret-1\r\n\
                   \r\n";
        let req = HttpRequest::parse(Cursor::new(raw.as_bytes())).expect("parse GET");
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/api/tasks");
        assert_eq!(req.query_param("project_id"), Some("proj-1"));
        assert_eq!(req.query_param("q"), Some("hello world 테스트"));
        assert_eq!(req.header("x-custom-header"), Some("Value123"));
        assert_eq!(req.header("X-CUSTOM-HEADER"), Some("Value123"));
        assert_eq!(req.bearer_token(), Some("tok-secret-1"));
        assert!(req.body.is_empty());
    }

    #[test]
    fn parses_post_json_body_with_exact_content_length() {
        let payload = r#"{"title":"작업 A","priority":"P0"}"#;
        let raw = format!(
            "POST /api/tasks HTTP/1.1\r\n\
             Content-Type: application/json\r\n\
             Content-Length: {}\r\n\
             \r\n\
             {}EXTRA_IGNORED",
            payload.len(),
            payload
        );
        let req = HttpRequest::parse(Cursor::new(raw.as_bytes())).expect("parse POST");
        assert_eq!(req.method, "POST");
        assert_eq!(req.body, payload.as_bytes());
        let json = req.json_body().expect("json body");
        assert_eq!(json["title"], "작업 A");
        assert_eq!(json["priority"], "P0");
    }

    #[test]
    fn rejects_body_over_4mb_limit() {
        let raw = format!(
            "POST /api/evidence HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY_BYTES + 1
        );
        let err = HttpRequest::parse(Cursor::new(raw.as_bytes())).unwrap_err();
        assert_eq!(err, HttpParseError::BodyTooLarge(MAX_BODY_BYTES + 1));
    }

    #[test]
    fn enforces_header_size_and_count_limits() {
        // Exactly at MAX_HEADER_BYTES succeeds.
        let req_line = "GET /health HTTP/1.1\r\n";
        let prefix = "X-Pad: ";
        let suffix = "\r\n";
        let pad_len = MAX_HEADER_BYTES - req_line.len() - prefix.len() - suffix.len();
        let exact = format!("{req_line}{prefix}{}{suffix}\r\n", "a".repeat(pad_len));
        assert!(HttpRequest::parse(Cursor::new(exact.as_bytes())).is_ok());

        // One byte over MAX_HEADER_BYTES fails with HeadersTooLarge.
        let over = format!("{req_line}{prefix}{}{suffix}\r\n", "a".repeat(pad_len + 1));
        assert!(matches!(
            HttpRequest::parse(Cursor::new(over.as_bytes())),
            Err(HttpParseError::HeadersTooLarge(_))
        ));

        // Exactly MAX_HEADER_COUNT headers succeeds; MAX_HEADER_COUNT + 1 fails.
        let mut at_limit = String::from(req_line);
        for i in 0..MAX_HEADER_COUNT {
            at_limit.push_str(&format!("X-H-{i}: v\r\n"));
        }
        at_limit.push_str("\r\n");
        assert!(HttpRequest::parse(Cursor::new(at_limit.as_bytes())).is_ok());

        let mut over_count = String::from(req_line);
        for i in 0..=MAX_HEADER_COUNT {
            over_count.push_str(&format!("X-H-{i}: v\r\n"));
        }
        over_count.push_str("\r\n");
        assert!(matches!(
            HttpRequest::parse(Cursor::new(over_count.as_bytes())),
            Err(HttpParseError::HeadersTooLarge(_))
        ));

        // 431 response status line reason phrase.
        let mut buf = Vec::new();
        HttpResponse::json(431, serde_json::json!({"error": "too large"}))
            .write_to(&mut buf)
            .unwrap();
        assert!(String::from_utf8(buf)
            .unwrap()
            .starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"));
    }

    #[test]
    fn writes_cors_options_and_json_responses() {
        let mut opt_buf = Vec::new();
        HttpResponse::empty(204).write_to(&mut opt_buf).unwrap();
        let opt_text = String::from_utf8(opt_buf).unwrap();
        assert!(opt_text.starts_with("HTTP/1.1 204 No Content\r\n"));
        assert!(opt_text.contains("Access-Control-Allow-Origin: *\r\n"));
        assert!(opt_text
            .contains("Access-Control-Allow-Methods: GET, POST, PATCH, DELETE, OPTIONS\r\n"));
        assert!(opt_text.contains(
            "Access-Control-Allow-Headers: Content-Type, Authorization, Mcp-Session-Id, X-Device-Token\r\n"
        ));
        assert!(opt_text.contains("Access-Control-Expose-Headers: Mcp-Session-Id\r\n"));
        assert!(opt_text.contains("Content-Length: 0\r\n"));

        let mut json_buf = Vec::new();
        HttpResponse::json(200, serde_json::json!({"ok": true}))
            .write_to(&mut json_buf)
            .unwrap();
        let json_text = String::from_utf8(json_buf).unwrap();
        assert!(json_text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(json_text.contains("Content-Type: application/json; charset=utf-8\r\n"));
        assert!(json_text.ends_with(r#"{"ok":true}"#));
    }

    #[test]
    fn sse_broadcast_delivers_frames_and_cleans_up_disconnected_clients() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();
        let bus = EventBus::new();
        let bus_server = bus.clone();

        let server_handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let req = HttpRequest::parse(&mut stream).expect("parse SSE request");
            assert_eq!(req.method, "GET");
            assert_eq!(req.path, "/api/team/stream");
            serve_sse_with_keepalive(&mut stream, &bus_server, Duration::from_millis(200));
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        client
            .write_all(b"GET /api/team/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        client.flush().unwrap();

        let mut reader = BufReader::new(client);
        // Read until `: connected`
        let mut saw_connected = false;
        for _ in 0..20 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == ": connected\n" {
                saw_connected = true;
                break;
            }
        }
        assert!(saw_connected, "expected initial SSE connected comment");

        // Wait until the server thread has registered its EventBus subscriber.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while bus.subscriber_count() < 1 && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            bus.subscriber_count() >= 1,
            "SSE server did not register subscriber in time"
        );

        // Broadcast an event and verify receipt
        bus.broadcast("task_updated");

        let mut event_line = String::new();
        let mut data_line = String::new();
        for _ in 0..32 {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(':') {
                continue;
            }
            if trimmed.starts_with("event:") {
                event_line = line;
            } else if trimmed.starts_with("data:") {
                data_line = line;
                break;
            }
        }
        assert_eq!(event_line.trim(), "event: update");
        let payload: serde_json::Value =
            serde_json::from_str(data_line.trim_start_matches("data:").trim()).unwrap();
        assert_eq!(payload["reason"], "task_updated");
        assert!(payload["ts"].as_i64().unwrap() > 0);

        // Close client & bus; verify disconnected subscriber is cleaned up
        drop(reader);
        bus.close();
        server_handle.join().unwrap();
        assert_eq!(bus.subscriber_count(), 0);
    }

    #[test]
    fn event_bus_prunes_dropped_receivers_on_broadcast() {
        let bus = EventBus::new();
        let rx1 = bus.subscribe();
        let rx2 = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 2);

        drop(rx1);
        bus.broadcast("prune_test");
        assert_eq!(bus.subscriber_count(), 1);

        let frame = rx2.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(frame.contains("event: update\n"));
        assert!(frame.contains("\"reason\":\"prune_test\""));
    }

    #[test]
    fn header_deadline_applies_across_trickling_lines_and_formats_408() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let started = Instant::now();
            let result = HttpRequest::parse_tcp_with_header_deadline(
                &mut stream,
                Duration::from_millis(450),
                Some(Duration::from_secs(2)),
            );
            (result, started.elapsed())
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        client
            .write_all(b"GET /health HTTP/1.1\r\n")
            .expect("send request line");
        client.flush().unwrap();

        // Keep sending header lines faster than the total deadline so a
        // per-read socket timeout would keep resetting indefinitely.
        for i in 0..10 {
            thread::sleep(Duration::from_millis(120));
            if client
                .write_all(format!("X-Line-{i}: v\r\n").as_bytes())
                .is_err()
                || client.flush().is_err()
            {
                break;
            }
        }

        let (result, elapsed) = server.join().unwrap();
        assert!(
            matches!(result, Err(HttpParseError::RequestTimeout(_))),
            "expected RequestTimeout, got {result:?}"
        );
        assert!(
            elapsed >= Duration::from_millis(400) && elapsed < Duration::from_millis(1500),
            "unexpected deadline duration: {elapsed:?}"
        );

        let mut buf = Vec::new();
        HttpResponse::json(408, serde_json::json!({"error": "timeout"}))
            .write_to(&mut buf)
            .unwrap();
        assert!(String::from_utf8(buf)
            .unwrap()
            .starts_with("HTTP/1.1 408 Request Timeout\r\n"));
    }

    #[test]
    fn header_deadline_restores_body_timeout_for_valid_posts() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            HttpRequest::parse_tcp_with_header_deadline(
                &mut stream,
                Duration::from_millis(180),
                Some(Duration::from_secs(3)),
            )
            .expect("parse POST with slow body")
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        let body = r#"{"ok":true}"#;
        let headers = format!(
            "POST /api/test HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        client.write_all(headers.as_bytes()).unwrap();
        client.flush().unwrap();
        // Wait past the 180 ms header deadline before sending the body.
        thread::sleep(Duration::from_millis(280));
        client.write_all(body.as_bytes()).unwrap();
        client.flush().unwrap();

        let req = server.join().unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.body, body.as_bytes());
    }

    #[test]
    fn body_deadline_applies_across_trickling_body_bytes_and_formats_408_and_429() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let started = Instant::now();
            let result = HttpRequest::parse_tcp_with_header_deadline(
                &mut stream,
                Duration::from_secs(2),
                Some(Duration::from_millis(400)),
            );
            (result, started.elapsed())
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        client
            .write_all(b"POST /api/tasks HTTP/1.1\r\nHost: localhost\r\nContent-Length: 20\r\n\r\n")
            .expect("send headers");
        client.flush().unwrap();

        // Drip one body byte every 100ms so a sliding per-read timeout would keep resetting.
        for _ in 0..10 {
            thread::sleep(Duration::from_millis(100));
            if client.write_all(b"x").is_err() || client.flush().is_err() {
                break;
            }
        }

        let (result, elapsed) = server.join().unwrap();
        match result {
            Err(HttpParseError::RequestTimeout(msg)) => {
                assert!(msg.contains("body"), "unexpected timeout message: {msg}");
            }
            other => panic!("expected body RequestTimeout, got {other:?}"),
        }
        assert!(
            elapsed >= Duration::from_millis(350) && elapsed < Duration::from_millis(1500),
            "unexpected body deadline duration: {elapsed:?}"
        );

        let mut buf = Vec::new();
        HttpResponse::json(429, serde_json::json!({"error": "rate limit"}))
            .with_header("Retry-After", "12")
            .write_to(&mut buf)
            .unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert!(text.starts_with("HTTP/1.1 429 Too Many Requests\r\n"));
        assert!(text.contains("Retry-After: 12\r\n"));
    }

    #[test]
    fn body_within_deadline_completes_across_chunks() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            HttpRequest::parse_tcp_with_header_deadline(
                &mut stream,
                Duration::from_secs(2),
                Some(Duration::from_secs(2)),
            )
            .expect("parse chunked-arrival body within deadline")
        });

        let mut client = TcpStream::connect(addr).expect("connect");
        let body = r#"{"title":"ok"}"#;
        let headers = format!(
            "POST /api/tasks HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        client.write_all(headers.as_bytes()).unwrap();
        client.flush().unwrap();
        for chunk in body.as_bytes().chunks(5) {
            thread::sleep(Duration::from_millis(40));
            client.write_all(chunk).unwrap();
            client.flush().unwrap();
        }

        let req = server.join().unwrap();
        assert_eq!(req.body, body.as_bytes());
    }
}
