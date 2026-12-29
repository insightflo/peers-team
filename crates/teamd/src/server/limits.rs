//! Payload size limits, per-member request/proposal rate limits, and pagination helpers.

use crate::http_proto::HttpResponse;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Maximum UTF-8 byte length for a task `description` on create or update (64 KiB).
pub const MAX_TASK_DESCRIPTION_BYTES: usize = 64 * 1024;

/// Maximum UTF-8 byte length for a task/thread comment or note body (16 KiB).
pub const MAX_COMMENT_BODY_BYTES: usize = 16 * 1024;

/// Maximum byte length for an evidence payload (256 KiB).
pub const MAX_EVIDENCE_PAYLOAD_BYTES: usize = 256 * 1024;

/// Maximum number of task proposals an invited member may create per window.
pub const MEMBER_PROPOSAL_RATE_LIMIT: usize = 20;

/// Sliding window for invited-member proposal creation limits (10 minutes).
pub const MEMBER_PROPOSAL_RATE_WINDOW_SEC: u64 = 600;

/// Maximum number of requests an invited member may send per window.
pub const MEMBER_REQUEST_RATE_LIMIT: usize = 120;

/// Sliding window for invited-member general request limits (1 minute).
pub const MEMBER_REQUEST_RATE_WINDOW_SEC: u64 = 60;

/// Default page size for timeline and audit read endpoints.
pub const DEFAULT_TIMELINE_LIMIT: usize = 50;

/// Maximum page size for timeline and audit read endpoints.
pub const MAX_TIMELINE_LIMIT: usize = 200;

const MAX_RATE_KEYS: usize = 4_096;

/// Check that a byte count does not exceed `max_bytes`, returning a neutral error message.
pub fn validate_byte_size(field: &str, actual: usize, max_bytes: usize) -> Result<(), String> {
    if actual > max_bytes {
        return Err(format!(
            "{field} exceeds maximum size of {max_bytes} bytes (got {actual} bytes)."
        ));
    }
    Ok(())
}

/// Validate an optional string field inside a JSON object against `max_bytes`.
pub fn validate_json_str_size(
    body: &Value,
    key: &str,
    label: &str,
    max_bytes: usize,
) -> Result<(), String> {
    if let Some(s) = body.get(key).and_then(Value::as_str) {
        validate_byte_size(label, s.len(), max_bytes)?;
    }
    Ok(())
}

/// Validate serialized JSON byte size for an evidence payload.
pub fn validate_evidence_payload_json(payload: &Value) -> Result<(), String> {
    let size = serde_json::to_vec(payload).map(|v| v.len()).unwrap_or(0);
    validate_byte_size("evidence payload", size, MAX_EVIDENCE_PAYLOAD_BYTES)
}

/// Build an HTTP `413 Payload Too Large` JSON response.
pub fn payload_too_large_response(message: String) -> HttpResponse {
    HttpResponse::json(
        413,
        json!({
            "code": "payload_too_large",
            "error": message,
        }),
    )
}

/// Details returned when a per-member sliding-window limit is exceeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitExceeded {
    pub scope: &'static str,
    pub limit: usize,
    pub window_sec: u64,
    pub retry_after_sec: u64,
}

impl RateLimitExceeded {
    pub fn message(&self) -> String {
        format!(
            "Rate limit exceeded for {} (limit: {} per {}s). Retry after {}s.",
            self.scope, self.limit, self.window_sec, self.retry_after_sec
        )
    }

    pub fn to_http_response(&self) -> HttpResponse {
        HttpResponse::json(
            429,
            json!({
                "code": "rate_limit_exceeded",
                "error": self.message(),
                "scope": self.scope,
                "limit": self.limit,
                "window_sec": self.window_sec,
                "retry_after_sec": self.retry_after_sec,
            }),
        )
        .with_header("Retry-After", self.retry_after_sec.to_string())
    }
}

struct WindowEntry {
    id: u64,
    at: Instant,
}

struct SlidingWindow {
    scope: &'static str,
    max_events: usize,
    window: Duration,
    next_id: AtomicU64,
    buckets: Mutex<HashMap<String, VecDeque<WindowEntry>>>,
}

impl SlidingWindow {
    fn new(scope: &'static str, max_events: usize, window_sec: u64) -> Self {
        Self {
            scope,
            max_events: max_events.max(1),
            window: Duration::from_secs(window_sec.max(1)),
            next_id: AtomicU64::new(1),
            buckets: Mutex::new(HashMap::new()),
        }
    }

    fn try_acquire_at(&self, key: &str, now: Instant) -> Result<u64, RateLimitExceeded> {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if buckets.len() >= MAX_RATE_KEYS && !buckets.contains_key(key) {
            let window = self.window;
            buckets.retain(|_, q| {
                q.back()
                    .is_some_and(|e| now.saturating_duration_since(e.at) < window)
            });
        }
        let queue = buckets.entry(key.to_string()).or_default();
        while queue
            .front()
            .is_some_and(|e| now.saturating_duration_since(e.at) >= self.window)
        {
            queue.pop_front();
        }
        if queue.len() >= self.max_events {
            let oldest = queue.front().map(|e| e.at).unwrap_or(now);
            let remaining = self
                .window
                .saturating_sub(now.saturating_duration_since(oldest));
            let retry_after_sec = ((remaining.as_millis() + 999) / 1000).max(1) as u64;
            return Err(RateLimitExceeded {
                scope: self.scope,
                limit: self.max_events,
                window_sec: self.window.as_secs(),
                retry_after_sec,
            });
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        queue.push_back(WindowEntry { id, at: now });
        Ok(id)
    }

    fn release(&self, key: &str, id: u64) {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(queue) = buckets.get_mut(key) {
            if let Some(pos) = queue.iter().position(|e| e.id == id) {
                queue.remove(pos);
            }
            if queue.is_empty() {
                buckets.remove(key);
            }
        }
    }
}

/// Shared per-member sliding-window rate limiter for general requests and proposal creation.
pub struct MemberRateLimiter {
    requests: SlidingWindow,
    proposals: Arc<SlidingWindow>,
}

impl Default for MemberRateLimiter {
    fn default() -> Self {
        Self::new(
            MEMBER_REQUEST_RATE_LIMIT,
            MEMBER_REQUEST_RATE_WINDOW_SEC,
            MEMBER_PROPOSAL_RATE_LIMIT,
            MEMBER_PROPOSAL_RATE_WINDOW_SEC,
        )
    }
}

impl MemberRateLimiter {
    pub fn new(
        request_limit: usize,
        request_window_sec: u64,
        proposal_limit: usize,
        proposal_window_sec: u64,
    ) -> Self {
        Self {
            requests: SlidingWindow::new("member_requests", request_limit, request_window_sec),
            proposals: Arc::new(SlidingWindow::new(
                "member_proposals",
                proposal_limit,
                proposal_window_sec,
            )),
        }
    }

    /// Record a general request for `person_id` or return a limit error.
    pub fn check_request(&self, person_id: &str) -> Result<(), RateLimitExceeded> {
        self.check_request_at(person_id, Instant::now())
    }

    pub fn check_request_at(
        &self,
        person_id: &str,
        now: Instant,
    ) -> Result<(), RateLimitExceeded> {
        self.requests.try_acquire_at(person_id, now).map(|_| ())
    }

    /// Reserve a proposal creation slot for `person_id`.
    /// Call [`ProposalPermit::commit`] once creation succeeds; dropping uncommitted releases it.
    pub fn try_acquire_proposal(&self, person_id: &str) -> Result<ProposalPermit, RateLimitExceeded> {
        self.try_acquire_proposal_at(person_id, Instant::now())
    }

    pub fn try_acquire_proposal_at(
        &self,
        person_id: &str,
        now: Instant,
    ) -> Result<ProposalPermit, RateLimitExceeded> {
        let id = self.proposals.try_acquire_at(person_id, now)?;
        Ok(ProposalPermit {
            window: Arc::clone(&self.proposals),
            key: person_id.to_string(),
            id,
            committed: false,
        })
    }
}

/// RAII reservation for a single member proposal creation slot.
pub struct ProposalPermit {
    window: Arc<SlidingWindow>,
    key: String,
    id: u64,
    committed: bool,
}

impl ProposalPermit {
    /// Keep the reserved slot in the sliding window after creation succeeds.
    pub fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for ProposalPermit {
    fn drop(&mut self) {
        if !self.committed {
            self.window.release(&self.key, self.id);
        }
    }
}

/// Parsed pagination parameters for timeline and audit queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pagination {
    pub limit: usize,
    pub offset: usize,
    pub has_explicit_offset: bool,
}

/// Parse optional `limit` and `offset` query strings into bounded [`Pagination`].
pub fn parse_query_pagination(
    raw_limit: Option<&str>,
    raw_offset: Option<&str>,
) -> Result<Pagination, String> {
    let limit = match raw_limit {
        Some(raw) => {
            let n = raw
                .parse::<i64>()
                .map_err(|_| "limit must be a valid integer.".to_string())?;
            if n < 0 {
                return Err("limit must be a non-negative integer.".to_string());
            }
            n.clamp(1, MAX_TIMELINE_LIMIT as i64) as usize
        }
        None => DEFAULT_TIMELINE_LIMIT,
    };
    let (offset, has_explicit_offset) = match raw_offset {
        Some(raw) => {
            let n = raw
                .parse::<i64>()
                .map_err(|_| "offset must be a valid integer.".to_string())?;
            if n < 0 {
                return Err("offset must be a non-negative integer.".to_string());
            }
            (n as usize, true)
        }
        None => (0, false),
    };
    Ok(Pagination {
        limit,
        offset,
        has_explicit_offset,
    })
}

/// Sliced page result with total count and continuation flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
    pub has_more: bool,
}

/// Slice `all` forward using `(offset, limit)`.
pub fn paginate_vec<T>(mut all: Vec<T>, limit: usize, offset: usize) -> Page<T> {
    let total = all.len();
    let bounded_limit = limit.clamp(1, MAX_TIMELINE_LIMIT);
    let start = offset.min(total);
    let end = start.saturating_add(bounded_limit).min(total);
    let items = if start < end {
        all.drain(start..end).collect()
    } else {
        Vec::new()
    };
    let has_more = end < total;
    Page {
        items,
        total,
        limit: bounded_limit,
        offset: start,
        has_more,
    }
}

/// Slice `all` keeping the most recent `limit` entries in chronological order (used when `offset` is omitted).
pub fn paginate_tail<T>(mut all: Vec<T>, limit: usize) -> Page<T> {
    let total = all.len();
    let bounded_limit = limit.clamp(1, MAX_TIMELINE_LIMIT);
    let start = total.saturating_sub(bounded_limit);
    let items = if start > 0 {
        all.split_off(start)
    } else {
        all
    };
    let has_more = start > 0;
    Page {
        items,
        total,
        limit: bounded_limit,
        offset: start,
        has_more,
    }
}
