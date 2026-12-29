//! Device-local dgate watcher, schema-2 evidence builder, and idempotent outbox reporter.
//!
//! Rust port of `reporter/reporter.py` for `peers-team`:
//! - `FileOutbox`: atomic write -> `sync_all()` -> `rename()` outbox with idempotency tracking
//! - Read-only dgate SQLite inspection (`OpenFlags::SQLITE_OPEN_READ_ONLY`)
//! - Evidence bundle schema 2 builder (`docs/design.md` §5)
//! - `ReporterClient` & `ReporterDaemon` with exponential backoff (2s -> 60s) and `WakeWatch` sleep/wake recovery

use std::collections::{BTreeSet, HashMap, HashSet};
use std::env;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub const DEFAULT_MAX_FILES: usize = 500;
pub const DEFAULT_WAKE_JUMP_SEC: f64 = 10.0;
/// How often the daemon reports the device as alive. The console shows a device as slow to
/// answer after two minutes, so one lost report does not raise an alarm.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(50);
/// The bundle itself is refused, so resending the same bytes cannot succeed.
/// 401/403 are deliberately absent: they describe the device token, not the evidence,
/// and the queued bundle must survive until the token is reissued.
pub const PERMANENT_REJECT_STATUSES: [u16; 3] = [400, 409, 422];
const SENT_FILE: &str = ".sent_keys.json";
const REJECTED_FILE: &str = ".rejected_log.json";
const REJECTED_KEYS_FILE: &str = ".rejected_keys.json";
const MAX_REJECTED_LOG: usize = 500;
const CLOSED_TASK_STATUSES: [&str; 3] = ["done", "cancelled", "human_closed"];

fn is_closed_task_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("is closed") || lower.contains("task_closed") || lower.contains("human_closed")
    {
        return true;
    }
    if CLOSED_TASK_STATUSES
        .iter()
        .any(|status| lower.contains(&format!("({status})")))
    {
        return true;
    }
    let compact: String = lower.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    CLOSED_TASK_STATUSES.iter().any(|status| {
        compact.contains(&format!("\"status\":\"{status}\""))
            || compact.contains(&format!("\"task_status\":\"{status}\""))
            || compact.contains(&format!("\"code\":\"{status}\""))
    })
}

#[derive(Debug)]
pub enum ReporterError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Sqlite(rusqlite::Error),
    OutboxFull(String),
    InvalidInput(String),
    NotFound(String),
}

impl fmt::Display for ReporterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReporterError::Io(e) => write!(f, "I/O error: {e}"),
            ReporterError::Json(e) => write!(f, "JSON error: {e}"),
            ReporterError::Sqlite(e) => write!(f, "SQLite error: {e}"),
            ReporterError::OutboxFull(msg) => write!(f, "Outbox full: {msg}"),
            ReporterError::InvalidInput(msg) => write!(f, "Invalid input: {msg}"),
            ReporterError::NotFound(msg) => write!(f, "Not found: {msg}"),
        }
    }
}

impl std::error::Error for ReporterError {}

impl From<std::io::Error> for ReporterError {
    fn from(err: std::io::Error) -> Self {
        ReporterError::Io(err)
    }
}

impl From<serde_json::Error> for ReporterError {
    fn from(err: serde_json::Error) -> Self {
        ReporterError::Json(err)
    }
}

impl From<rusqlite::Error> for ReporterError {
    fn from(err: rusqlite::Error) -> Self {
        ReporterError::Sqlite(err)
    }
}

pub type Result<T> = std::result::Result<T, ReporterError>;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn now_sec_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

pub fn default_outbox_dir() -> PathBuf {
    if let Ok(home) = env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".peers-team").join("outbox");
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        if !profile.is_empty() {
            return PathBuf::from(profile).join(".peers-team").join("outbox");
        }
    }
    PathBuf::from(".peers-team").join("outbox")
}

/// Compute exponential backoff seconds capped at 60s: 2, 4, 8, 16, 32, 60, 60.
pub fn backoff_sec(attempt: u32) -> u64 {
    if attempt == 0 {
        return 2;
    }
    let exp = 2u64.saturating_pow(attempt);
    exp.min(60)
}

/// Detect a laptop sleep/wake or large clock jump by comparing both wall-clock delta
/// `|now_wall - prev_wall|` and monotonic elapsed time `elapsed_mono_sec` against
/// `expected_interval_sec + threshold_sec`.
pub fn check_wake_jump(
    prev_wall: f64,
    now_wall: f64,
    elapsed_mono_sec: f64,
    expected_interval_sec: f64,
    threshold_sec: f64,
) -> bool {
    let limit = expected_interval_sec.max(0.0) + threshold_sec.max(0.0);
    if !limit.is_finite() {
        return false;
    }
    let wall_delta = (now_wall - prev_wall).abs();
    wall_delta > limit || elapsed_mono_sec > limit
}

/// Tracks previous `(wall_sec, mono)` samples to detect OS suspend/resume or clock jumps.
#[derive(Debug, Clone)]
pub struct WakeWatch {
    threshold_sec: f64,
    wall_sec: f64,
    mono: Instant,
}

impl WakeWatch {
    pub fn new(threshold_sec: f64) -> Self {
        Self {
            threshold_sec: threshold_sec.max(0.0),
            wall_sec: now_sec_f64(),
            mono: Instant::now(),
        }
    }

    pub fn threshold_sec(&self) -> f64 {
        self.threshold_sec
    }

    /// Refresh the stored `(wall_sec, mono)` baseline sample to the current instant.
    pub fn mark(&mut self) {
        self.wall_sec = now_sec_f64();
        self.mono = Instant::now();
    }

    /// Sample current clocks against the previous `(wall_sec, mono)` sample, advance
    /// the stored sample, and return `true` when a wake or clock jump is detected.
    pub fn poll(&mut self, expected_interval_sec: f64) -> bool {
        let now_wall = now_sec_f64();
        let now_mono = Instant::now();
        let elapsed_mono_sec = now_mono.saturating_duration_since(self.mono).as_secs_f64();
        let jumped = check_wake_jump(
            self.wall_sec,
            now_wall,
            elapsed_mono_sec,
            expected_interval_sec,
            self.threshold_sec,
        );
        self.wall_sec = now_wall;
        self.mono = now_mono;
        jumped
    }
}

impl Default for WakeWatch {
    fn default() -> Self {
        Self::new(DEFAULT_WAKE_JUMP_SEC)
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Convert an idempotency key into a collision-resistant, filesystem-safe stem.
fn safe_key(idempotency_key: &str) -> String {
    let mut mapped = String::with_capacity(idempotency_key.len());
    let mut last_underscore = false;
    for ch in idempotency_key.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-' {
            mapped.push(ch);
            last_underscore = false;
        } else if !last_underscore {
            mapped.push('_');
            last_underscore = true;
        }
    }
    let mut cleaned = mapped.trim_matches(|c| c == '.' || c == '_').to_string();
    let digest = &sha256_hex(idempotency_key.as_bytes())[..12];
    if cleaned.is_empty() {
        return format!("item_{digest}");
    }
    if cleaned.len() > 160 {
        cleaned.truncate(160);
        cleaned = cleaned.trim_end_matches(|c| c == '.' || c == '_').to_string();
    }
    if cleaned.is_empty() {
        format!("item_{digest}")
    } else {
        format!("{cleaned}_{digest}")
    }
}

/// Atomically write bytes via temp file -> write_all -> sync_all -> rename.
fn atomic_write_bytes(target_path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = target_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("item");
    let tmp_name = format!(".tmp.{}.{}.{}", std::process::id(), now_ns(), file_name);
    let tmp_path = target_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);

    let write_result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, target_path)?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_result
}

fn atomic_write_json<T: Serialize>(target_path: &Path, obj: &T) -> Result<()> {
    let raw = serde_json::to_vec_pretty(obj)?;
    atomic_write_bytes(target_path, &raw)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxItem {
    pub idempotency_key: String,
    pub endpoint: String,
    pub payload: Value,
    pub created_at: u64,
    pub created_at_ns: u128,
    pub attempts: u32,
    pub next_retry_at: f64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RejectedRecord {
    pub idempotency_key: String,
    pub path: String,
    pub reason: String,
    pub rejected_at: u64,
}

#[derive(Debug, Default)]
struct OutboxState {
    sent_keys: BTreeSet<String>,
    rejected_keys: BTreeSet<String>,
    rejected: Vec<RejectedRecord>,
}

fn payload_has_task_id(payload: &Value) -> bool {
    payload
        .get("task_id")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
}

fn reserved_mapped_slots(max_files: usize) -> usize {
    if max_files >= 5 {
        (max_files / 5).max(1)
    } else {
        0
    }
}

fn is_retryable_reject_reason(reason: &str) -> bool {
    reason.contains("no recorded worker yet")
        || reason.contains("missing_coder_model")
        || reason.contains("Ambiguous fork_id")
        || (reason.contains("HTTP 400") && reason.contains("task_id is required"))
}

fn is_http_404_error(err: Option<&str>) -> bool {
    let Some(msg) = err else {
        return false;
    };
    let lower = msg.to_ascii_lowercase();
    lower.contains("http 404")
        || lower.contains("404 not found")
        || lower.contains("status 404")
        || (!lower.contains("http ") && lower.contains("not found"))
}

/// Atomic filesystem outbox with idempotency tracking and max_files cap.
pub struct FileOutbox {
    dir: PathBuf,
    max_files: usize,
    state: Mutex<OutboxState>,
}

impl FileOutbox {
    pub fn new(outbox_dir: impl Into<PathBuf>, max_files: usize) -> Result<Self> {
        let dir = outbox_dir.into();
        fs::create_dir_all(&dir)?;
        let sent_keys = Self::load_keys(&dir.join(SENT_FILE));
        let rejected_keys = Self::load_keys(&dir.join(REJECTED_KEYS_FILE));
        let rejected = Self::load_rejected(&dir.join(REJECTED_FILE));
        Ok(Self {
            dir,
            max_files: max_files.max(1),
            state: Mutex::new(OutboxState {
                sent_keys,
                rejected_keys,
                rejected,
            }),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn max_files(&self) -> usize {
        self.max_files
    }

    fn sent_path(&self) -> PathBuf {
        self.dir.join(SENT_FILE)
    }

    fn rejected_path(&self) -> PathBuf {
        self.dir.join(REJECTED_FILE)
    }

    fn load_keys(path: &Path) -> BTreeSet<String> {
        if !path.is_file() {
            return BTreeSet::new();
        }
        if let Ok(raw) = fs::read_to_string(path) {
            if let Ok(keys) = serde_json::from_str::<Vec<String>>(&raw) {
                return keys.into_iter().collect();
            }
        }
        BTreeSet::new()
    }

    fn save_sent_keys(&self, sent_keys: &BTreeSet<String>) -> Result<()> {
        let sorted: Vec<&String> = sent_keys.iter().collect();
        atomic_write_json(&self.sent_path(), &sorted)
    }

    /// Persist a refused key so directory rescans do not queue it again.
    fn remember_rejected_key(&self, idempotency_key: &str) -> Result<()> {
        let mut guard = self.state.lock().expect("outbox mutex poisoned");
        if guard.rejected_keys.insert(idempotency_key.to_string()) {
            atomic_write_json(&self.dir.join(REJECTED_KEYS_FILE), &guard.rejected_keys)?;
        }
        Ok(())
    }

    fn load_rejected(path: &Path) -> Vec<RejectedRecord> {
        if !path.is_file() {
            return Vec::new();
        }
        if let Ok(raw) = fs::read_to_string(path) {
            if let Ok(items) = serde_json::from_str::<Vec<RejectedRecord>>(&raw) {
                return items;
            }
        }
        Vec::new()
    }

    fn save_rejected(&self, rejected: &[RejectedRecord]) -> Result<()> {
        let start = rejected.len().saturating_sub(MAX_REJECTED_LOG);
        atomic_write_json(&self.rejected_path(), &&rejected[start..])
    }

    pub fn path_for_key(&self, idempotency_key: &str) -> PathBuf {
        self.dir.join(format!("{}.json", safe_key(idempotency_key)))
    }

    pub fn is_sent(&self, idempotency_key: &str) -> bool {
        let guard = self.state.lock().expect("outbox mutex poisoned");
        guard.sent_keys.contains(idempotency_key)
    }

    /// `true` when teamd already refused this exact bundle for good.
    pub fn is_rejected(&self, idempotency_key: &str) -> bool {
        let guard = self.state.lock().expect("outbox mutex poisoned");
        guard.rejected_keys.contains(idempotency_key)
    }

    pub fn is_pending(&self, idempotency_key: &str) -> bool {
        let _guard = self.state.lock().expect("outbox mutex poisoned");
        self.path_for_key(idempotency_key).is_file()
    }

    pub fn enqueue(
        &self,
        idempotency_key: &str,
        endpoint: &str,
        payload: Value,
    ) -> Result<PathBuf> {
        let (path, _) = self.enqueue_with_evictions(idempotency_key, endpoint, payload)?;
        Ok(path)
    }

    fn enqueue_with_evictions(
        &self,
        idempotency_key: &str,
        endpoint: &str,
        payload: Value,
    ) -> Result<(PathBuf, Vec<String>)> {
        if idempotency_key.is_empty() {
            return Err(ReporterError::InvalidInput(
                "idempotency_key must be a non-empty string.".to_string(),
            ));
        }
        if endpoint.is_empty() {
            return Err(ReporterError::InvalidInput(
                "endpoint must be a non-empty string.".to_string(),
            ));
        }

        let _guard = self.state.lock().expect("outbox mutex poisoned");
        let target = self.path_for_key(idempotency_key);
        if _guard.sent_keys.contains(idempotency_key) || target.is_file() {
            return Ok((target, Vec::new()));
        }

        let is_mapped = payload_has_task_id(&payload);
        let reserved = reserved_mapped_slots(self.max_files);
        let unmapped_cap = self.max_files.saturating_sub(reserved);
        let pending_count = self.list_pending_names_unlocked()?;
        let mut evicted_keys = Vec::new();

        if !is_mapped && pending_count >= unmapped_cap {
            let pending = self.list_pending_unlocked()?;
            if reserved > 0 {
                let (remaining_total, remaining_unmapped, evicted) = self.evict_unmapped_unlocked(
                    &pending,
                    self.max_files,
                    unmapped_cap,
                    idempotency_key,
                    "unmapped",
                );
                evicted_keys = evicted;
                if remaining_total >= self.max_files {
                    return Err(ReporterError::OutboxFull(format!(
                        "Outbox at {} reached max_files={}.",
                        self.dir.display(),
                        self.max_files
                    )));
                }
                if remaining_unmapped >= unmapped_cap {
                    return Err(ReporterError::OutboxFull(format!(
                        "Outbox at {} reached unmapped cap {unmapped_cap}/{} ({reserved} slots reserved for mapped tasks).",
                        self.dir.display(),
                        self.max_files
                    )));
                }
            } else if pending.len() >= self.max_files {
                return Err(ReporterError::OutboxFull(format!(
                    "Outbox at {} reached max_files={}.",
                    self.dir.display(),
                    self.max_files
                )));
            }
        } else if is_mapped && pending_count >= self.max_files {
            // Mapped verdicts must not be starved by queued unmapped verdicts:
            // evict the oldest unmapped pending item(s) (preferring HTTP 404) to make room.
            let pending = self.list_pending_unlocked()?;
            let (remaining, _, evicted) = self.evict_unmapped_unlocked(
                &pending,
                self.max_files,
                usize::MAX,
                idempotency_key,
                "mapped",
            );
            evicted_keys = evicted;
            if remaining >= self.max_files {
                return Err(ReporterError::OutboxFull(format!(
                    "Outbox at {} reached max_files={}.",
                    self.dir.display(),
                    self.max_files
                )));
            }
        }

        let entry = OutboxItem {
            idempotency_key: idempotency_key.to_string(),
            endpoint: endpoint.to_string(),
            payload,
            created_at: now_ms(),
            created_at_ns: now_ns(),
            attempts: 0,
            next_retry_at: 0.0,
            last_error: None,
        };
        atomic_write_json(&target, &entry)?;
        Ok((target, evicted_keys))
    }

    /// Evict oldest unmapped pending items (preferring HTTP 404 failures) until both
    /// `remaining_total < target_total` and `remaining_unmapped < target_unmapped`.
    /// Mapped items are never evicted.
    fn evict_unmapped_unlocked(
        &self,
        pending: &[PathBuf],
        target_total: usize,
        target_unmapped: usize,
        incoming_key: &str,
        incoming_kind: &str,
    ) -> (usize, usize, Vec<String>) {
        let mut unmapped_404: Vec<(PathBuf, String)> = Vec::new();
        let mut unmapped_other: Vec<(PathBuf, String)> = Vec::new();
        for old_path in pending {
            let Ok(raw) = fs::read_to_string(old_path) else {
                continue;
            };
            let Ok(old_item) = serde_json::from_str::<OutboxItem>(&raw) else {
                continue;
            };
            if payload_has_task_id(&old_item.payload) {
                continue;
            }
            if is_http_404_error(old_item.last_error.as_deref()) {
                unmapped_404.push((old_path.clone(), old_item.idempotency_key));
            } else {
                unmapped_other.push((old_path.clone(), old_item.idempotency_key));
            }
        }
        let mut remaining_total = pending.len();
        let mut remaining_unmapped = unmapped_404.len() + unmapped_other.len();
        let mut evicted_keys = Vec::new();
        for (old_path, old_key) in unmapped_404.into_iter().chain(unmapped_other) {
            if remaining_total < target_total && remaining_unmapped < target_unmapped {
                break;
            }
            if fs::remove_file(&old_path).is_ok() {
                eprintln!(
                    "[peers-reporter] evicted oldest unmapped pending evidence {old_key} to make room for {incoming_kind} evidence {incoming_key}"
                );
                remaining_total = remaining_total.saturating_sub(1);
                remaining_unmapped = remaining_unmapped.saturating_sub(1);
                evicted_keys.push(old_key);
            }
        }
        (remaining_total, remaining_unmapped, evicted_keys)
    }

    fn list_pending_names_unlocked(&self) -> Result<usize> {
        if !self.dir.is_dir() {
            return Ok(0);
        }
        let mut count = 0usize;
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !name.starts_with('.') && name.ends_with(".json") {
                count += 1;
            }
        }
        Ok(count)
    }

    fn list_pending_unlocked(&self) -> Result<Vec<PathBuf>> {
        if !self.dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut candidates: Vec<(u128, String, PathBuf)> = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with('.') || !name.ends_with(".json") {
                continue;
            }
            let order_ns = match fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                .and_then(|val| {
                    val.get("created_at_ns")
                        .and_then(|v| v.as_u64().map(|n| n as u128).or_else(|| v.as_str()?.parse().ok()))
                }) {
                Some(ns) => ns,
                None => match fs::metadata(&path).and_then(|m| m.modified()) {
                    Ok(mtime) => mtime
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos(),
                    Err(_) => continue,
                },
            };
            candidates.push((order_ns, name.to_string(), path));
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        Ok(candidates.into_iter().map(|c| c.2).collect())
    }

    pub fn list_pending(&self) -> Result<Vec<PathBuf>> {
        let _guard = self.state.lock().expect("outbox mutex poisoned");
        self.list_pending_unlocked()
    }

    pub fn read_item(&self, path: &Path) -> Result<OutboxItem> {
        let _guard = self.state.lock().expect("outbox mutex poisoned");
        let raw = fs::read_to_string(path)?;
        let item: OutboxItem = serde_json::from_str(&raw)?;
        Ok(item)
    }

    pub fn update_item(&self, path: &Path, item: &OutboxItem) -> Result<()> {
        let _guard = self.state.lock().expect("outbox mutex poisoned");
        atomic_write_json(path, item)
    }

    /// Reset exponential backoff (`attempts = 0`, `next_retry_at = 0.0`) on all pending
    /// outbox items so paused retries fire immediately (e.g. after system wake).
    pub fn reset_backoff(&self) -> Result<usize> {
        let _guard = self.state.lock().expect("outbox mutex poisoned");
        let pending = self.list_pending_unlocked()?;
        let mut reset_count = 0usize;
        for path in pending {
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(mut item) = serde_json::from_str::<OutboxItem>(&raw) else {
                continue;
            };
            if item.attempts != 0 || item.next_retry_at != 0.0 {
                item.attempts = 0;
                item.next_retry_at = 0.0;
                atomic_write_json(&path, &item)?;
                reset_count += 1;
            }
        }
        Ok(reset_count)
    }

    pub fn mark_sent(&self, path: &Path, idempotency_key: &str) -> Result<()> {
        let mut guard = self.state.lock().expect("outbox mutex poisoned");
        guard.sent_keys.insert(idempotency_key.to_string());
        self.save_sent_keys(&guard.sent_keys)?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn mark_rejected(&self, path: &Path, reason: &str) -> Result<()> {
        let mut guard = self.state.lock().expect("outbox mutex poisoned");
        let mut key = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        if path.is_file() {
            if let Ok(raw) = fs::read_to_string(path) {
                if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                    if let Some(k) = val.get("idempotency_key").and_then(|v| v.as_str()) {
                        if !k.is_empty() {
                            key = k.to_string();
                        }
                    }
                }
            }
        }
        guard.rejected.push(RejectedRecord {
            idempotency_key: key,
            path: path.display().to_string(),
            reason: reason.to_string(),
            rejected_at: now_ms(),
        });
        let excess = guard.rejected.len().saturating_sub(MAX_REJECTED_LOG);
        guard.rejected.drain(..excess);
        self.save_rejected(&guard.rejected)?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn rejected_log(&self) -> Vec<RejectedRecord> {
        let guard = self.state.lock().expect("outbox mutex poisoned");
        guard.rejected.clone()
    }

    /// Remove previously blacklisted keys whose latest rejection reason is retryable so a
    /// subsequent scan re-enqueues and delivers the verdict file, while preserving
    /// `.rejected_log.json`.
    pub fn release_retryable_rejections(&self) -> usize {
        let mut guard = self.state.lock().expect("outbox mutex poisoned");
        let mut latest_by_key: HashMap<&str, &RejectedRecord> = HashMap::new();
        for rec in &guard.rejected {
            latest_by_key.insert(rec.idempotency_key.as_str(), rec);
        }
        let retryable: BTreeSet<String> = latest_by_key
            .into_iter()
            .filter(|(_, rec)| {
                !is_closed_task_error(&rec.reason) && is_retryable_reject_reason(&rec.reason)
            })
            .map(|(key, _)| key.to_string())
            .collect();
        let mut released = Vec::new();
        for key in retryable {
            if !guard.sent_keys.contains(&key) && guard.rejected_keys.remove(&key) {
                released.push(key);
            }
        }
        if !released.is_empty() {
            let _ = atomic_write_json(&self.dir.join(REJECTED_KEYS_FILE), &guard.rejected_keys);
            for key in &released {
                eprintln!("[peers-reporter] released retryable rejected key {key} for re-delivery");
            }
        }
        released.len()
    }
}

fn default_cost_status() -> String {
    "unknown".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForkTelemetry {
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub output_tokens: i64,
    #[serde(default)]
    pub cache_read_tokens: i64,
    #[serde(default)]
    pub cache_write_tokens: i64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default = "default_cost_status")]
    pub cost_status: String,
}

impl Default for ForkTelemetry {
    fn default() -> Self {
        Self {
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.0,
            cost_status: default_cost_status(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DgateForkInfo {
    pub fork: Option<Map<String, Value>>,
    pub fork_status: String,
    pub intervals: Vec<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<ForkTelemetry>,
}

fn sqlite_val_to_json(val: ValueRef<'_>) -> Value {
    match val {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => Value::from(f),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::String(hex::encode(b)),
    }
}

fn row_to_map(row: &rusqlite::Row<'_>, col_names: &[String]) -> rusqlite::Result<Map<String, Value>> {
    let mut map = Map::new();
    for (idx, name) in col_names.iter().enumerate() {
        let val = row.get_ref(idx)?;
        map.insert(name.clone(), sqlite_val_to_json(val));
    }
    Ok(map)
}

/// Read fork metadata and intervals from dgate SQLite strictly in read-only mode.
pub fn read_dgate_fork(dgate_db_path: &Path, fork_id: &str) -> Result<DgateForkInfo> {
    if !dgate_db_path.is_file() {
        return Err(ReporterError::NotFound(format!(
            "dgate DB not found: {}",
            dgate_db_path.display()
        )));
    }

    let conn = Connection::open_with_flags(
        dgate_db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;

    let mut tables = HashSet::new();
    {
        let mut stmt =
            conn.prepare("SELECT name FROM sqlite_master WHERE type='table'")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for r in rows {
            tables.insert(r?);
        }
    }

    let mut fork_map: Option<Map<String, Value>> = None;
    if tables.contains("forks") {
        let mut cols = HashSet::new();
        let mut stmt = conn.prepare("PRAGMA table_info(forks)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for r in rows {
            cols.insert(r?);
        }
        let id_col = if cols.contains("fork_id") {
            Some("fork_id")
        } else if cols.contains("id") {
            Some("id")
        } else {
            None
        };
        if let Some(id_col) = id_col {
            let sql = format!("SELECT * FROM forks WHERE {id_col} = ?1 LIMIT 1");
            let mut stmt = conn.prepare(&sql)?;
            let col_names: Vec<String> =
                stmt.column_names().iter().map(|s| s.to_string()).collect();
            let mut rows = stmt.query_map([fork_id], |row| row_to_map(row, &col_names))?;
            if let Some(first) = rows.next() {
                fork_map = Some(first?);
            }
        }
    }

    let mut intervals: Vec<Map<String, Value>> = Vec::new();
    if tables.contains("fork_intervals") {
        let mut iv_cols = HashSet::new();
        let mut stmt = conn.prepare("PRAGMA table_info(fork_intervals)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for r in rows {
            iv_cols.insert(r?);
        }
        if iv_cols.contains("fork_id") {
            let mut order_parts = Vec::new();
            if iv_cols.contains("attempt") {
                order_parts.push("attempt");
            }
            if iv_cols.contains("started_at_ms") {
                order_parts.push("started_at_ms");
            }
            let order_clause = if order_parts.is_empty() {
                String::new()
            } else {
                format!(" ORDER BY {}", order_parts.join(", "))
            };
            let sql = format!("SELECT * FROM fork_intervals WHERE fork_id = ?1{order_clause}");
            let mut stmt = conn.prepare(&sql)?;
            let col_names: Vec<String> =
                stmt.column_names().iter().map(|s| s.to_string()).collect();
            let rows = stmt.query_map([fork_id], |row| row_to_map(row, &col_names))?;
            for r in rows {
                intervals.push(r?);
            }
        }
    }

    let mut telemetry: Option<ForkTelemetry> = None;
    if tables.contains("decision_events") {
        let mut ev_cols = HashSet::new();
        let mut stmt = conn.prepare("PRAGMA table_info(decision_events)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for r in rows {
            ev_cols.insert(r?);
        }
        const TELEMETRY_COLS: [&str; 6] = [
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "cost_usd",
            "cost_status",
        ];
        let has_telemetry_cols = TELEMETRY_COLS.iter().any(|c| ev_cols.contains(*c));
        if ev_cols.contains("fork_id") && has_telemetry_cols {
            let sel_in = if ev_cols.contains("input_tokens") {
                "CAST(COALESCE(input_tokens, 0) AS INTEGER)"
            } else {
                "0"
            };
            let sel_out = if ev_cols.contains("output_tokens") {
                "CAST(COALESCE(output_tokens, 0) AS INTEGER)"
            } else {
                "0"
            };
            let sel_cr = if ev_cols.contains("cache_read_tokens") {
                "CAST(COALESCE(cache_read_tokens, 0) AS INTEGER)"
            } else {
                "0"
            };
            let sel_cw = if ev_cols.contains("cache_write_tokens") {
                "CAST(COALESCE(cache_write_tokens, 0) AS INTEGER)"
            } else {
                "0"
            };
            let sel_cost = if ev_cols.contains("cost_usd") {
                "CAST(COALESCE(cost_usd, 0.0) AS REAL)"
            } else {
                "0.0"
            };
            let sel_status = if ev_cols.contains("cost_status") {
                "CAST(COALESCE(cost_status, '') AS TEXT)"
            } else {
                "''"
            };
            let sql = format!(
                "SELECT {sel_in}, {sel_out}, {sel_cr}, {sel_cw}, {sel_cost}, {sel_status} \
                 FROM decision_events WHERE fork_id = ?1"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([fork_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, f64>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?;
            let mut matched = 0usize;
            let mut acc = ForkTelemetry::default();
            let mut has_reported = false;
            let mut has_estimated = false;
            for r in rows {
                let (inp, out, cr, cw, cost, status) = r?;
                matched += 1;
                acc.input_tokens = acc.input_tokens.saturating_add(inp);
                acc.output_tokens = acc.output_tokens.saturating_add(out);
                acc.cache_read_tokens = acc.cache_read_tokens.saturating_add(cr);
                acc.cache_write_tokens = acc.cache_write_tokens.saturating_add(cw);
                if cost.is_finite() {
                    acc.cost_usd += cost;
                }
                match status.trim().to_ascii_lowercase().as_str() {
                    "reported" => has_reported = true,
                    "estimated" => has_estimated = true,
                    _ => {}
                }
            }
            if matched > 0 {
                acc.cost_status = if has_reported {
                    "reported".to_string()
                } else if has_estimated {
                    "estimated".to_string()
                } else {
                    "unknown".to_string()
                };
                telemetry = Some(acc);
            }
        }
    }

    let mut fork_status = "unknown".to_string();
    if let Some(ref fm) = fork_map {
        for key in ["status", "fork_status", "state"] {
            if let Some(val) = fm.get(key).and_then(|v| v.as_str()) {
                if !val.is_empty() {
                    fork_status = val.to_string();
                    break;
                }
            }
        }
    }

    Ok(DgateForkInfo {
        fork: fork_map,
        fork_status,
        intervals,
        telemetry,
    })
}

/// Load verdict JSON file and return (parsed_object, raw_bytes_sha256_hex).
pub fn read_verdict_file(verdict_path: &Path) -> Result<(Value, String)> {
    let raw = fs::read(verdict_path)?;
    let verdict_sha256 = sha256_hex(&raw);
    let parsed: Value = serde_json::from_slice(&raw)?;
    if !parsed.is_object() {
        return Err(ReporterError::InvalidInput(format!(
            "Verdict file must contain a JSON object: {}",
            verdict_path.display()
        )));
    }
    Ok((parsed, verdict_sha256))
}

/// Build canonical idempotency key per docs/design.md §5.
pub fn make_idempotency_key(fork_id: &str, target_head: &str, verdict_sha256: &str) -> String {
    format!("{fork_id}:{target_head}:{verdict_sha256}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceFileMeta {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EvidenceFileInput {
    Meta(EvidenceFileMeta),
    Path(PathBuf),
}

#[derive(Debug, Clone, Default)]
pub struct BundleOptions {
    pub dgate_db_path: Option<PathBuf>,
    pub branch: String,
    pub head: String,
    pub assignee_model: String,
    pub reporter_peer_id: String,
    pub evidence_files: Vec<EvidenceFileInput>,
}

fn hash_evidence_files(evidence_files: &[EvidenceFileInput]) -> Result<Vec<EvidenceFileMeta>> {
    let mut out = Vec::with_capacity(evidence_files.len());
    for entry in evidence_files {
        match entry {
            EvidenceFileInput::Meta(meta) => out.push(meta.clone()),
            EvidenceFileInput::Path(p) => {
                let raw = fs::read(p)?;
                out.push(EvidenceFileMeta {
                    path: p.display().to_string(),
                    sha256: sha256_hex(&raw),
                    size: raw.len() as u64,
                });
            }
        }
    }
    Ok(out)
}

fn non_empty_str<'a>(val: Option<&'a Value>) -> Option<&'a str> {
    val.and_then(|v| v.as_str()).filter(|s| !s.is_empty())
}

/// Build a schema-2 evidence bundle matching docs/design.md §5.
pub fn build_evidence_bundle(
    task_id: &str,
    fork_id: &str,
    verdict_path: &Path,
    opts: &BundleOptions,
) -> Result<Value> {
    let (verdict, verdict_sha256) = read_verdict_file(verdict_path)?;

    let mut fork_status = "ok".to_string();
    let mut intervals: Vec<Map<String, Value>> = Vec::new();
    let mut fork_meta: Map<String, Value> = Map::new();
    let mut telemetry: Option<ForkTelemetry> = None;

    if let Some(ref db_path) = opts.dgate_db_path {
        let info = read_dgate_fork(db_path, fork_id)?;
        if !info.fork_status.is_empty() {
            fork_status = info.fork_status;
        } else {
            fork_status = "unknown".to_string();
        }
        intervals = info.intervals;
        if let Some(fm) = info.fork {
            fork_meta = fm;
        }
        telemetry = info.telemetry;
    } else if let Some(decision) = non_empty_str(verdict.get("decision")) {
        fork_status = if decision == "pass" {
            "ok".to_string()
        } else {
            decision.to_string()
        };
    }

    let target_head = non_empty_str(verdict.get("target_head"))
        .map(|s| s.to_string())
        .or_else(|| {
            if !opts.head.is_empty() {
                Some(opts.head.clone())
            } else {
                None
            }
        })
        .or_else(|| non_empty_str(fork_meta.get("target_head")).map(|s| s.to_string()))
        .or_else(|| non_empty_str(fork_meta.get("head")).map(|s| s.to_string()))
        .unwrap_or_default();

    let resolved_head = if !opts.head.is_empty() {
        opts.head.clone()
    } else {
        target_head.clone()
    };

    let resolved_branch = if !opts.branch.is_empty() {
        opts.branch.clone()
    } else {
        non_empty_str(fork_meta.get("branch"))
            .unwrap_or("")
            .to_string()
    };

    let resolved_assignee_model = if !opts.assignee_model.is_empty() {
        opts.assignee_model.clone()
    } else {
        non_empty_str(fork_meta.get("assignee_model"))
            .or_else(|| non_empty_str(fork_meta.get("model")))
            .unwrap_or("")
            .to_string()
    };

    let computed_files = hash_evidence_files(&opts.evidence_files)?;
    let idempotency_key = make_idempotency_key(fork_id, &target_head, &verdict_sha256);

    let mut bundle = json!({
        "schema": 2,
        "fork_id": fork_id,
        "fork_status": fork_status,
        "target_head": target_head,
        "verdict_path": verdict_path.display().to_string(),
        "verdict": verdict,
        "intervals": intervals,
        "evidence_files": computed_files,
        "branch": resolved_branch,
        "head": resolved_head,
        "assignee_model": resolved_assignee_model,
        "reporter_peer_id": opts.reporter_peer_id,
        "reported_at": now_ms(),
        "verdict_sha256": verdict_sha256,
        "idempotency_key": idempotency_key,
    });
    if !task_id.trim().is_empty() {
        if let Some(obj) = bundle.as_object_mut() {
            obj.insert("task_id".to_string(), Value::String(task_id.to_string()));
        }
    }
    if let Some(t) = telemetry {
        let has_tokens = t.input_tokens > 0
            || t.output_tokens > 0
            || t.cache_read_tokens > 0
            || t.cache_write_tokens > 0;
        if has_tokens || t.cost_usd > 0.0 || t.cost_status != "unknown" {
            if let Some(obj) = bundle.as_object_mut() {
                obj.insert("telemetry".to_string(), serde_json::to_value(t)?);
            }
        }
    }
    Ok(bundle)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlushItemResult {
    pub idempotency_key: Option<String>,
    pub path: Option<String>,
    pub outcome: String,
    pub status: Option<u16>,
    pub attempts: Option<u32>,
    pub backoff_sec: Option<u64>,
    pub reason: Option<String>,
    pub error: Option<String>,
    pub response: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlushResult {
    pub sent: usize,
    pub rejected: usize,
    pub failed: usize,
    pub skipped: usize,
    pub pending: usize,
    pub next_backoff_sec: u64,
    pub results: Vec<FlushItemResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitResult {
    pub idempotency_key: String,
    pub outbox_path: String,
    pub sent: usize,
    pub rejected: usize,
    pub failed: usize,
    pub skipped: usize,
    pub pending: usize,
    pub next_backoff_sec: u64,
    pub results: Vec<FlushItemResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatResult {
    pub ok: bool,
    pub status: u16,
    pub response: Value,
}

/// HTTP client for teamd with outbox-backed idempotent evidence delivery
/// and optional zero-VPN Blind E2EE `peers-relay` transport.
pub struct ReporterClient {
    teamd_url: String,
    device_token: String,
    outbox: FileOutbox,
    agent: ureq::Agent,
    timeout: Duration,
    relay: Option<peers_relay::tunnel::RelayClientConfig>,
}

impl ReporterClient {
    pub fn new(
        teamd_url: impl Into<String>,
        device_token: impl Into<String>,
        outbox: FileOutbox,
        timeout_sec: f64,
    ) -> Self {
        let timeout = Duration::from_secs_f64(timeout_sec.max(0.1));
        let agent = ureq::AgentBuilder::new().timeout(timeout).build();
        Self {
            teamd_url: teamd_url.into().trim_end_matches('/').to_string(),
            device_token: device_token.into(),
            outbox,
            agent,
            timeout,
            relay: None,
        }
    }

    /// Route all `POST /heartbeat` and `POST /evidence` calls through a pinned
    /// Blind E2EE `peers-relay` tunnel instead of direct HTTP.
    pub fn with_relay(mut self, relay_cfg: peers_relay::tunnel::RelayClientConfig) -> Self {
        self.relay = Some(relay_cfg);
        self
    }

    pub fn outbox(&self) -> &FileOutbox {
        &self.outbox
    }

    /// Reset exponential backoff (`attempts = 0`, `next_retry_at = 0.0`) for all pending outbox items.
    pub fn reset_backoff(&self) -> Result<usize> {
        self.outbox.reset_backoff()
    }

    fn parse_response_body(raw: &str) -> Value {
        if raw.is_empty() {
            return json!({});
        }
        serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
    }

    fn post_json(&self, endpoint: &str, payload: &Value) -> (u16, Value) {
        let auth = format!("Bearer {}", self.device_token);
        if let Some(ref relay_cfg) = self.relay {
            let path = format!("/{}", endpoint.trim_start_matches('/'));
            let body = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
            let treq = peers_relay::tunnel::TunnelHttpRequest {
                method: "POST".to_string(),
                path,
                headers: vec![
                    (
                        "Content-Type".to_string(),
                        "application/json; charset=utf-8".to_string(),
                    ),
                    ("Authorization".to_string(), auth),
                ],
                body,
            };
            return match peers_relay::tunnel::relay_http_request_blocking(
                relay_cfg,
                &treq,
                self.timeout,
            ) {
                Ok(resp) => (resp.status, Self::parse_response_body(&resp.body)),
                Err(err) => (0, Value::String(err)),
            };
        }

        let url = format!("{}/{}", self.teamd_url, endpoint.trim_start_matches('/'));
        let resp = self
            .agent
            .post(&url)
            .set("Content-Type", "application/json; charset=utf-8")
            .set("Authorization", &auth)
            .send_json(payload);

        match resp {
            Ok(ok_resp) => {
                let status = ok_resp.status();
                let raw = ok_resp.into_string().unwrap_or_default();
                (status, Self::parse_response_body(&raw))
            }
            Err(ureq::Error::Status(code, err_resp)) => {
                let raw = err_resp.into_string().unwrap_or_default();
                (code, Self::parse_response_body(&raw))
            }
            Err(ureq::Error::Transport(transport)) => (0, Value::String(transport.to_string())),
        }
    }

    /// Deliver pending outbox items in creation order.
    pub fn flush_outbox(&self, respect_backoff: bool) -> FlushResult {
        let mut sent = 0usize;
        let mut rejected = 0usize;
        let mut failed = 0usize;
        let mut skipped = 0usize;
        let mut next_backoff_sec = 0u64;
        let mut results = Vec::new();
        let now = now_sec_f64();

        let pending_paths = self.outbox.list_pending().unwrap_or_default();
        for path in pending_paths {
            let mut item = match self.outbox.read_item(&path) {
                Ok(it) => it,
                Err(exc) => {
                    let _ = self
                        .outbox
                        .mark_rejected(&path, &format!("Corrupt outbox item: {exc}"));
                    rejected += 1;
                    results.push(FlushItemResult {
                        idempotency_key: None,
                        path: Some(path.display().to_string()),
                        outcome: "rejected".to_string(),
                        status: None,
                        attempts: None,
                        backoff_sec: None,
                        reason: None,
                        error: Some(exc.to_string()),
                        response: None,
                    });
                    continue;
                }
            };

            if respect_backoff && item.next_retry_at > now {
                skipped += 1;
                continue;
            }

            let key = if item.idempotency_key.is_empty() {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("unknown")
                    .to_string()
            } else {
                item.idempotency_key.clone()
            };
            let endpoint = if item.endpoint.is_empty() {
                "/evidence".to_string()
            } else {
                item.endpoint.clone()
            };

            if !item.payload.is_object() {
                let _ = self
                    .outbox
                    .mark_rejected(&path, "Invalid outbox payload (expected object).");
                rejected += 1;
                results.push(FlushItemResult {
                    idempotency_key: Some(key),
                    path: None,
                    outcome: "rejected".to_string(),
                    status: Some(0),
                    attempts: None,
                    backoff_sec: None,
                    reason: None,
                    error: None,
                    response: None,
                });
                continue;
            }

            let (status, resp_body) = self.post_json(&endpoint, &item.payload);
            if (200..300).contains(&status) {
                let _ = self.outbox.mark_sent(&path, &key);
                sent += 1;
                results.push(FlushItemResult {
                    idempotency_key: Some(key),
                    path: None,
                    outcome: "sent".to_string(),
                    status: Some(status),
                    attempts: None,
                    backoff_sec: None,
                    reason: None,
                    error: None,
                    response: Some(resp_body),
                });
            } else {
                let body_text = resp_body.to_string();
                let is_closed_task =
                    (status == 400 || status == 409) && is_closed_task_error(&body_text);
                if !is_closed_task
                    && ((status == 400
                        && (body_text.contains("missing_coder_model")
                            || body_text.contains("task_id is required")))
                        || (status == 409
                            && (body_text.contains("no recorded worker yet")
                                || body_text.contains("Ambiguous fork_id"))))
                {
                    // Retain pending bundles (neither deleting nor blacklisting) so fixing
                    // task_map/dgate.db or moving the task to verifying allows delivery.
                    let attempts = item.attempts + 1;
                    let delay = backoff_sec(attempts);
                    let err_msg = format!("HTTP {status}: {body_text}");
                    item.attempts = attempts;
                    item.next_retry_at = now_sec_f64() + delay as f64;
                    item.last_error = Some(err_msg.clone());
                    let _ = self.outbox.update_item(&path, &item);
                    eprintln!("[peers-reporter] retaining pending evidence {key} ({err_msg})");
                    failed += 1;
                    next_backoff_sec = next_backoff_sec.max(delay);
                    results.push(FlushItemResult {
                        idempotency_key: Some(key),
                        path: None,
                        outcome: "retry".to_string(),
                        status: Some(status),
                        attempts: Some(attempts),
                        backoff_sec: Some(delay),
                        reason: None,
                        error: Some(err_msg),
                        response: None,
                    });
                } else if PERMANENT_REJECT_STATUSES.contains(&status) {
                    let reason = format!("HTTP {status}: {body_text}");
                    if is_closed_task {
                        eprintln!(
                            "[peers-reporter] rejecting evidence {key} for closed task ({reason})"
                        );
                    }
                    let _ = self.outbox.remember_rejected_key(&key);
                    let _ = self.outbox.mark_rejected(&path, &reason);
                    rejected += 1;
                    results.push(FlushItemResult {
                        idempotency_key: Some(key),
                        path: None,
                        outcome: "rejected".to_string(),
                        status: Some(status),
                        attempts: None,
                        backoff_sec: None,
                        reason: Some(reason),
                        error: None,
                        response: None,
                    });
                } else {
                    let attempts = item.attempts + 1;
                    let delay = backoff_sec(attempts);
                    item.attempts = attempts;
                    item.next_retry_at = now_sec_f64() + delay as f64;
                    let err_msg = if status > 0 {
                        format!("HTTP {status}: {body_text}")
                    } else {
                        body_text
                    };
                    item.last_error = Some(err_msg.clone());
                    let _ = self.outbox.update_item(&path, &item);
                    failed += 1;
                    next_backoff_sec = next_backoff_sec.max(delay);
                    results.push(FlushItemResult {
                        idempotency_key: Some(key),
                        path: None,
                        outcome: "retry".to_string(),
                        status: Some(status),
                        attempts: Some(attempts),
                        backoff_sec: Some(delay),
                        reason: None,
                        error: Some(err_msg),
                        response: None,
                    });
                }
            }
        }

        let pending = self.outbox.list_pending().map(|v| v.len()).unwrap_or(0);
        FlushResult {
            sent,
            rejected,
            failed,
            skipped,
            pending,
            next_backoff_sec,
            results,
        }
    }

    /// Atomically persist bundle to outbox, then immediately attempt delivery.
    pub fn submit_evidence(
        &self,
        bundle: Value,
        endpoint: Option<&str>,
    ) -> Result<SubmitResult> {
        let key = bundle
            .get("idempotency_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if key.is_empty() {
            return Err(ReporterError::InvalidInput(
                "Evidence bundle must contain a non-empty 'idempotency_key'.".to_string(),
            ));
        }
        let ep = endpoint.unwrap_or("/evidence");
        let outbox_path = self.outbox.enqueue(&key, ep, bundle)?;
        let flush = self.flush_outbox(false);
        Ok(SubmitResult {
            idempotency_key: key,
            outbox_path: outbox_path.display().to_string(),
            sent: flush.sent,
            rejected: flush.rejected,
            failed: flush.failed,
            skipped: flush.skipped,
            pending: flush.pending,
            next_backoff_sec: flush.next_backoff_sec,
            results: flush.results,
        })
    }

    /// Send POST /heartbeat to teamd; never propagates network errors.
    pub fn send_heartbeat(
        &self,
        task_id: &str,
        fork_id: &str,
        peer_id: &str,
        phase: &str,
        extra: Option<Map<String, Value>>,
    ) -> HeartbeatResult {
        let mut payload = extra.unwrap_or_default();
        payload.insert("task_id".to_string(), Value::String(task_id.to_string()));
        payload.insert("fork_id".to_string(), Value::String(fork_id.to_string()));
        self.post_heartbeat(payload, peer_id, phase)
    }

    /// Tell teamd that this device is alive, whether or not it works on anything.
    pub fn send_device_heartbeat(&self, peer_id: &str, phase: &str) -> HeartbeatResult {
        self.post_heartbeat(Map::new(), peer_id, phase)
    }

    fn post_heartbeat(
        &self,
        mut payload: Map<String, Value>,
        peer_id: &str,
        phase: &str,
    ) -> HeartbeatResult {
        payload.insert("peer_id".to_string(), Value::String(peer_id.to_string()));
        payload.insert("phase".to_string(), Value::String(phase.to_string()));
        payload.insert("reported_at".to_string(), Value::from(now_ms()));
        let (status, response) = self.post_json("/heartbeat", &Value::Object(payload));
        HeartbeatResult {
            ok: (200..300).contains(&status),
            status,
            response,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailedTaskMapping {
    pub task_id: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub assignee_model: String,
    #[serde(default)]
    pub reporter_peer_id: String,
    #[serde(default)]
    pub evidence_files: Vec<EvidenceFileInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TaskMapping {
    TaskId(String),
    Detailed(DetailedTaskMapping),
}

/// Backfill `task_id` and `assignee_model` on pending outbox bundles even when verdict files are gone.
pub fn refresh_pending_missing_models(
    outbox: &FileOutbox,
    task_map: &HashMap<String, TaskMapping>,
    dgate_db_path: Option<&Path>,
) -> usize {
    let Ok(pending_paths) = outbox.list_pending() else {
        return 0;
    };
    let mut updated = 0usize;
    for path in pending_paths {
        let Ok(mut item) = outbox.read_item(&path) else {
            continue;
        };
        let needs_task_id = !payload_has_task_id(&item.payload);
        let has_model = item
            .payload
            .get("assignee_model")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty())
            || item
                .payload
                .get("coder_model")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty())
            || item
                .payload
                .get("verdict")
                .and_then(|v| v.get("assignee_model"))
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty())
            || item
                .payload
                .get("verdict")
                .and_then(|v| v.get("coder_model"))
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty());
        let needs_model = !has_model
            || item
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("missing_coder_model"));
        if !needs_task_id && !needs_model {
            continue;
        }
        let fork_id = item
            .payload
            .get("fork_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.payload
                    .get("verdict")
                    .and_then(|v| v.get("fork_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("")
            .to_string();
        if fork_id.is_empty() {
            continue;
        }
        let mapped_task_id = if needs_task_id {
            match task_map.get(&fork_id) {
                Some(TaskMapping::TaskId(tid)) if !tid.trim().is_empty() => {
                    Some(tid.trim().to_string())
                }
                Some(TaskMapping::Detailed(det)) if !det.task_id.trim().is_empty() => {
                    Some(det.task_id.trim().to_string())
                }
                _ => None,
            }
        } else {
            None
        };
        let resolved_model = if needs_model {
            let mapped_model = match task_map.get(&fork_id) {
                Some(TaskMapping::Detailed(det)) if !det.assignee_model.trim().is_empty() => {
                    Some(det.assignee_model.trim().to_string())
                }
                _ => None,
            };
            mapped_model.or_else(|| {
                dgate_db_path
                    .and_then(|db_path| read_dgate_fork(db_path, &fork_id).ok())
                    .and_then(|meta| meta.fork)
                    .and_then(|f| non_empty_str(f.get("assignee_model")).map(str::to_string))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
        } else {
            None
        };
        if mapped_task_id.is_none() && resolved_model.is_none() {
            continue;
        }
        if let Some(obj) = item.payload.as_object_mut() {
            let mut changed = false;
            if let Some(tid) = mapped_task_id {
                obj.insert("task_id".to_string(), Value::String(tid));
                changed = true;
            }
            if let Some(model) = resolved_model {
                obj.insert("assignee_model".to_string(), Value::String(model));
                changed = true;
            }
            if changed {
                item.next_retry_at = 0.0;
                item.last_error = None;
                if outbox.update_item(&path, &item).is_ok() {
                    eprintln!(
                        "[peers-reporter] backfilled pending evidence {}",
                        item.idempotency_key
                    );
                    updated += 1;
                }
            }
        }
    }
    updated
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnqueuedRecord {
    pub task_id: String,
    pub fork_id: String,
    pub idempotency_key: String,
    pub outbox_path: String,
}

/// Scan `*-verdict.json` files and enqueue mapped verdicts, or forward unmapped verdicts
/// that carry a non-empty `fork_id` with `task_id` omitted (relying on hub-side
/// `tasks.fork_id` resolution).
///
/// One unreadable verdict must not hold back the others: its error is appended to
/// `errors` and the scan moves on. A full outbox ends the scan early so the caller can
/// flush; the remaining verdicts are picked up by the next scan.
pub fn scan_verify_dir(
    verify_dir: &Path,
    task_map: &HashMap<String, TaskMapping>,
    outbox: &FileOutbox,
    dgate_db_path: Option<&Path>,
    reporter_peer_id: &str,
    endpoint: &str,
    errors: &mut Vec<String>,
) -> Result<Vec<EnqueuedRecord>> {
    scan_verify_dir_inner(
        verify_dir,
        task_map,
        outbox,
        dgate_db_path,
        reporter_peer_id,
        endpoint,
        errors,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn scan_verify_dir_inner(
    verify_dir: &Path,
    task_map: &HashMap<String, TaskMapping>,
    outbox: &FileOutbox,
    dgate_db_path: Option<&Path>,
    reporter_peer_id: &str,
    endpoint: &str,
    errors: &mut Vec<String>,
    mut seen_unmapped: Option<&mut BTreeSet<String>>,
) -> Result<Vec<EnqueuedRecord>> {
    if !verify_dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut files: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(verify_dir)? {
        let entry = entry?;
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
            if name.ends_with("-verdict.json") {
                files.push(p);
            }
        }
    }
    files.sort();

    let mut mapped_candidates: Vec<(PathBuf, String, String, BundleOptions)> = Vec::new();
    let mut unmapped_candidates: Vec<(PathBuf, String, String, BundleOptions)> = Vec::new();
    for verdict_file in files {
        let (verdict, _) = match read_verdict_file(&verdict_file) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let mut fork_id = verdict
            .get("fork_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if fork_id.is_empty() {
            if let Some(name) = verdict_file.file_name().and_then(|s| s.to_str()) {
                if let Some(stripped) = name.strip_suffix("-verdict.json") {
                    fork_id = stripped.trim().to_string();
                }
            }
        }
        if fork_id.is_empty() {
            continue;
        }
        match task_map.get(&fork_id) {
            Some(TaskMapping::TaskId(tid)) => {
                if tid.trim().is_empty() {
                    continue;
                }
                mapped_candidates.push((
                    verdict_file,
                    tid.clone(),
                    fork_id,
                    BundleOptions {
                        dgate_db_path: dgate_db_path.map(|p| p.to_path_buf()),
                        reporter_peer_id: reporter_peer_id.to_string(),
                        ..Default::default()
                    },
                ));
            }
            Some(TaskMapping::Detailed(det)) => {
                if det.task_id.trim().is_empty() {
                    continue;
                }
                mapped_candidates.push((
                    verdict_file,
                    det.task_id.clone(),
                    fork_id,
                    BundleOptions {
                        dgate_db_path: dgate_db_path.map(|p| p.to_path_buf()),
                        branch: det.branch.clone(),
                        head: det.head.clone(),
                        assignee_model: det.assignee_model.clone(),
                        reporter_peer_id: if det.reporter_peer_id.is_empty() {
                            reporter_peer_id.to_string()
                        } else {
                            det.reporter_peer_id.clone()
                        },
                        evidence_files: det.evidence_files.clone(),
                    },
                ));
            }
            None => {
                if let Some(unmapped) = seen_unmapped.as_deref_mut() {
                    unmapped.insert(fork_id.clone());
                }
                unmapped_candidates.push((
                    verdict_file,
                    String::new(),
                    fork_id,
                    BundleOptions {
                        dgate_db_path: dgate_db_path.map(|p| p.to_path_buf()),
                        reporter_peer_id: reporter_peer_id.to_string(),
                        ..Default::default()
                    },
                ));
            }
        }
    }

    // Scan unmapped verdicts newest first (mtime desc, name desc) so fresh unmapped verdicts
    // are not starved by old unmapped backlogs, while always processing mapped verdicts first.
    let mut unmapped_with_mtime: Vec<(u128, String, (PathBuf, String, String, BundleOptions))> =
        unmapped_candidates
            .into_iter()
            .map(|cand| {
                let mtime_ns = fs::metadata(&cand.0)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let name = cand
                    .0
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                (mtime_ns, name, cand)
            })
            .collect();
    unmapped_with_mtime.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let unmapped_candidates: Vec<_> = unmapped_with_mtime.into_iter().map(|t| t.2).collect();

    let reserved = reserved_mapped_slots(outbox.max_files());
    let unmapped_cap = outbox.max_files().saturating_sub(reserved);
    let mut unmapped_slots_used = 0usize;
    let mut evicted_this_scan: BTreeSet<String> = BTreeSet::new();
    let mut enqueued = Vec::new();
    for (verdict_file, task_id, fork_id, opts) in
        mapped_candidates.into_iter().chain(unmapped_candidates)
    {
        let is_mapped = !task_id.trim().is_empty();
        let queued = build_evidence_bundle(&task_id, &fork_id, &verdict_file, &opts).and_then(
            |bundle| {
                let key = bundle
                    .get("idempotency_key")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if outbox.is_sent(&key)
                    || outbox.is_rejected(&key)
                    || (!is_mapped && evicted_this_scan.contains(&key))
                {
                    return Ok(None);
                }
                if outbox.is_pending(&key) {
                    if !is_mapped {
                        unmapped_slots_used += 1;
                    }
                    let pending_path = outbox.path_for_key(&key);
                    if let Ok(mut existing) = outbox.read_item(&pending_path) {
                        let new_task_id = bundle
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .unwrap_or("");
                        let new_model = bundle
                            .get("assignee_model")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .unwrap_or("");
                        let existing_task_id = existing
                            .payload
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .unwrap_or("");
                        let existing_model = existing
                            .payload
                            .get("assignee_model")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .unwrap_or("");
                        let needs_task_id = existing_task_id.is_empty() && !new_task_id.is_empty();
                        let needs_model = (existing_model.is_empty()
                            || existing
                                .last_error
                                .as_deref()
                                .is_some_and(|e| e.contains("missing_coder_model")))
                            && !new_model.is_empty();
                        if needs_task_id || needs_model {
                            let preserved_model = if !new_model.is_empty() {
                                None
                            } else if !existing_model.is_empty() {
                                Some(existing_model.to_string())
                            } else {
                                None
                            };
                            existing.payload = bundle;
                            if let Some(model) = preserved_model {
                                if let Some(obj) = existing.payload.as_object_mut() {
                                    obj.insert(
                                        "assignee_model".to_string(),
                                        Value::String(model),
                                    );
                                }
                            }
                            existing.next_retry_at = 0.0;
                            existing.last_error = None;
                            outbox.update_item(&pending_path, &existing)?;
                            eprintln!(
                                "[peers-reporter] refreshed pending evidence {key} from updated task map"
                            );
                            return Ok(Some((key, pending_path)));
                        }
                    }
                    return Ok(None);
                }
                if !is_mapped && unmapped_slots_used >= unmapped_cap {
                    return Err(ReporterError::OutboxFull(format!(
                        "Outbox at {} reached unmapped cap {unmapped_cap}/{} ({reserved} slots reserved for mapped tasks).",
                        outbox.dir().display(),
                        outbox.max_files()
                    )));
                }
                let (path, evicted) = outbox.enqueue_with_evictions(&key, endpoint, bundle)?;
                evicted_this_scan.extend(evicted);
                if !is_mapped {
                    unmapped_slots_used += 1;
                }
                Ok(Some((key, path)))
            },
        );
        match queued {
            Ok(Some((key, path))) => enqueued.push(EnqueuedRecord {
                task_id,
                fork_id,
                idempotency_key: key,
                outbox_path: path.display().to_string(),
            }),
            Ok(None) => {}
            Err(err @ ReporterError::OutboxFull(_)) => {
                errors.push(err.to_string());
                break;
            }
            Err(err) => errors.push(format!("{}: {err}", verdict_file.display())),
        }
    }

    Ok(enqueued)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonRunResult {
    pub enqueued: Vec<EnqueuedRecord>,
    pub flush: FlushResult,
}

#[derive(Debug, Default)]
struct TaskMapState {
    entries: HashMap<String, TaskMapping>,
    loaded_sha256: Option<String>,
    last_bad_sha256: Option<String>,
    last_warning: Option<String>,
    has_initialized: bool,
}

impl TaskMapState {
    fn from_static(entries: HashMap<String, TaskMapping>) -> Self {
        Self {
            entries,
            loaded_sha256: None,
            last_bad_sha256: None,
            last_warning: None,
            has_initialized: false,
        }
    }

    /// Reload task mappings from `path` if the file was created or its contents changed.
    ///
    /// On missing/unreadable/malformed JSON, records a warning and preserves the previous
    /// valid map so daemon scanning and heartbeats never crash.
    fn reload_from_path(&mut self, path: &Path) -> bool {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let msg = if self.entries.is_empty() {
                    format!(
                        "--task-map {} does not exist yet; fork_id-to-task_id lookup is limited until it is created",
                        path.display()
                    )
                } else {
                    format!(
                        "--task-map {} disappeared; keeping previous valid map ({} entries)",
                        path.display(),
                        self.entries.len()
                    )
                };
                self.last_warning = Some(msg);
                self.last_bad_sha256 = None;
                self.has_initialized = true;
                return false;
            }
            Err(err) => {
                self.last_warning = Some(format!(
                    "failed to read --task-map {}: {err}; keeping previous valid map ({} entries)",
                    path.display(),
                    self.entries.len()
                ));
                self.last_bad_sha256 = None;
                self.has_initialized = true;
                return false;
            }
        };

        let sha = sha256_hex(&bytes);
        if self.loaded_sha256.as_deref() == Some(sha.as_str())
            && self.last_bad_sha256.is_none()
            && self.last_warning.is_none()
        {
            self.has_initialized = true;
            return false;
        }
        if self.last_bad_sha256.as_deref() == Some(sha.as_str()) {
            self.has_initialized = true;
            return false;
        }

        match serde_json::from_slice::<HashMap<String, TaskMapping>>(&bytes) {
            Ok(parsed) => {
                let count = parsed.len();
                let should_announce = self.has_initialized;
                self.entries = parsed;
                self.loaded_sha256 = Some(sha);
                self.last_bad_sha256 = None;
                self.last_warning = None;
                self.has_initialized = true;
                if should_announce {
                    eprintln!(
                        "[peers-reporter] reloaded --task-map {} ({count} entries)",
                        path.display()
                    );
                }
                true
            }
            Err(err) => {
                self.last_warning = Some(format!(
                    "invalid JSON in --task-map {}: {err}; keeping previous valid map ({} entries)",
                    path.display(),
                    self.entries.len()
                ));
                self.last_bad_sha256 = Some(sha);
                self.has_initialized = true;
                false
            }
        }
    }
}

/// Polling daemon that scans `verify_dir` and flushes outbox with backoff and wake-watch recovery.
pub struct ReporterDaemon {
    client: ReporterClient,
    verify_dir: Option<PathBuf>,
    task_map_path: Option<PathBuf>,
    task_map: Mutex<TaskMapState>,
    dgate_db_path: Option<PathBuf>,
    reporter_peer_id: String,
    poll_interval: Duration,
    wake_threshold_sec: f64,
    reported_errors: Mutex<BTreeSet<String>>,
    reported_warnings: Mutex<BTreeSet<String>>,
    warned_unmapped_forks: Mutex<BTreeSet<String>>,
}

impl ReporterDaemon {
    pub fn new(
        client: ReporterClient,
        verify_dir: Option<PathBuf>,
        task_map: HashMap<String, TaskMapping>,
        dgate_db_path: Option<PathBuf>,
        reporter_peer_id: impl Into<String>,
        poll_interval_sec: f64,
    ) -> Self {
        Self {
            client,
            verify_dir,
            task_map_path: None,
            task_map: Mutex::new(TaskMapState::from_static(task_map)),
            dgate_db_path,
            reporter_peer_id: reporter_peer_id.into(),
            poll_interval: Duration::from_secs_f64(poll_interval_sec.max(0.1)),
            wake_threshold_sec: DEFAULT_WAKE_JUMP_SEC,
            reported_errors: Mutex::new(BTreeSet::new()),
            reported_warnings: Mutex::new(BTreeSet::new()),
            warned_unmapped_forks: Mutex::new(BTreeSet::new()),
        }
    }

    /// Watch `path` for task map creation, updates, or recovery from malformed JSON.
    ///
    /// Performs an initial load immediately without failing on missing or invalid files.
    pub fn with_task_map_path(mut self, path: PathBuf) -> Self {
        self.task_map_path = Some(path);
        let _ = self.reload_task_map();
        self
    }

    pub fn with_wake_threshold(mut self, threshold_sec: f64) -> Self {
        self.wake_threshold_sec = threshold_sec.max(0.0);
        self
    }

    pub fn client(&self) -> &ReporterClient {
        &self.client
    }

    /// Return a cloned snapshot of the currently active task map.
    pub fn task_map_snapshot(&self) -> HashMap<String, TaskMapping> {
        let guard = self.task_map.lock().expect("task map mutex poisoned");
        guard.entries.clone()
    }

    /// Attempt to reload the configured `--task-map` file if it changed.
    ///
    /// Returns `true` when a new valid map was loaded.
    pub fn reload_task_map(&self) -> bool {
        let Some(ref path) = self.task_map_path else {
            return false;
        };
        let mut guard = self.task_map.lock().expect("task map mutex poisoned");
        guard.reload_from_path(path)
    }

    /// Return the latest task-map load/parse warning, if any.
    pub fn last_task_map_warning(&self) -> Option<String> {
        let guard = self.task_map.lock().expect("task map mutex poisoned");
        guard.last_warning.clone()
    }

    /// Return active configuration/path warnings (missing or nonexistent verify-dir / task-map).
    pub fn config_warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        match &self.verify_dir {
            None => warnings.push(
                "--verify-dir is not configured; verdict scanning is disabled (heartbeats and outbox flushing continue)".to_string(),
            ),
            Some(vdir) if !vdir.is_dir() => warnings.push(format!(
                "--verify-dir {} does not exist yet; verdict scanning is limited until it appears",
                vdir.display()
            )),
            Some(_) => {}
        }
        let guard = self.task_map.lock().expect("task map mutex poisoned");
        if self.task_map_path.is_none() {
            if guard.entries.is_empty() {
                warnings.push(
                    "--task-map is not configured; unmapped verdicts will be forwarded by fork_id and rely on hub-side tasks.fork_id resolution".to_string(),
                );
            }
        } else if let Some(ref msg) = guard.last_warning {
            warnings.push(msg.clone());
        }
        warnings
    }

    /// Log each active configuration/map warning once until the condition changes or resolves.
    pub fn log_config_warnings(&self) {
        let warnings = self.config_warnings();
        let mut reported = self
            .reported_warnings
            .lock()
            .expect("warning log mutex poisoned");
        for message in &warnings {
            if !reported.contains(message) {
                eprintln!("[peers-reporter] warning: {message}");
            }
        }
        *reported = warnings.into_iter().collect();
    }

    /// Return the sorted list of unmapped `fork_id`s seen on the most recent scan.
    pub fn warned_unmapped_forks(&self) -> Vec<String> {
        let guard = self
            .warned_unmapped_forks
            .lock()
            .expect("unmapped fork log mutex poisoned");
        guard.iter().cloned().collect()
    }

    fn report_unmapped_forks(&self, seen_unmapped: BTreeSet<String>) {
        let mut warned = self
            .warned_unmapped_forks
            .lock()
            .expect("unmapped fork log mutex poisoned");
        for fork_id in &seen_unmapped {
            if !warned.contains(fork_id) {
                eprintln!(
                    "[peers-reporter] warning: forwarding verdict for unmapped fork_id '{fork_id}' without task_map entry (relies on hub-side tasks.fork_id resolution)"
                );
            }
        }
        *warned = seen_unmapped;
    }

    /// Log each ongoing problem once instead of on every poll.
    fn report_errors(&self, errors: Vec<String>) {
        let mut reported = self.reported_errors.lock().expect("error log mutex poisoned");
        for message in &errors {
            if !reported.contains(message) {
                eprintln!("[peers-reporter] {message}");
            }
        }
        *reported = errors.into_iter().collect();
    }

    /// Scan once, then always flush: a scan problem must never hold back queued evidence.
    pub fn run_once(&self, respect_backoff: bool) -> Result<DaemonRunResult> {
        let mut enqueued = Vec::new();
        let mut scan_errors = Vec::new();
        let _ = self.reload_task_map();
        self.log_config_warnings();
        let task_map = self.task_map_snapshot();
        self.client.outbox().release_retryable_rejections();
        if let Some(ref vdir) = self.verify_dir {
            let mut seen_unmapped = BTreeSet::new();
            match scan_verify_dir_inner(
                vdir,
                &task_map,
                self.client.outbox(),
                self.dgate_db_path.as_deref(),
                &self.reporter_peer_id,
                "/evidence",
                &mut scan_errors,
                Some(&mut seen_unmapped),
            ) {
                Ok(records) => {
                    enqueued = records;
                    self.report_unmapped_forks(seen_unmapped);
                }
                Err(err) => scan_errors.push(format!("{}: {err}", vdir.display())),
            }
        }
        self.report_errors(scan_errors);
        if !task_map.is_empty() || self.dgate_db_path.is_some() {
            refresh_pending_missing_models(
                self.client.outbox(),
                &task_map,
                self.dgate_db_path.as_deref(),
            );
        }
        let flush = self.client.flush_outbox(respect_backoff);
        Ok(DaemonRunResult { enqueued, flush })
    }

    /// Mapped work as `(fork_id, task_id, peer_id)`, in a stable order.
    fn mapped_tasks(&self) -> Vec<(String, String, String)> {
        let guard = self.task_map.lock().expect("task map mutex poisoned");
        let mut tasks: Vec<(String, String, String)> = guard
            .entries
            .iter()
            .map(|(fork_id, mapping)| match mapping {
                TaskMapping::TaskId(tid) => {
                    (fork_id.clone(), tid.clone(), self.reporter_peer_id.clone())
                }
                TaskMapping::Detailed(det) if det.reporter_peer_id.is_empty() => (
                    fork_id.clone(),
                    det.task_id.clone(),
                    self.reporter_peer_id.clone(),
                ),
                TaskMapping::Detailed(det) => (
                    fork_id.clone(),
                    det.task_id.clone(),
                    det.reporter_peer_id.clone(),
                ),
            })
            .filter(|(_, task_id, _)| !task_id.is_empty())
            .collect();
        tasks.sort_unstable();
        tasks
    }

    fn send_wake_heartbeat(&self) {
        let mut extra = Map::new();
        extra.insert(
            "reason".to_string(),
            Value::String("system_wake".to_string()),
        );
        let tasks = self.mapped_tasks();
        for (fork_id, task_id, peer_id) in &tasks {
            self.client
                .send_heartbeat(task_id, fork_id, peer_id, "wake", Some(extra.clone()));
        }
        if tasks.is_empty() {
            self.client.send_device_heartbeat(&self.reporter_peer_id, "wake");
        }
    }

    /// Report the device as alive and renew the lease of every task whose fork still runs.
    ///
    /// Only dgate knows whether a fork is still open. Without its database no lease is
    /// renewed, so that finished or dead work is not kept alive by accident.
    pub fn send_heartbeats(&self) -> HeartbeatResult {
        if let Some(db_path) = &self.dgate_db_path {
            for (fork_id, task_id, peer_id) in self.mapped_tasks() {
                let open = read_dgate_fork(db_path, &fork_id)
                    .is_ok_and(|info| info.fork_status == "open");
                if open {
                    self.client.send_heartbeat(&task_id, &fork_id, &peer_id, "exec", None);
                }
            }
        }
        self.client.send_device_heartbeat(&self.reporter_peer_id, "online")
    }

    /// React to a detected system wake: log notice, reset outbox exponential backoff
    /// (`attempts = 0`, `next_retry_at = 0.0`), send an immediate heartbeat probe, and
    /// force an immediate `run_once(false)` tick.
    pub fn handle_wake(&self) -> Result<DaemonRunResult> {
        eprintln!("[peers-reporter] system wake detected; resetting backoff and probing teamd");
        let _ = self.client.reset_backoff()?;
        self.send_wake_heartbeat();
        self.run_once(false)
    }

    /// Execute one daemon tick, resetting backoff and probing teamd when `wake_detected` is `true`.
    pub fn run_tick(&self, wake_detected: bool) -> Result<DaemonRunResult> {
        if wake_detected {
            self.handle_wake()
        } else {
            self.run_once(true)
        }
    }

    fn run_forever_with_sleep<F>(&self, stop_flag: &AtomicBool, mut sleep_fn: F) -> Result<()>
    where
        F: FnMut(Duration),
    {
        let mut wake_watch = WakeWatch::new(self.wake_threshold_sec);
        let sleep_sec = self.poll_interval.as_secs_f64();
        let mut woke = false;
        let mut last_heartbeat: Option<Instant> = None;
        let mut hub_answer: Option<u16> = None;
        while !stop_flag.load(Ordering::Relaxed) {
            if last_heartbeat.is_none_or(|sent| sent.elapsed() >= HEARTBEAT_INTERVAL) {
                last_heartbeat = Some(Instant::now());
                let beat = self.send_heartbeats();
                if hub_answer.replace(beat.status) != Some(beat.status) {
                    match (beat.ok, beat.status) {
                        (true, _) => eprintln!("[peers-reporter] connected to the hub"),
                        (false, 0) => {
                            eprintln!("[peers-reporter] cannot reach the hub: {}", beat.response)
                        }
                        (false, status) => eprintln!(
                            "[peers-reporter] the hub refused the heartbeat (HTTP {status}): {}",
                            beat.response
                        ),
                    }
                }
            }
            if let Err(err) = self.run_tick(woke) {
                // The daemon must outlive one bad tick; the next poll tries again.
                self.report_errors(vec![format!("tick failed: {err}")]);
            }
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            wake_watch.mark();
            sleep_fn(self.poll_interval);
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            woke = wake_watch.poll(sleep_sec);
        }
        Ok(())
    }

    pub fn run_forever(&self, stop_flag: &AtomicBool) -> Result<()> {
        self.run_forever_with_sleep(stop_flag, thread::sleep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicU16;
    use std::sync::Arc;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let path = env::temp_dir().join(format!(
                "peers_reporter_{prefix}_{}_{}",
                std::process::id(),
                now_ns()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[derive(Debug, Clone)]
    struct RecordedRequest {
        path: String,
        authorization: String,
        payload: Value,
    }

    struct MockTeamdServer {
        url: String,
        evidence_status: Arc<AtomicU16>,
        #[allow(dead_code)]
        heartbeat_status: Arc<AtomicU16>,
        evidence_requests: Arc<Mutex<Vec<RecordedRequest>>>,
        heartbeat_requests: Arc<Mutex<Vec<RecordedRequest>>>,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl MockTeamdServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap();
            let url = format!("http://127.0.0.1:{}", addr.port());

            let evidence_status = Arc::new(AtomicU16::new(200));
            let heartbeat_status = Arc::new(AtomicU16::new(200));
            let evidence_requests = Arc::new(Mutex::new(Vec::new()));
            let heartbeat_requests = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));

            let es = Arc::clone(&evidence_status);
            let hs = Arc::clone(&heartbeat_status);
            let er = Arc::clone(&evidence_requests);
            let hr = Arc::clone(&heartbeat_requests);
            let st = Arc::clone(&stop);

            let handle = thread::spawn(move || {
                while !st.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            handle_conn(stream, &es, &hs, &er, &hr);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });

            Self {
                url,
                evidence_status,
                heartbeat_status,
                evidence_requests,
                heartbeat_requests,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for MockTeamdServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn handle_conn(
        mut stream: TcpStream,
        evidence_status: &AtomicU16,
        heartbeat_status: &AtomicU16,
        evidence_requests: &Mutex<Vec<RecordedRequest>>,
        heartbeat_requests: &Mutex<Vec<RecordedRequest>>,
    ) {
        let _ = stream.set_nonblocking(false);
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
            return;
        }
        let parts: Vec<&str> = request_line.split_whitespace().collect();
        if parts.len() < 2 {
            return;
        }
        let req_path = parts[1].to_string();

        let mut content_length: usize = 0;
        let mut auth_header = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                if kl == "content-length" {
                    content_length = v.trim().parse().unwrap_or(0);
                } else if kl == "authorization" {
                    auth_header = v.trim().to_string();
                }
            }
        }

        let mut body_bytes = vec![0u8; content_length];
        if content_length > 0 {
            let _ = reader.read_exact(&mut body_bytes);
        }
        let payload: Value = serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));

        let rec = RecordedRequest {
            path: req_path.clone(),
            authorization: auth_header,
            payload,
        };

        let status = if req_path == "/evidence" {
            evidence_requests.lock().unwrap().push(rec);
            evidence_status.load(Ordering::Relaxed)
        } else if req_path == "/heartbeat" {
            heartbeat_requests.lock().unwrap().push(rec);
            heartbeat_status.load(Ordering::Relaxed)
        } else {
            404
        };

        let resp_body = if (200..300).contains(&status) {
            json!({ "ok": true, "received": req_path }).to_string()
        } else {
            json!({ "ok": false, "error": format!("simulated {status}") }).to_string()
        };

        let reason = match status {
            200 => "OK",
            201 => "Created",
            404 => "Not Found",
            422 => "Unprocessable Entity",
            503 => "Service Unavailable",
            _ => "Status",
        };
        let http_resp = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            resp_body.len(),
            resp_body
        );
        let _ = stream.write_all(http_resp.as_bytes());
        let _ = stream.flush();
    }

    fn create_sample_dgate_db(db_path: &Path, fork_id: &str) {
        let conn = Connection::open(db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE forks (
                fork_id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                branch TEXT,
                target_head TEXT,
                assignee_model TEXT
            );
            CREATE TABLE fork_intervals (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                fork_id TEXT NOT NULL,
                attempt INTEGER NOT NULL,
                phase TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                ended_at_ms INTEGER NOT NULL
            );",
        )
        .unwrap();
        let head = "a".repeat(40);
        conn.execute(
            "INSERT INTO forks (fork_id, status, branch, target_head, assignee_model) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![fork_id, "ok", "task/T-101", head, "anthropic/claude-opus-4"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO fork_intervals (fork_id, attempt, phase, started_at_ms, ended_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![fork_id, 1, "exec", 1730000001000i64, 1730000005000i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO fork_intervals (fork_id, attempt, phase, started_at_ms, ended_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![fork_id, 1, "verify", 1730000006000i64, 1730000009000i64],
        )
        .unwrap();
    }

    fn write_sample_verdict(verdict_path: &Path, fork_id: &str, target_head: &str) -> Vec<u8> {
        let verdict = json!({
            "schema_version": 1,
            "fork_id": fork_id,
            "target_head": target_head,
            "decision": "pass",
            "reason": "all checks passed",
            "findings": [],
            "checked_commands": ["cargo test -p peers-reporter"],
            "artifacts": ["crates/peers-reporter/src/lib.rs"],
            "merge_danger": { "door": "two-way", "blast_radius": "isolated reporter crate" },
            "producer_model": "openai/gpt-5.4",
        });
        let raw = serde_json::to_vec_pretty(&verdict).unwrap();
        if let Some(p) = verdict_path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(verdict_path, &raw).unwrap();
        raw
    }

    #[test]
    fn test_outage_503_persists_outbox_and_recovers_exactly_once() {
        let tmp = TempDir::new("outage_503");
        let outbox_dir = tmp.path.join("outbox");
        let server = MockTeamdServer::start();

        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-123", outbox, 5.0);

        let verdict_path = tmp.path.join("fk_01-verdict.json");
        let head = "1".repeat(40);
        write_sample_verdict(&verdict_path, "fk_01", &head);
        let bundle = build_evidence_bundle(
            "T-01",
            "fk_01",
            &verdict_path,
            &BundleOptions {
                branch: "task/T-01".to_string(),
                head,
                assignee_model: "anthropic/claude-opus-4".to_string(),
                reporter_peer_id: "mac-coder".to_string(),
                ..Default::default()
            },
        )
        .unwrap();

        server.evidence_status.store(503, Ordering::Relaxed);
        let res1 = client.submit_evidence(bundle.clone(), None).unwrap();
        assert_eq!(res1.sent, 0);
        assert_eq!(res1.failed, 1);
        assert_eq!(res1.pending, 1);
        assert_eq!(res1.next_backoff_sec, 2);

        let pending = client.outbox().list_pending().unwrap();
        assert_eq!(pending.len(), 1);
        let tmp_files: Vec<_> = fs::read_dir(&outbox_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp."))
            .collect();
        assert!(tmp_files.is_empty());

        server.evidence_status.store(200, Ordering::Relaxed);
        let res2 = client.flush_outbox(false);
        assert_eq!(res2.sent, 1);
        assert_eq!(res2.failed, 0);
        assert_eq!(res2.pending, 0);
        assert!(client.outbox().list_pending().unwrap().is_empty());

        let reqs = server.evidence_requests.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs.last().unwrap().path, "/evidence");
        assert_eq!(reqs.last().unwrap().authorization, "Bearer dev-tok-123");
        assert_eq!(
            reqs.last().unwrap().payload["idempotency_key"],
            bundle["idempotency_key"]
        );
        drop(reqs);

        // Re-submitting same idempotency_key must NOT re-enqueue or re-send
        let res3 = client.submit_evidence(bundle, None).unwrap();
        assert_eq!(res3.sent, 0);
        assert_eq!(res3.pending, 0);
        assert_eq!(server.evidence_requests.lock().unwrap().len(), 2);
    }

    #[test]
    fn test_422_permanent_reject_removes_from_outbox() {
        let tmp = TempDir::new("reject_422");
        let outbox_dir = tmp.path.join("outbox");
        let server = MockTeamdServer::start();

        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-422", outbox, 5.0);

        let verdict_path = tmp.path.join("fk_422-verdict.json");
        write_sample_verdict(&verdict_path, "fk_422", &"2".repeat(40));
        let bundle =
            build_evidence_bundle("T-422", "fk_422", &verdict_path, &BundleOptions::default())
                .unwrap();

        server.evidence_status.store(422, Ordering::Relaxed);
        let res = client.submit_evidence(bundle, None).unwrap();
        assert_eq!(res.sent, 0);
        assert_eq!(res.rejected, 1);
        assert_eq!(res.pending, 0);
        assert!(client.outbox().list_pending().unwrap().is_empty());

        let res2 = client.flush_outbox(false);
        assert_eq!(res2.sent, 0);
        assert_eq!(res2.rejected, 0);
        assert_eq!(server.evidence_requests.lock().unwrap().len(), 1);
    }

    fn verify_daemon(
        server_url: &str,
        verify_dir: &Path,
        outbox: FileOutbox,
        task_map: HashMap<String, TaskMapping>,
    ) -> ReporterDaemon {
        let client = ReporterClient::new(server_url, "dev-tok-daemon", outbox, 5.0);
        ReporterDaemon::new(client, Some(verify_dir.to_path_buf()), task_map, None, "", 0.1)
    }

    fn simple_task_map(fork_ids: &[&str]) -> HashMap<String, TaskMapping> {
        fork_ids
            .iter()
            .map(|f| (f.to_string(), TaskMapping::TaskId(format!("T-{f}"))))
            .collect()
    }

    #[test]
    fn test_daemon_does_not_resend_permanently_rejected_verdict() {
        let tmp = TempDir::new("daemon_409");
        let outbox_dir = tmp.path.join("outbox");
        let verify_dir = tmp.path.join("verify");
        let verdict_path = verify_dir.join("fk_409-verdict.json");
        write_sample_verdict(&verdict_path, "fk_409", &"4".repeat(40));
        let server = MockTeamdServer::start();
        server.evidence_status.store(409, Ordering::Relaxed);

        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let daemon = verify_daemon(&server.url, &verify_dir, outbox, simple_task_map(&["fk_409"]));
        for _ in 0..3 {
            daemon.run_once(true).unwrap();
        }
        assert_eq!(server.evidence_requests.lock().unwrap().len(), 1);
        assert!(daemon.client().outbox().list_pending().unwrap().is_empty());

        // The refusal is remembered across a restart.
        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let restarted =
            verify_daemon(&server.url, &verify_dir, outbox, simple_task_map(&["fk_409"]));
        restarted.run_once(true).unwrap();
        assert_eq!(server.evidence_requests.lock().unwrap().len(), 1);

        // A new verdict for the same fork has a new key and is still delivered.
        server.evidence_status.store(200, Ordering::Relaxed);
        write_sample_verdict(&verdict_path, "fk_409", &"5".repeat(40));
        assert_eq!(restarted.run_once(true).unwrap().flush.sent, 1);
    }

    #[test]
    fn test_revoked_token_keeps_evidence_until_token_is_reissued() {
        let tmp = TempDir::new("daemon_401");
        let verify_dir = tmp.path.join("verify");
        write_sample_verdict(&verify_dir.join("fk_401-verdict.json"), "fk_401", &"1".repeat(40));
        let server = MockTeamdServer::start();
        server.evidence_status.store(401, Ordering::Relaxed);

        let outbox = FileOutbox::new(tmp.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let daemon = verify_daemon(&server.url, &verify_dir, outbox, simple_task_map(&["fk_401"]));
        assert_eq!(daemon.run_once(true).unwrap().flush.failed, 1);
        assert_eq!(daemon.client().outbox().list_pending().unwrap().len(), 1);
        // Within the backoff window the hub is left alone.
        daemon.run_once(true).unwrap();
        assert_eq!(server.evidence_requests.lock().unwrap().len(), 1);

        server.evidence_status.store(200, Ordering::Relaxed);
        assert_eq!(daemon.run_once(false).unwrap().flush.sent, 1);
        assert!(daemon.client().outbox().list_pending().unwrap().is_empty());
    }

    #[test]
    fn test_full_outbox_still_drains_and_catches_up() {
        let tmp = TempDir::new("daemon_full");
        let verify_dir = tmp.path.join("verify");
        let forks = ["fk_full_0", "fk_full_1", "fk_full_2", "fk_full_3"];
        for fork in forks {
            write_sample_verdict(
                &verify_dir.join(format!("{fork}-verdict.json")),
                fork,
                &"f".repeat(40),
            );
        }
        let server = MockTeamdServer::start();
        let outbox = FileOutbox::new(tmp.path.join("outbox"), 2).unwrap();
        let daemon = verify_daemon(&server.url, &verify_dir, outbox, simple_task_map(&forks));

        assert_eq!(daemon.run_once(true).unwrap().flush.sent, 2);
        assert_eq!(daemon.run_once(true).unwrap().flush.sent, 2);
        assert_eq!(server.evidence_requests.lock().unwrap().len(), 4);
    }

    #[test]
    fn test_unreadable_evidence_file_does_not_stop_the_daemon() {
        let tmp = TempDir::new("daemon_missing_file");
        let verify_dir = tmp.path.join("verify");
        write_sample_verdict(&verify_dir.join("fk_bad-verdict.json"), "fk_bad", &"b".repeat(40));
        write_sample_verdict(&verify_dir.join("fk_good-verdict.json"), "fk_good", &"c".repeat(40));
        let log_path = tmp.path.join("late.log");
        let mut task_map = simple_task_map(&["fk_good"]);
        task_map.insert(
            "fk_bad".to_string(),
            serde_json::from_value(json!({
                "task_id": "T-BAD",
                "evidence_files": [log_path.display().to_string()],
            }))
            .unwrap(),
        );
        let server = MockTeamdServer::start();
        let outbox = FileOutbox::new(tmp.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let daemon = verify_daemon(&server.url, &verify_dir, outbox, task_map);

        // The loop keeps polling past the bad verdict and delivers it once its file exists.
        let stop = AtomicBool::new(false);
        let mut polls = 0;
        daemon
            .run_forever_with_sleep(&stop, |_| {
                polls += 1;
                let delivered = server.evidence_requests.lock().unwrap().len();
                if polls == 1 {
                    assert_eq!(delivered, 1);
                    fs::write(&log_path, b"ok").unwrap();
                } else {
                    assert_eq!(delivered, 2);
                    stop.store(true, Ordering::Relaxed);
                }
            })
            .unwrap();
        assert_eq!(polls, 2);
    }

    #[test]
    fn test_exponential_backoff_sequence_and_cap() {
        let expected = vec![2u64, 4, 8, 16, 32, 60, 60];
        let actual: Vec<u64> = (1..=7).map(backoff_sec).collect();
        assert_eq!(actual, expected);

        let tmp = TempDir::new("backoff");
        let outbox_dir = tmp.path.join("outbox");
        let server = MockTeamdServer::start();

        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-bo", outbox, 5.0);

        let verdict_path = tmp.path.join("fk_bo-verdict.json");
        write_sample_verdict(&verdict_path, "fk_bo", &"3".repeat(40));
        let bundle =
            build_evidence_bundle("T-BO", "fk_bo", &verdict_path, &BundleOptions::default())
                .unwrap();
        let key = bundle["idempotency_key"].as_str().unwrap().to_string();
        client.outbox().enqueue(&key, "/evidence", bundle).unwrap();

        server.evidence_status.store(503, Ordering::Relaxed);
        let mut observed = Vec::new();
        for _ in 0..7 {
            let r = client.flush_outbox(false);
            observed.push(r.next_backoff_sec);
        }
        assert_eq!(observed, expected);

        let skipped_res = client.flush_outbox(true);
        assert_eq!(skipped_res.skipped, 1);
        assert_eq!(skipped_res.failed, 0);
    }

    #[test]
    fn test_readonly_dgate_sqlite_and_schema2_evidence_bundle() {
        let tmp = TempDir::new("ro_sqlite");
        let fork_id = "fk_ro_01";
        let head = "a".repeat(40);
        let db_path = tmp.path.join("dgate.db");
        create_sample_dgate_db(&db_path, fork_id);

        // Strictly read-only permissions at filesystem level
        let mut perms = fs::metadata(&db_path).unwrap().permissions();
        perms.set_mode(0o444);
        fs::set_permissions(&db_path, perms).unwrap();

        let dgate_info = read_dgate_fork(&db_path, fork_id).unwrap();
        assert_eq!(dgate_info.fork_status, "ok");
        assert_eq!(dgate_info.intervals.len(), 2);
        assert_eq!(dgate_info.intervals[0]["phase"], "exec");
        assert_eq!(dgate_info.intervals[1]["phase"], "verify");

        let verdict_path = tmp.path.join(format!("{fork_id}-verdict.json"));
        let raw_verdict = write_sample_verdict(&verdict_path, fork_id, &head);
        let expected_sha = sha256_hex(&raw_verdict);

        let (parsed_verdict, actual_sha) = read_verdict_file(&verdict_path).unwrap();
        assert_eq!(actual_sha, expected_sha);
        assert_eq!(parsed_verdict["decision"], "pass");

        let artifact_file = tmp.path.join("proof.log");
        let artifact_bytes = b"cargo test ok\n";
        fs::write(&artifact_file, artifact_bytes).unwrap();

        let bundle = build_evidence_bundle(
            "T-101",
            fork_id,
            &verdict_path,
            &BundleOptions {
                dgate_db_path: Some(db_path.clone()),
                reporter_peer_id: "a1-coder".to_string(),
                evidence_files: vec![EvidenceFileInput::Path(artifact_file)],
                ..Default::default()
            },
        )
        .unwrap();

        // Restore write perm for cleanup
        let mut rw = fs::metadata(&db_path).unwrap().permissions();
        rw.set_mode(0o644);
        let _ = fs::set_permissions(&db_path, rw);

        assert_eq!(bundle["schema"], 2);
        assert_eq!(bundle["task_id"], "T-101");
        assert_eq!(bundle["fork_id"], fork_id);
        assert_eq!(bundle["fork_status"], "ok");
        assert_eq!(bundle["target_head"], head);
        assert_eq!(bundle["branch"], "task/T-101");
        assert_eq!(bundle["head"], head);
        assert_eq!(bundle["assignee_model"], "anthropic/claude-opus-4");
        assert_eq!(bundle["reporter_peer_id"], "a1-coder");
        assert_eq!(bundle["intervals"].as_array().unwrap().len(), 2);
        assert_eq!(
            bundle["idempotency_key"],
            make_idempotency_key(fork_id, &head, &expected_sha)
        );
        let files = bundle["evidence_files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["sha256"], sha256_hex(artifact_bytes));
        assert_eq!(files[0]["size"], artifact_bytes.len());
    }

    #[test]
    fn test_bearer_token_and_heartbeat() {
        let tmp = TempDir::new("heartbeat");
        let outbox_dir = tmp.path.join("outbox");
        let server = MockTeamdServer::start();

        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "secret-device-token", outbox, 5.0);

        let hb_ok = client.send_heartbeat("T-09", "fk_09", "mac-coder", "exec", None);
        assert!(hb_ok.ok);
        assert_eq!(hb_ok.status, 200);

        let reqs = server.heartbeat_requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].path, "/heartbeat");
        assert_eq!(reqs[0].authorization, "Bearer secret-device-token");
        assert_eq!(reqs[0].payload["task_id"], "T-09");
        assert_eq!(reqs[0].payload["fork_id"], "fk_09");
        assert_eq!(reqs[0].payload["peer_id"], "mac-coder");
        assert_eq!(reqs[0].payload["phase"], "exec");

        let outbox2 = FileOutbox::new(tmp.path.join("outbox2"), DEFAULT_MAX_FILES).unwrap();
        let unreachable = ReporterClient::new("http://127.0.0.1:1", "tok", outbox2, 0.5);
        let hb_fail = unreachable.send_heartbeat("T-09", "fk_09", "mac-coder", "exec", None);
        assert!(!hb_fail.ok);
        assert_eq!(hb_fail.status, 0);
    }

    #[test]
    fn test_outbox_max_files_and_creation_order() {
        let tmp = TempDir::new("max_files");
        let outbox = FileOutbox::new(tmp.path.join("outbox"), 2).unwrap();
        let p1 = outbox.enqueue("k1", "/evidence", json!({"seq": 1})).unwrap();
        thread::sleep(Duration::from_millis(2));
        let p2 = outbox.enqueue("k2", "/evidence", json!({"seq": 2})).unwrap();
        assert_eq!(outbox.list_pending().unwrap(), vec![p1.clone(), p2]);

        // Duplicate enqueue is a no-op even at capacity
        assert_eq!(
            outbox.enqueue("k1", "/evidence", json!({"seq": 1})).unwrap(),
            p1
        );

        let err = outbox.enqueue("k3", "/evidence", json!({"seq": 3})).unwrap_err();
        assert!(matches!(err, ReporterError::OutboxFull(_)));
    }

    #[test]
    fn test_scan_verify_dir_and_daemon_run_once() {
        let tmp = TempDir::new("scan_verify");
        let verify_dir = tmp.path.join(".herdr").join("verify");
        write_sample_verdict(&verify_dir.join("fk_scan-verdict.json"), "fk_scan", &"b".repeat(40));
        write_sample_verdict(
            &verify_dir.join("fk_unmapped-verdict.json"),
            "fk_unmapped",
            &"c".repeat(40),
        );

        let outbox_dir = tmp.path.join("outbox");
        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let mut task_map = HashMap::new();
        task_map.insert(
            "fk_scan".to_string(),
            TaskMapping::Detailed(DetailedTaskMapping {
                task_id: "T-SCAN".to_string(),
                branch: "task/T-SCAN".to_string(),
                head: String::new(),
                assignee_model: String::new(),
                reporter_peer_id: String::new(),
                evidence_files: Vec::new(),
            }),
        );

        let enqueued = scan_verify_dir(
            &verify_dir,
            &task_map,
            &outbox,
            None,
            "win-coder",
            "/evidence",
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(enqueued.len(), 2);
        let mapped_rec = enqueued
            .iter()
            .find(|r| r.fork_id == "fk_scan")
            .expect("expected fk_scan");
        assert_eq!(mapped_rec.task_id, "T-SCAN");
        let unmapped_rec = enqueued
            .iter()
            .find(|r| r.fork_id == "fk_unmapped")
            .expect("expected fk_unmapped forwarded by fork_id");
        assert!(unmapped_rec.task_id.is_empty());

        // Re-scan must not duplicate pending items
        let mut simple_map = HashMap::new();
        simple_map.insert("fk_scan".to_string(), TaskMapping::TaskId("T-SCAN".to_string()));
        let enqueued_again = scan_verify_dir(
            &verify_dir,
            &simple_map,
            &outbox,
            None,
            "",
            "/evidence",
            &mut Vec::new(),
        )
        .unwrap();
        assert!(enqueued_again.is_empty());

        let server = MockTeamdServer::start();
        let outbox_cli = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "cli-token", outbox_cli, 5.0);
        let daemon = ReporterDaemon::new(client, None, HashMap::new(), None, "", 5.0);
        let res = daemon.run_once(false).unwrap();
        assert_eq!(res.flush.sent, 2);
        assert_eq!(res.flush.pending, 0);
        let reqs = server.evidence_requests.lock().unwrap();
        assert_eq!(reqs[0].authorization, "Bearer cli-token");
        let unmapped_req = reqs
            .iter()
            .find(|r| r.payload["fork_id"] == "fk_unmapped")
            .expect("expected forwarded unmapped request");
        assert!(unmapped_req.payload.get("task_id").is_none());
    }

    #[test]
    fn test_safe_key_sanitizes_and_truncates() {
        let long_key = format!("{}:{}", "a/b c".repeat(50), "d".repeat(40));
        let sk = safe_key(&long_key);
        assert!(!sk.contains('/'));
        assert!(!sk.contains(' '));
        assert!(sk.len() <= 160 + 1 + 12);
    }

    #[test]
    fn test_dgate_v2_decision_events_telemetry_and_v1_compat() {
        let tmp = TempDir::new("dgate_telemetry");
        let head = "e".repeat(40);

        // 1) v1 DB without decision_events table -> telemetry is None and omitted from bundle
        let v1_db = tmp.path.join("dgate_v1.db");
        create_sample_dgate_db(&v1_db, "fk_v1");
        let v1_info = read_dgate_fork(&v1_db, "fk_v1").unwrap();
        assert!(v1_info.telemetry.is_none());

        let v1_verdict = tmp.path.join("fk_v1-verdict.json");
        write_sample_verdict(&v1_verdict, "fk_v1", &head);
        let v1_bundle = build_evidence_bundle(
            "T-V1",
            "fk_v1",
            &v1_verdict,
            &BundleOptions {
                dgate_db_path: Some(v1_db),
                reporter_peer_id: "mac-coder".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(v1_bundle["schema"], 2);
        assert!(v1_bundle.get("telemetry").is_none());

        // 2) v2 DB with decision_events table containing token/cost columns
        let v2_db = tmp.path.join("dgate_v2.db");
        create_sample_dgate_db(&v2_db, "fk_v2");
        {
            let conn = Connection::open(&v2_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE decision_events (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    fork_id TEXT NOT NULL,
                    input_tokens INTEGER,
                    output_tokens INTEGER,
                    cache_read_tokens INTEGER,
                    cache_write_tokens INTEGER,
                    cost_usd REAL,
                    cost_status TEXT
                );",
            )
            .unwrap();
            // Two rows for fk_v2: estimated + reported -> resolved as reported
            conn.execute(
                "INSERT INTO decision_events (fork_id, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, cost_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params!["fk_v2", 1200i64, 300i64, 400i64, 50i64, 0.015f64, "estimated"],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO decision_events (fork_id, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, cost_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params!["fk_v2", 800i64, 200i64, 100i64, 25i64, 0.025f64, "reported"],
            )
            .unwrap();
            // Unrelated fork row must NOT be mixed in
            conn.execute(
                "INSERT INTO decision_events (fork_id, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, cost_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params!["fk_other", 99999i64, 99999i64, 0i64, 0i64, 9.99f64, "reported"],
            )
            .unwrap();
            // Estimated-only fork
            conn.execute(
                "INSERT INTO decision_events (fork_id, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, cost_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params!["fk_est", 500i64, 100i64, 0i64, 0i64, 0.005f64, "estimated"],
            )
            .unwrap();
            // Zero/unknown-only fork -> read_dgate_fork returns Some(unknown), bundle omits telemetry
            conn.execute(
                "INSERT INTO decision_events (fork_id, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd, cost_status)
                 VALUES (?1, 0, 0, 0, 0, 0.0, 'unknown')",
                rusqlite::params!["fk_zero"],
            )
            .unwrap();
        }

        let v2_info = read_dgate_fork(&v2_db, "fk_v2").unwrap();
        let telem = v2_info.telemetry.expect("expected aggregated telemetry");
        assert_eq!(telem.input_tokens, 2000);
        assert_eq!(telem.output_tokens, 500);
        assert_eq!(telem.cache_read_tokens, 500);
        assert_eq!(telem.cache_write_tokens, 75);
        assert!((telem.cost_usd - 0.04).abs() < 1e-9);
        assert_eq!(telem.cost_status, "reported");

        let v2_verdict = tmp.path.join("fk_v2-verdict.json");
        write_sample_verdict(&v2_verdict, "fk_v2", &head);
        let v2_bundle = build_evidence_bundle(
            "T-V2",
            "fk_v2",
            &v2_verdict,
            &BundleOptions {
                dgate_db_path: Some(v2_db.clone()),
                reporter_peer_id: "a1-coder".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(v2_bundle["schema"], 2);
        assert_eq!(v2_bundle["task_id"], "T-V2");
        assert_eq!(v2_bundle["fork_id"], "fk_v2");
        assert_eq!(v2_bundle["telemetry"]["input_tokens"], 2000);
        assert_eq!(v2_bundle["telemetry"]["output_tokens"], 500);
        assert_eq!(v2_bundle["telemetry"]["cache_read_tokens"], 500);
        assert_eq!(v2_bundle["telemetry"]["cache_write_tokens"], 75);
        assert!((v2_bundle["telemetry"]["cost_usd"].as_f64().unwrap() - 0.04).abs() < 1e-9);
        assert_eq!(v2_bundle["telemetry"]["cost_status"], "reported");

        let est_info = read_dgate_fork(&v2_db, "fk_est").unwrap();
        assert_eq!(est_info.telemetry.unwrap().cost_status, "estimated");

        let zero_verdict = tmp.path.join("fk_zero-verdict.json");
        write_sample_verdict(&zero_verdict, "fk_zero", &head);
        let zero_bundle = build_evidence_bundle(
            "T-ZERO",
            "fk_zero",
            &zero_verdict,
            &BundleOptions {
                dgate_db_path: Some(v2_db.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(zero_bundle.get("telemetry").is_none());

        // Fork absent from decision_events -> telemetry is None
        let absent_info = read_dgate_fork(&v2_db, "fk_absent").unwrap();
        assert!(absent_info.telemetry.is_none());

        // Default ForkTelemetry has cost_status == "unknown"
        let def = ForkTelemetry::default();
        assert_eq!(def.cost_status, "unknown");
        assert_eq!(def.input_tokens, 0);
    }

    #[test]
    fn test_check_wake_jump_and_wake_watch() {
        // Normal tick -> false
        assert!(!check_wake_jump(1000.0, 1005.0, 5.0, 5.0, DEFAULT_WAKE_JUMP_SEC));
        assert!(!check_wake_jump(1000.0, 1009.5, 9.5, 5.0, DEFAULT_WAKE_JUMP_SEC));

        // Exact boundary (expected 5.0 + threshold 10.0 == 15.0) -> false; strictly exceeding -> true
        assert!(!check_wake_jump(1000.0, 1015.0, 15.0, 5.0, DEFAULT_WAKE_JUMP_SEC));
        assert!(!check_wake_jump(1000.0, 985.0, 5.0, 5.0, DEFAULT_WAKE_JUMP_SEC));
        assert!(check_wake_jump(1000.0, 1015.001, 5.0, 5.0, DEFAULT_WAKE_JUMP_SEC));
        assert!(check_wake_jump(1000.0, 1005.0, 15.001, 5.0, DEFAULT_WAKE_JUMP_SEC));

        // >10s monotonic jump (wall normal, mono jumped) -> true
        assert!(check_wake_jump(1000.0, 1005.0, 16.0, 5.0, DEFAULT_WAKE_JUMP_SEC));

        // >10s forward wall-clock jump (mono paused during macOS/Linux sleep) -> true
        assert!(check_wake_jump(1000.0, 1020.0, 5.0, 5.0, DEFAULT_WAKE_JUMP_SEC));
        assert!(check_wake_jump(1000.0, 4605.0, 5.0, 5.0, DEFAULT_WAKE_JUMP_SEC));

        // Backward NTP wall-clock jump >10s -> true
        assert!(check_wake_jump(1000.0, 980.0, 5.0, 5.0, DEFAULT_WAKE_JUMP_SEC));
        assert!(check_wake_jump(1000.0, 989.0, 0.0, 0.0, DEFAULT_WAKE_JUMP_SEC));

        // WakeWatch stateful helper
        let mut default_ww = WakeWatch::default();
        assert_eq!(default_ww.threshold_sec(), DEFAULT_WAKE_JUMP_SEC);
        assert!(!default_ww.poll(0.0));

        let mut fast_ww = WakeWatch::new(0.02);
        thread::sleep(Duration::from_millis(50));
        assert!(fast_ww.poll(0.0));
        // Subsequent immediate poll sees fresh baseline -> false
        assert!(!fast_ww.poll(0.0));
    }

    #[test]
    fn test_daemon_wake_resets_backoff_and_probes_teamd() {
        let tmp = TempDir::new("wake_backoff_reset");
        let outbox_dir = tmp.path.join("outbox");
        let server = MockTeamdServer::start();

        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-wake", outbox, 5.0);

        let mut task_map = HashMap::new();
        task_map.insert("fk_wake".to_string(), TaskMapping::TaskId("T-WAKE".to_string()));
        let daemon = ReporterDaemon::new(client, None, task_map, None, "mac-laptop", 5.0);

        // 1) Enqueue an item and fail 6 times so it sits at 60s max exponential backoff
        let verdict_path = tmp.path.join("fk_wake-verdict.json");
        write_sample_verdict(&verdict_path, "fk_wake", &"4".repeat(40));
        let bundle =
            build_evidence_bundle("T-WAKE", "fk_wake", &verdict_path, &BundleOptions::default())
                .unwrap();
        let key = bundle["idempotency_key"].as_str().unwrap().to_string();
        let item_path = daemon
            .client()
            .outbox()
            .enqueue(&key, "/evidence", bundle)
            .unwrap();

        server.evidence_status.store(503, Ordering::Relaxed);
        let mut last_backoff = 0;
        for _ in 0..6 {
            last_backoff = daemon.run_once(false).unwrap().flush.next_backoff_sec;
        }
        assert_eq!(last_backoff, 60);

        // Normal backoff-respecting tick skips the paused item
        let skipped = daemon.run_once(true).unwrap();
        assert_eq!(skipped.flush.skipped, 1);
        assert_eq!(skipped.flush.sent, 0);
        let paused_item = daemon.client().outbox().read_item(&item_path).unwrap();
        assert_eq!(paused_item.attempts, 6);
        assert!(paused_item.next_retry_at > now_sec_f64() + 30.0);

        // 2) Teamd recovers while laptop was asleep; wake resets backoff and delivers immediately
        server.evidence_status.store(200, Ordering::Relaxed);
        let wake_res = daemon.handle_wake().unwrap();
        assert_eq!(wake_res.flush.sent, 1);
        assert_eq!(wake_res.flush.skipped, 0);
        assert_eq!(wake_res.flush.pending, 0);
        assert!(daemon.client().outbox().list_pending().unwrap().is_empty());

        let hbs = server.heartbeat_requests.lock().unwrap();
        assert_eq!(hbs.len(), 1);
        assert_eq!(hbs[0].path, "/heartbeat");
        assert_eq!(hbs[0].authorization, "Bearer dev-tok-wake");
        assert_eq!(hbs[0].payload["task_id"], "T-WAKE");
        assert_eq!(hbs[0].payload["fork_id"], "fk_wake");
        assert_eq!(hbs[0].payload["peer_id"], "mac-laptop");
        assert_eq!(hbs[0].payload["phase"], "wake");
        assert_eq!(hbs[0].payload["reason"], "system_wake");
        drop(hbs);

        // 3) If teamd is still returning 503 on wake, backoff restarts from attempt 1 (2s), not 60s
        let verdict2 = tmp.path.join("fk_wake2-verdict.json");
        write_sample_verdict(&verdict2, "fk_wake2", &"5".repeat(40));
        let bundle2 =
            build_evidence_bundle("T-WAKE2", "fk_wake2", &verdict2, &BundleOptions::default())
                .unwrap();
        let key2 = bundle2["idempotency_key"].as_str().unwrap().to_string();
        let item2_path = daemon
            .client()
            .outbox()
            .enqueue(&key2, "/evidence", bundle2)
            .unwrap();

        server.evidence_status.store(503, Ordering::Relaxed);
        for _ in 0..6 {
            let _ = daemon.run_once(false).unwrap();
        }
        assert_eq!(daemon.run_once(true).unwrap().flush.skipped, 1);

        let wake_503 = daemon.handle_wake().unwrap();
        assert_eq!(wake_503.flush.skipped, 0);
        assert_eq!(wake_503.flush.failed, 1);
        assert_eq!(wake_503.flush.next_backoff_sec, 2);
        let refreshed_item = daemon.client().outbox().read_item(&item2_path).unwrap();
        assert_eq!(refreshed_item.attempts, 1);

        // Direct reset_backoff clears next_retry_at to 0.0 and is idempotent
        assert_eq!(daemon.client().reset_backoff().unwrap(), 1);
        let reset_item = daemon.client().outbox().read_item(&item2_path).unwrap();
        assert_eq!(reset_item.attempts, 0);
        assert_eq!(reset_item.next_retry_at, 0.0);
        assert_eq!(daemon.client().reset_backoff().unwrap(), 0);
    }

    #[test]
    fn test_daemon_run_forever_triggers_wake_watch_on_clock_jump() {
        let tmp = TempDir::new("wake_loop");
        let outbox_dir = tmp.path.join("outbox");
        let server = MockTeamdServer::start();

        let outbox = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-loop", outbox, 5.0);
        // Without mapped tasks the wake heartbeat reports the device alone
        let daemon = ReporterDaemon::new(client, None, HashMap::new(), None, "mac-loop", 0.1)
            .with_wake_threshold(0.02);

        let verdict_path = tmp.path.join("fk_loop-verdict.json");
        write_sample_verdict(&verdict_path, "fk_loop", &"6".repeat(40));
        let bundle =
            build_evidence_bundle("T-LOOP", "fk_loop", &verdict_path, &BundleOptions::default())
                .unwrap();
        let key = bundle["idempotency_key"].as_str().unwrap().to_string();
        daemon
            .client()
            .outbox()
            .enqueue(&key, "/evidence", bundle)
            .unwrap();

        // Fail 6 times -> paused for 60s
        server.evidence_status.store(503, Ordering::Relaxed);
        for _ in 0..6 {
            let _ = daemon.run_once(false).unwrap();
        }
        let pre_loop_evidence_count = server.evidence_requests.lock().unwrap().len();

        // Server is now healthy, but backoff still pauses normal ticks
        server.evidence_status.store(200, Ordering::Relaxed);
        let stop = AtomicBool::new(false);
        let mut sleep_calls = 0usize;
        daemon
            .run_forever_with_sleep(&stop, |_dur| {
                sleep_calls += 1;
                if sleep_calls == 1 {
                    // Tick 1 respected 60s backoff -> still no retry sent, only the regular heartbeat
                    assert_eq!(
                        server.evidence_requests.lock().unwrap().len(),
                        pre_loop_evidence_count
                    );
                    assert_eq!(server.heartbeat_requests.lock().unwrap().len(), 1);
                    // Simulate suspend/wake exceeding poll_interval (0.1s) + threshold (0.02s)
                    thread::sleep(Duration::from_millis(180));
                } else {
                    // Tick 2 handled wake; stop cleanly now
                    stop.store(true, Ordering::Relaxed);
                }
            })
            .unwrap();

        assert_eq!(sleep_calls, 2);
        assert!(daemon.client().outbox().list_pending().unwrap().is_empty());
        assert_eq!(
            server.evidence_requests.lock().unwrap().len(),
            pre_loop_evidence_count + 1
        );

        let hbs = server.heartbeat_requests.lock().unwrap();
        let phases: Vec<&Value> = hbs.iter().map(|hb| &hb.payload["phase"]).collect();
        assert_eq!(phases, ["online", "wake"]);
        assert!(hbs[1].payload.get("task_id").is_none());
        assert_eq!(hbs[1].payload["peer_id"], "mac-loop");
    }

    #[test]
    fn test_heartbeats_keep_the_device_online_and_running_forks_leased() {
        let tmp = TempDir::new("regular_heartbeat");
        let server = MockTeamdServer::start();
        let db_path = tmp.path.join("dgate.db");
        create_sample_dgate_db(&db_path, "fk_finished");
        let dgate = Connection::open(&db_path).unwrap();
        dgate
            .execute_batch(
                "CREATE TEMP TABLE copy AS SELECT * FROM forks;
                 UPDATE copy SET fork_id = 'fk_running', status = 'open';
                 INSERT INTO forks SELECT * FROM copy;",
            )
            .unwrap();
        let task_map = HashMap::from([
            ("fk_running".to_string(), TaskMapping::TaskId("T-RUN".to_string())),
            ("fk_finished".to_string(), TaskMapping::TaskId("T-FIN".to_string())),
        ]);

        // An installed reporter that watches nothing still reports the device.
        let new_client = |dir: &str| {
            let outbox = FileOutbox::new(tmp.path.join(dir), DEFAULT_MAX_FILES).unwrap();
            ReporterClient::new(&server.url, "dev-tok", outbox, 5.0)
        };
        let idle = ReporterDaemon::new(new_client("a"), None, HashMap::new(), None, "box", 0.1);
        let stop = AtomicBool::new(false);
        idle.run_forever_with_sleep(&stop, |_| stop.store(true, Ordering::Relaxed)).unwrap();
        {
            let hbs = server.heartbeat_requests.lock().unwrap();
            assert_eq!(hbs.len(), 1, "sent at start, not only after a wake-up");
            assert_eq!(hbs[0].payload["peer_id"], "box");
            assert!(hbs[0].payload.get("task_id").is_none());
        }
        server.heartbeat_requests.lock().unwrap().clear();

        let busy =
            ReporterDaemon::new(new_client("b"), None, task_map, Some(db_path), "box", 0.1);
        assert!(busy.send_heartbeats().ok);
        let hbs = server.heartbeat_requests.lock().unwrap();
        let tasks: Vec<Option<&str>> =
            hbs.iter().map(|hb| hb.payload.get("task_id").and_then(Value::as_str)).collect();
        assert_eq!(tasks, [Some("T-RUN"), None], "finished work gets no new lease");
        assert_eq!(hbs[0].payload["fork_id"], "fk_running");
    }

    #[test]
    fn test_reporter_client_with_relay_delivers_heartbeat_and_outbox_over_e2ee() {
        use peers_relay::tunnel::{
            BackgroundRelayHandle, HostKeypair, HostUplinkHandle, RelayClientConfig,
        };
        use peers_relay::RelayConfig;

        let server = MockTeamdServer::start();
        let teamd_addr: std::net::SocketAddr = server
            .url
            .trim_start_matches("http://")
            .parse()
            .unwrap();

        let relay = BackgroundRelayHandle::start(RelayConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            ..Default::default()
        })
        .expect("start background relay");
        let relay_url = format!("ws://{}", relay.addr());

        let kp = HostKeypair::generate().unwrap();
        let uplink =
            HostUplinkHandle::start_with_keypair(&relay_url, kp.clone(), teamd_addr).unwrap();
        let status = uplink.status();
        for _ in 0..40 {
            if status.is_connected() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(status.is_connected(), "relay uplink did not connect");

        let dir = TempDir::new("reporter_relay_e2ee");
        let outbox = FileOutbox::new(dir.path.join("outbox"), 100).unwrap();
        let relay_cfg =
            RelayClientConfig::new(&relay_url, kp.host_id(), &kp.sign_pub_b64()).unwrap();
        let client = ReporterClient::new("relay://e2ee", "secret-relay-tok", outbox, 5.0)
            .with_relay(relay_cfg);

        // 1. Heartbeat over blind E2EE relay
        let hb = client.send_heartbeat("T-RELAY-1", "fk_r1", "win-relay", "coding", None);
        assert!(hb.ok, "relay heartbeat failed: {hb:?}");
        assert_eq!(hb.status, 200);
        {
            let hbs = server.heartbeat_requests.lock().unwrap();
            assert_eq!(hbs.len(), 1);
            assert_eq!(hbs[0].authorization, "Bearer secret-relay-tok");
            assert_eq!(hbs[0].payload["task_id"], "T-RELAY-1");
        }

        // 2. Outbox evidence delivery over blind E2EE relay
        client
            .outbox()
            .enqueue(
                "ev-relay-1",
                "/evidence",
                json!({"task_id": "T-RELAY-1", "idempotency_key": "ev-relay-1"}),
            )
            .unwrap();
        let flushed = client.flush_outbox(false);
        assert_eq!(flushed.sent, 1);
        assert_eq!(flushed.failed, 0);
        assert!(client.outbox().list_pending().unwrap().is_empty());

        uplink.shutdown();
        relay.shutdown();
    }

    #[test]
    fn missing_coder_model_retains_outbox_item_and_refreshes_on_rescan() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_thread = thread::spawn(move || {
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let end = pos + 4;
                            header_end = Some(end);
                            let hdr = String::from_utf8_lossy(&raw[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let req = String::from_utf8_lossy(&raw).to_string();
                let (code, body) = if idx == 0 {
                    assert!(
                        !req.contains("anthropic/claude-opus-4"),
                        "first attempt should lack coder model"
                    );
                    (
                        "400 Bad Request",
                        r#"{"error":"missing coder_model","code":"missing_coder_model"}"#,
                    )
                } else {
                    assert!(
                        req.contains("anthropic/claude-opus-4"),
                        "second attempt should carry refreshed model: {req}"
                    );
                    ("200 OK", r#"{"ok":true,"task_status":"verified"}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let dir = TempDir::new("reporter_missing_model");
        let vdir = dir.path.join("verify");
        fs::create_dir_all(&vdir).unwrap();
        let verdict_file = vdir.join("fk_mm1-verdict.json");
        fs::write(
            &verdict_file,
            serde_json::to_string(&json!({
                "fork_id": "fk_mm1",
                "target_head": "abc1234",
                "decision": "pass",
                "producer_model": "google/gemini-verifier"
            }))
            .unwrap(),
        )
        .unwrap();

        let outbox = FileOutbox::new(dir.path.join("outbox"), 10).unwrap();
        let mut task_map = HashMap::new();
        task_map.insert(
            "fk_mm1".to_string(),
            TaskMapping::TaskId("T-MM-1".to_string()),
        );
        let mut errs = Vec::new();
        let enq = scan_verify_dir(&vdir, &task_map, &outbox, None, "mac-rep", "/evidence", &mut errs)
            .unwrap();
        assert_eq!(enq.len(), 1);
        let client = ReporterClient::new(&format!("http://{addr}"), "tok", outbox, 5.0);
        let first = client.flush_outbox(false);
        assert_eq!(first.failed, 1);
        assert_eq!(first.results[0].status, Some(400), "{first:?}");
        assert_eq!(
            client.outbox().list_pending().unwrap().len(),
            1,
            "missing_coder_model must keep pending outbox item on disk"
        );

        // Operator populates assignee_model in task_map; rescan refreshes pending item in place.
        task_map.insert(
            "fk_mm1".to_string(),
            TaskMapping::Detailed(DetailedTaskMapping {
                task_id: "T-MM-1".to_string(),
                branch: String::new(),
                head: String::new(),
                assignee_model: "anthropic/claude-opus-4".to_string(),
                reporter_peer_id: "mac-rep".to_string(),
                evidence_files: Vec::new(),
            }),
        );
        let mut errs2 = Vec::new();
        let _ = scan_verify_dir(
            &vdir,
            &task_map,
            client.outbox(),
            None,
            "mac-rep",
            "/evidence",
            &mut errs2,
        )
        .unwrap();
        let second = client.flush_outbox(true);
        assert_eq!(second.sent, 1, "{second:?}");
        assert!(client.outbox().list_pending().unwrap().is_empty());
        server_thread.join().unwrap();
    }

    #[test]
    fn no_recorded_worker_409_retries_and_missing_verdict_file_backfills_model() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_thread = thread::spawn(move || {
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let end = pos + 4;
                            header_end = Some(end);
                            for line in String::from_utf8_lossy(&raw[..pos]).lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let req = String::from_utf8_lossy(&raw).to_string();
                let (code, body) = if idx == 0 {
                    (
                        "409 Conflict",
                        r#"{"error":"Task T-NRW-1 has no recorded worker yet (running). Claim it or move it to `verifying` before submitting a passing check."}"#,
                    )
                } else {
                    assert!(
                        req.contains("anthropic/claude-opus-4"),
                        "backfilled model expected on retry: {req}"
                    );
                    ("200 OK", r#"{"ok":true,"task_status":"verified"}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let dir = TempDir::new("reporter_nrw_backfill");
        let outbox = FileOutbox::new(dir.path.join("outbox"), 10).unwrap();
        // Enqueue a pending bundle WITHOUT any verdict file on disk and WITHOUT assignee_model.
        outbox
            .enqueue(
                "fk_nrw1:abc1234:deadbeef",
                "/evidence",
                json!({
                    "task_id": "T-NRW-1",
                    "fork_id": "fk_nrw1",
                    "idempotency_key": "fk_nrw1:abc1234:deadbeef",
                    "verdict": {"decision": "pass", "target_head": "abc1234", "producer_model": "google/gemini-2.5-pro"}
                }),
            )
            .unwrap();
        let client = ReporterClient::new(&format!("http://{addr}"), "tok", outbox, 5.0);
        let r1 = client.flush_outbox(false);
        assert_eq!(r1.rejected, 0, "409 no recorded worker must NOT be permanently rejected: {r1:?}");
        assert_eq!(r1.failed, 1);
        assert_eq!(client.outbox().list_pending().unwrap().len(), 1);
        assert!(!client.outbox().is_rejected("fk_nrw1:abc1234:deadbeef"));

        // Operator populates assignee_model in task_map while verdict file is absent.
        let mut task_map = HashMap::new();
        task_map.insert(
            "fk_nrw1".to_string(),
            TaskMapping::Detailed(DetailedTaskMapping {
                task_id: "T-NRW-1".to_string(),
                branch: String::new(),
                head: String::new(),
                assignee_model: "anthropic/claude-opus-4".to_string(),
                reporter_peer_id: "mac-rep".to_string(),
                evidence_files: Vec::new(),
            }),
        );
        let updated = refresh_pending_missing_models(client.outbox(), &task_map, None);
        assert_eq!(updated, 1, "expected pending outbox item to be backfilled without verdict file");
        let r2 = client.flush_outbox(true);
        assert_eq!(r2.sent, 1, "{r2:?}");
        assert!(client.outbox().list_pending().unwrap().is_empty());
        server_thread.join().unwrap();
    }

    #[test]
    fn previously_rejected_no_worker_key_is_released_without_deleting_log() {
        let dir = TempDir::new("reporter_release_rejected");
        let outbox = FileOutbox::new(dir.path.join("outbox"), 10).unwrap();
        let p = outbox
            .enqueue("k-prev-409", "/evidence", json!({"task_id": "T-1"}))
            .unwrap();
        outbox.remember_rejected_key("k-prev-409").unwrap();
        outbox
            .mark_rejected(
                &p,
                "HTTP 409: {\"error\":\"Task T-1 has no recorded worker yet (running).\"}",
            )
            .unwrap();
        // Permanent non-retryable rejection must stay blocked.
        let p2 = outbox
            .enqueue("k-perm-422", "/evidence", json!({"task_id": "T-2"}))
            .unwrap();
        outbox.remember_rejected_key("k-perm-422").unwrap();
        outbox
            .mark_rejected(&p2, "HTTP 422: {\"reject_reason\":\"same_model_family\"}")
            .unwrap();

        assert!(outbox.is_rejected("k-prev-409"));
        assert!(outbox.is_rejected("k-perm-422"));

        let released = outbox.release_retryable_rejections();
        assert_eq!(released, 1);
        assert!(!outbox.is_rejected("k-prev-409"));
        assert!(outbox.is_rejected("k-perm-422"));
        // Rejection audit log must be preserved verbatim.
        assert_eq!(outbox.rejected_log().len(), 2);
        // Calling again is a clean no-op.
        assert_eq!(outbox.release_retryable_rejections(), 0);
    }

    #[test]
    fn task_map_created_after_startup_is_loaded_automatically() {
        let tmp = TempDir::new("map_created_later");
        let verify_dir = tmp.path.join("verify");
        let map_path = tmp.path.join("task_map.json");
        write_sample_verdict(&verify_dir.join("fk_late-verdict.json"), "fk_late", &"a".repeat(40));

        let server = MockTeamdServer::start();
        let outbox = FileOutbox::new(tmp.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-late", outbox, 5.0);
        let daemon = ReporterDaemon::new(client, Some(verify_dir.clone()), HashMap::new(), None, "mac-1", 0.1)
            .with_task_map_path(map_path.clone());

        assert!(daemon.task_map_snapshot().is_empty());
        assert!(
            daemon
                .last_task_map_warning()
                .is_some_and(|w| w.contains("does not exist yet")),
            "expected missing task-map warning on startup"
        );

        let r1 = daemon.run_once(false).unwrap();
        assert_eq!(r1.enqueued.len(), 1);
        assert!(r1.enqueued[0].task_id.is_empty());
        assert_eq!(r1.enqueued[0].fork_id, "fk_late");
        assert_eq!(r1.flush.sent, 1);
        assert_eq!(daemon.warned_unmapped_forks(), vec!["fk_late".to_string()]);
        {
            let reqs = server.evidence_requests.lock().unwrap();
            assert_eq!(reqs.len(), 1);
            assert_eq!(reqs[0].payload["fork_id"], "fk_late");
            assert!(reqs[0].payload.get("task_id").is_none());
        }

        // Create the task map after startup; the next scan reloads it automatically
        // and maps subsequent verdicts by task_id.
        fs::write(&map_path, r#"{"fk_late":"T-LATE","fk_mapped":"T-MAPPED"}"#).unwrap();
        write_sample_verdict(&verify_dir.join("fk_mapped-verdict.json"), "fk_mapped", &"b".repeat(40));
        let r2 = daemon.run_once(false).unwrap();
        assert_eq!(r2.enqueued.len(), 1);
        assert_eq!(r2.enqueued[0].task_id, "T-MAPPED");
        assert_eq!(r2.flush.sent, 1);
        assert!(daemon.last_task_map_warning().is_none());
        assert!(daemon.warned_unmapped_forks().is_empty());
        assert_eq!(server.evidence_requests.lock().unwrap().len(), 2);
        assert_eq!(
            server.evidence_requests.lock().unwrap()[1].payload["task_id"],
            "T-MAPPED"
        );
    }

    #[test]
    fn task_map_updated_after_startup_reflects_new_mapping() {
        let tmp = TempDir::new("map_updated");
        let verify_dir = tmp.path.join("verify");
        let map_path = tmp.path.join("task_map.json");
        fs::write(&map_path, r#"{"fk_a":"T-A1"}"#).unwrap();
        write_sample_verdict(&verify_dir.join("fk_a-verdict.json"), "fk_a", &"1".repeat(40));

        let server = MockTeamdServer::start();
        let outbox = FileOutbox::new(tmp.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-upd", outbox, 5.0);
        let daemon = ReporterDaemon::new(client, Some(verify_dir.clone()), HashMap::new(), None, "mac-1", 0.1)
            .with_task_map_path(map_path.clone());

        let r1 = daemon.run_once(false).unwrap();
        assert_eq!(r1.flush.sent, 1);
        assert_eq!(
            server.evidence_requests.lock().unwrap()[0].payload["task_id"],
            "T-A1"
        );

        // Update existing entry (same-length task_id change) and add a new fork mapping.
        fs::write(&map_path, r#"{"fk_a":"T-A2","fk_b":"T-B1"}"#).unwrap();
        write_sample_verdict(&verify_dir.join("fk_b-verdict.json"), "fk_b", &"2".repeat(40));

        let r2 = daemon.run_once(false).unwrap();
        assert_eq!(r2.enqueued.len(), 1);
        assert_eq!(r2.enqueued[0].task_id, "T-B1");
        assert_eq!(r2.flush.sent, 1);
        let snap = daemon.task_map_snapshot();
        assert!(matches!(snap.get("fk_a"), Some(TaskMapping::TaskId(id)) if id == "T-A2"));
        assert!(matches!(snap.get("fk_b"), Some(TaskMapping::TaskId(id)) if id == "T-B1"));
        assert_eq!(
            server.evidence_requests.lock().unwrap()[1].payload["task_id"],
            "T-B1"
        );
    }

    #[test]
    fn malformed_task_map_warns_retains_prior_map_and_keeps_heartbeats_running() {
        let tmp = TempDir::new("map_malformed");
        let verify_dir = tmp.path.join("verify");
        let map_path = tmp.path.join("task_map.json");
        let valid_json = r#"{"fk_ok":"T-OK"}"#;
        fs::write(&map_path, valid_json).unwrap();
        write_sample_verdict(&verify_dir.join("fk_ok-verdict.json"), "fk_ok", &"3".repeat(40));

        let server = MockTeamdServer::start();
        let outbox = FileOutbox::new(tmp.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-badjson", outbox, 5.0);
        let daemon = ReporterDaemon::new(client, Some(verify_dir), HashMap::new(), None, "mac-ok", 0.1)
            .with_task_map_path(map_path.clone());

        assert!(daemon.last_task_map_warning().is_none());
        assert_eq!(daemon.task_map_snapshot().len(), 1);

        // Corrupt the task map JSON; daemon must warn, retain T-OK, and keep heartbeating.
        fs::write(&map_path, "{not valid json").unwrap();
        let r1 = daemon.run_once(false).unwrap();
        assert_eq!(r1.enqueued.len(), 1);
        assert_eq!(r1.enqueued[0].task_id, "T-OK");
        assert_eq!(r1.flush.sent, 1);
        let warn = daemon
            .last_task_map_warning()
            .expect("expected warning for malformed JSON");
        assert!(warn.contains("invalid JSON"), "unexpected warning: {warn}");
        assert!(warn.contains("1 entries"), "unexpected warning: {warn}");
        assert!(matches!(
            daemon.task_map_snapshot().get("fk_ok"),
            Some(TaskMapping::TaskId(id)) if id == "T-OK"
        ));

        // Main loop must continue sending heartbeats despite malformed map on disk.
        let stop = AtomicBool::new(false);
        daemon
            .run_forever_with_sleep(&stop, |_| stop.store(true, Ordering::Relaxed))
            .unwrap();
        assert_eq!(server.heartbeat_requests.lock().unwrap().len(), 1);
        assert_eq!(
            server.heartbeat_requests.lock().unwrap()[0].payload["peer_id"],
            "mac-ok"
        );

        // Restoring the exact prior valid JSON clears the warning cleanly.
        fs::write(&map_path, valid_json).unwrap();
        assert!(daemon.reload_task_map());
        assert!(daemon.last_task_map_warning().is_none());
    }

    #[test]
    fn missing_verify_dir_and_task_map_warn_cleanly_without_crashing() {
        let tmp = TempDir::new("missing_cfg");
        let server = MockTeamdServer::start();

        // Case A: neither --verify-dir nor --task-map configured.
        let outbox_a = FileOutbox::new(tmp.path.join("outbox_a"), DEFAULT_MAX_FILES).unwrap();
        let client_a = ReporterClient::new(&server.url, "dev-tok-a", outbox_a, 5.0);
        let daemon_a = ReporterDaemon::new(client_a, None, HashMap::new(), None, "peer-a", 0.1);
        let warns_a = daemon_a.config_warnings();
        assert!(
            warns_a.iter().any(|w| w.contains("--verify-dir")),
            "expected --verify-dir warning: {warns_a:?}"
        );
        assert!(
            warns_a.iter().any(|w| w.contains("--task-map")),
            "expected --task-map warning: {warns_a:?}"
        );
        assert!(daemon_a.run_once(false).is_ok());
        assert!(daemon_a.send_heartbeats().ok);

        // Case B: both point to nonexistent paths.
        let missing_dir = tmp.path.join("no_such_verify_dir");
        let missing_map = tmp.path.join("no_such_task_map.json");
        let outbox_b = FileOutbox::new(tmp.path.join("outbox_b"), DEFAULT_MAX_FILES).unwrap();
        let client_b = ReporterClient::new(&server.url, "dev-tok-b", outbox_b, 5.0);
        let daemon_b = ReporterDaemon::new(
            client_b,
            Some(missing_dir),
            HashMap::new(),
            None,
            "peer-b",
            0.1,
        )
        .with_task_map_path(missing_map);
        let warns_b = daemon_b.config_warnings();
        assert!(
            warns_b.iter().any(|w| w.contains("--verify-dir") && w.contains("does not exist")),
            "expected nonexistent --verify-dir warning: {warns_b:?}"
        );
        assert!(
            warns_b.iter().any(|w| w.contains("--task-map") && w.contains("does not exist")),
            "expected nonexistent --task-map warning: {warns_b:?}"
        );
        assert!(daemon_b.run_once(false).is_ok());
        assert!(daemon_b.send_heartbeats().ok);
    }

    #[test]
    fn unmapped_verdict_with_fork_id_enqueues_without_task_id() {
        let tmp = TempDir::new("unmapped_fork_forward");
        let verify_dir = tmp.path.join("verify");
        let head = "9".repeat(40);
        let verdict_path = verify_dir.join("fk_only-verdict.json");
        let raw_verdict = write_sample_verdict(&verdict_path, "fk_only", &head);
        let expected_sha = sha256_hex(&raw_verdict);
        let expected_key = make_idempotency_key("fk_only", &head, &expected_sha);

        let server = MockTeamdServer::start();
        let outbox = FileOutbox::new(tmp.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-unmap", outbox, 5.0);
        let daemon = ReporterDaemon::new(client, Some(verify_dir), HashMap::new(), None, "mac-1", 0.1);

        let res = daemon.run_once(false).unwrap();
        assert_eq!(res.enqueued.len(), 1);
        assert_eq!(res.enqueued[0].fork_id, "fk_only");
        assert!(res.enqueued[0].task_id.is_empty());
        assert_eq!(res.enqueued[0].idempotency_key, expected_key);
        assert_eq!(res.flush.sent, 1);
        assert_eq!(daemon.warned_unmapped_forks(), vec!["fk_only".to_string()]);

        let reqs = server.evidence_requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].payload["fork_id"], "fk_only");
        assert_eq!(reqs[0].payload["idempotency_key"], expected_key);
        assert!(
            reqs[0].payload.get("task_id").is_none(),
            "task_id must be omitted when forwarding unmapped fork_id: {}",
            reqs[0].payload
        );
    }

    #[test]
    fn mapped_verdict_keeps_existing_task_id_and_empty_map_entry_skips() {
        let tmp = TempDir::new("mapped_keeps_task_id");
        let verify_dir = tmp.path.join("verify");
        let head = "8".repeat(40);
        write_sample_verdict(&verify_dir.join("fk_mapped-verdict.json"), "fk_mapped", &head);
        write_sample_verdict(&verify_dir.join("fk_blank_map-verdict.json"), "fk_blank_map", &head);

        let mut task_map = HashMap::new();
        task_map.insert(
            "fk_mapped".to_string(),
            TaskMapping::TaskId("T-MAP-1".to_string()),
        );
        task_map.insert(
            "fk_blank_map".to_string(),
            TaskMapping::TaskId(String::new()),
        );

        let server = MockTeamdServer::start();
        let outbox = FileOutbox::new(tmp.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let client = ReporterClient::new(&server.url, "dev-tok-map", outbox, 5.0);
        let daemon = ReporterDaemon::new(client, Some(verify_dir), task_map, None, "mac-1", 0.1);

        let res = daemon.run_once(false).unwrap();
        assert_eq!(res.enqueued.len(), 1);
        assert_eq!(res.enqueued[0].task_id, "T-MAP-1");
        assert_eq!(res.enqueued[0].fork_id, "fk_mapped");
        assert_eq!(res.flush.sent, 1);
        assert!(daemon.warned_unmapped_forks().is_empty());

        let reqs = server.evidence_requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].payload["task_id"], "T-MAP-1");
        assert_eq!(reqs[0].payload["fork_id"], "fk_mapped");
    }

    #[test]
    fn empty_fork_id_without_task_map_is_skipped() {
        let tmp = TempDir::new("empty_fork_skipped");
        let verify_dir = tmp.path.join("verify");
        let head = "7".repeat(40);
        // Filename stem is also empty so neither verdict.fork_id nor filename supplies one.
        write_sample_verdict(&verify_dir.join("-verdict.json"), "", &head);

        let outbox = FileOutbox::new(tmp.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let mut seen_unmapped = BTreeSet::new();
        let mut errs = Vec::new();
        let enqueued = scan_verify_dir_inner(
            &verify_dir,
            &HashMap::new(),
            &outbox,
            None,
            "mac-1",
            "/evidence",
            &mut errs,
            Some(&mut seen_unmapped),
        )
        .unwrap();
        assert!(enqueued.is_empty());
        assert!(errs.is_empty());
        assert!(seen_unmapped.is_empty());
        assert!(outbox.list_pending().unwrap().is_empty());

        // Whitespace-only fork_id with empty filename stem is also skipped cleanly.
        write_sample_verdict(&verify_dir.join("-verdict.json"), "   ", &head);
        let enqueued_ws = scan_verify_dir_inner(
            &verify_dir,
            &HashMap::new(),
            &outbox,
            None,
            "mac-1",
            "/evidence",
            &mut errs,
            Some(&mut seen_unmapped),
        )
        .unwrap();
        assert!(enqueued_ws.is_empty());
        assert!(seen_unmapped.is_empty());
        assert!(outbox.list_pending().unwrap().is_empty());
    }

    #[test]
    fn unmapped_fork_rejects_400_and_409_without_looping_and_retries_404() {
        let tmp = TempDir::new("unmapped_status_handling");
        let verify_dir = tmp.path.join("verify");
        let head = "6".repeat(40);
        let v_400 = verify_dir.join("fk_old_hub-verdict.json");
        let v_409 = verify_dir.join("fk_ambiguous-verdict.json");
        let v_404 = verify_dir.join("fk_missing_task-verdict.json");

        // 1) Generic non-retryable 400 is permanently rejected (no loop).
        //    (Legacy 400 "task_id is required" from pre-#117 hubs is tested separately as retryable.)
        write_sample_verdict(&v_400, "fk_old_hub", &head);
        let server_400 = MockTeamdServer::start();
        server_400.evidence_status.store(400, Ordering::Relaxed);
        let outbox_400 = FileOutbox::new(tmp.path.join("ob_400"), DEFAULT_MAX_FILES).unwrap();
        let d_400 = ReporterDaemon::new(
            ReporterClient::new(&server_400.url, "tok", outbox_400, 5.0),
            Some(verify_dir.clone()),
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        );
        let r1 = d_400.run_once(false).unwrap();
        assert_eq!(r1.flush.rejected, 1);
        assert_eq!(r1.flush.pending, 0);
        let _ = d_400.run_once(false).unwrap();
        assert_eq!(server_400.evidence_requests.lock().unwrap().len(), 1);
        let _ = fs::remove_file(&v_400);

        // 2) Hub returning a generic non-retryable 409 is permanently rejected (fail closed).
        //    (Ambiguous fork_id 409 is tested separately as retryable.)
        write_sample_verdict(&v_409, "fk_ambiguous", &head);
        let server_409 = MockTeamdServer::start();
        server_409.evidence_status.store(409, Ordering::Relaxed);
        let outbox_409 = FileOutbox::new(tmp.path.join("ob_409"), DEFAULT_MAX_FILES).unwrap();
        let d_409 = ReporterDaemon::new(
            ReporterClient::new(&server_409.url, "tok", outbox_409, 5.0),
            Some(verify_dir.clone()),
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        );
        let r2 = d_409.run_once(false).unwrap();
        assert_eq!(r2.flush.rejected, 1);
        assert_eq!(r2.flush.pending, 0);
        let _ = d_409.run_once(false).unwrap();
        assert_eq!(server_409.evidence_requests.lock().unwrap().len(), 1);
        let _ = fs::remove_file(&v_409);

        // 3) Hub returning 404 (task not yet linked to fork_id) stays queued for retry.
        write_sample_verdict(&v_404, "fk_missing_task", &head);
        let server_404 = MockTeamdServer::start();
        server_404.evidence_status.store(404, Ordering::Relaxed);
        let outbox_404 = FileOutbox::new(tmp.path.join("ob_404"), DEFAULT_MAX_FILES).unwrap();
        let d_404 = ReporterDaemon::new(
            ReporterClient::new(&server_404.url, "tok", outbox_404, 5.0),
            Some(verify_dir),
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        );
        let r3 = d_404.run_once(false).unwrap();
        assert_eq!(r3.flush.rejected, 0);
        assert_eq!(r3.flush.failed, 1);
        assert_eq!(r3.flush.pending, 1);
    }

    #[test]
    fn late_task_map_backfills_pending_unmapped_item_and_survives_restart() {
        let tmp = TempDir::new("late_map_backfill");
        let verify_dir = tmp.path.join("verify");
        let outbox_dir = tmp.path.join("outbox");
        let map_path = tmp.path.join("task_map.json");
        let head = "a".repeat(40);
        let server = MockTeamdServer::start();

        // Part A: same daemon loop, verdict deleted after 404, Detailed map adds task_id + model.
        let v_same = verify_dir.join("fk_late_404-verdict.json");
        write_sample_verdict(&v_same, "fk_late_404", &head);
        server.evidence_status.store(404, Ordering::Relaxed);
        let outbox_a = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let daemon = ReporterDaemon::new(
            ReporterClient::new(&server.url, "tok-late", outbox_a, 5.0),
            Some(verify_dir.clone()),
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        )
        .with_task_map_path(map_path.clone());

        let r1 = daemon.run_once(false).unwrap();
        assert_eq!(r1.enqueued.len(), 1);
        assert!(r1.enqueued[0].task_id.is_empty());
        assert_eq!(r1.flush.failed, 1);
        assert_eq!(r1.flush.pending, 1);
        let key_same = r1.enqueued[0].idempotency_key.clone();
        // Remove verdict file so backfill must operate purely on the pending outbox item.
        fs::remove_file(&v_same).unwrap();

        fs::write(
            &map_path,
            serde_json::to_string(&json!({
                "fk_late_404": {
                    "task_id": "T-LATE-404",
                    "assignee_model": "anthropic/claude-opus-4"
                }
            }))
            .unwrap(),
        )
        .unwrap();
        server.evidence_status.store(200, Ordering::Relaxed);
        // respect_backoff = true proves backfill resets next_retry_at immediately.
        let r2 = daemon.run_once(true).unwrap();
        assert_eq!(r2.flush.sent, 1, "expected immediate delivery after backfill: {r2:?}");
        assert_eq!(r2.flush.pending, 0);
        {
            let reqs = server.evidence_requests.lock().unwrap();
            let sent_req = reqs
                .iter()
                .find(|r| r.payload["idempotency_key"] == key_same && r.payload.get("task_id").is_some())
                .expect("expected backfilled request for fk_late_404");
            assert_eq!(sent_req.payload["task_id"], "T-LATE-404");
            assert_eq!(sent_req.payload["assignee_model"], "anthropic/claude-opus-4");
        }

        // Part B: fresh daemon restart with TaskId-only mapping preserves existing assignee_model.
        let outbox_b = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let restart_key = "fk_restart:head123:deadbeef";
        outbox_b
            .enqueue(
                restart_key,
                "/evidence",
                json!({
                    "schema": 2,
                    "fork_id": "fk_restart",
                    "assignee_model": "openai/gpt-5-codex",
                    "idempotency_key": restart_key,
                    "verdict": {
                        "fork_id": "fk_restart",
                        "target_head": "head123",
                        "decision": "pass",
                        "producer_model": "google/gemini-2.5-pro"
                    }
                }),
            )
            .unwrap();
        server.evidence_status.store(404, Ordering::Relaxed);
        let before_restart = ReporterDaemon::new(
            ReporterClient::new(&server.url, "tok-late", outbox_b, 5.0),
            None,
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        )
        .with_task_map_path(map_path.clone());
        let r3 = before_restart.run_once(false).unwrap();
        assert_eq!(r3.flush.failed, 1);
        assert_eq!(r3.flush.pending, 1);
        drop(before_restart);

        fs::write(&map_path, r#"{"fk_restart":"T-RESTART"}"#).unwrap();
        server.evidence_status.store(200, Ordering::Relaxed);
        let outbox_c = FileOutbox::new(&outbox_dir, DEFAULT_MAX_FILES).unwrap();
        let restarted = ReporterDaemon::new(
            ReporterClient::new(&server.url, "tok-late", outbox_c, 5.0),
            None,
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        )
        .with_task_map_path(map_path.clone());
        let r4 = restarted.run_once(true).unwrap();
        assert_eq!(r4.flush.sent, 1, "expected delivery after restart backfill: {r4:?}");
        assert_eq!(r4.flush.pending, 0);
        {
            let reqs = server.evidence_requests.lock().unwrap();
            let sent_req = reqs
                .iter()
                .find(|r| r.payload["idempotency_key"] == restart_key && r.payload.get("task_id").is_some())
                .expect("expected backfilled request for fk_restart");
            assert_eq!(sent_req.payload["task_id"], "T-RESTART");
            assert_eq!(sent_req.payload["assignee_model"], "openai/gpt-5-codex");
        }

        // Part C: scan_verify_dir_inner refreshes pending unmapped item without clobbering model.
        let v_scan = verify_dir.join("fk_scan_bf-verdict.json");
        write_sample_verdict(&v_scan, "fk_scan_bf", &head);
        let outbox_d = FileOutbox::new(tmp.path.join("outbox_d"), DEFAULT_MAX_FILES).unwrap();
        let mut errs = Vec::new();
        let enq = scan_verify_dir(&verify_dir, &HashMap::new(), &outbox_d, None, "mac-1", "/evidence", &mut errs)
            .unwrap();
        assert_eq!(enq.len(), 1);
        let scan_key = enq[0].idempotency_key.clone();
        let scan_path = outbox_d.path_for_key(&scan_key);
        let mut item = outbox_d.read_item(&scan_path).unwrap();
        item.payload
            .as_object_mut()
            .unwrap()
            .insert("assignee_model".to_string(), Value::String("kept-model".to_string()));
        item.next_retry_at = now_sec_f64() + 60.0;
        outbox_d.update_item(&scan_path, &item).unwrap();

        let mut scan_map = HashMap::new();
        scan_map.insert("fk_scan_bf".to_string(), TaskMapping::TaskId("T-SCAN-BF".to_string()));
        let refreshed = scan_verify_dir(&verify_dir, &scan_map, &outbox_d, None, "mac-1", "/evidence", &mut errs)
            .unwrap();
        assert_eq!(refreshed.len(), 1);
        let after = outbox_d.read_item(&scan_path).unwrap();
        assert_eq!(after.payload["task_id"], "T-SCAN-BF");
        assert_eq!(after.payload["assignee_model"], "kept-model");
        assert_eq!(after.next_retry_at, 0.0);
    }

    #[test]
    fn unmapped_backlog_over_500_does_not_starve_mapped_verdicts() {
        let tmp = TempDir::new("unmapped_quota_protection");
        let verify_dir = tmp.path.join("verify");
        let head = "b".repeat(40);
        fs::create_dir_all(&verify_dir).unwrap();

        // Part A: 505 unmapped verdicts sort alphabetically before 1 mapped verdict.
        for i in 0..505usize {
            let fork_id = format!("a_unmap_{i:03}");
            write_sample_verdict(
                &verify_dir.join(format!("{fork_id}-verdict.json")),
                &fork_id,
                &head,
            );
        }
        write_sample_verdict(&verify_dir.join("z_mapped-verdict.json"), "z_mapped", &head);
        let mut task_map = HashMap::new();
        task_map.insert(
            "z_mapped".to_string(),
            TaskMapping::TaskId("T-MAPPED-PRIORITY".to_string()),
        );

        let outbox_a = FileOutbox::new(tmp.path.join("outbox_a"), DEFAULT_MAX_FILES).unwrap();
        let mut errs = Vec::new();
        let enq = scan_verify_dir(
            &verify_dir,
            &task_map,
            &outbox_a,
            None,
            "mac-1",
            "/evidence",
            &mut errs,
        )
        .unwrap();
        assert!(
            enq.iter().any(|r| r.fork_id == "z_mapped" && r.task_id == "T-MAPPED-PRIORITY"),
            "mapped verdict must be enqueued ahead of >500 unmapped verdicts"
        );
        // 1 mapped + 400 unmapped (100 slots reserved out of 500)
        assert_eq!(enq.len(), 401, "expected 1 mapped + 400 unmapped enqueued");
        assert_eq!(outbox_a.list_pending().unwrap().len(), 401);
        assert!(
            errs.iter().any(|e| e.contains("unmapped cap")),
            "expected unmapped cap notice in scan errors: {errs:?}"
        );

        // Part B: even if 500 unmapped files are already on disk (full cap), a newly arriving
        // mapped verdict evicts the oldest unmapped item and delivers immediately.
        let full_dir = tmp.path.join("outbox_full_unmapped");
        fs::create_dir_all(&full_dir).unwrap();
        let future = now_sec_f64() + 3600.0;
        for i in 0..DEFAULT_MAX_FILES {
            let key = format!("u_old_{i:03}");
            let entry = OutboxItem {
                idempotency_key: key.clone(),
                endpoint: "/evidence".to_string(),
                payload: json!({
                    "schema": 2,
                    "fork_id": key,
                    "idempotency_key": key,
                }),
                created_at: (i + 1) as u64,
                created_at_ns: (i + 1) as u128,
                attempts: 1,
                next_retry_at: future,
                last_error: Some("HTTP 404: not found".to_string()),
            };
            let path = full_dir.join(format!("{}.json", safe_key(&key)));
            fs::write(&path, serde_json::to_vec(&entry).unwrap()).unwrap();
        }
        let server = MockTeamdServer::start();
        let outbox_b = FileOutbox::new(&full_dir, DEFAULT_MAX_FILES).unwrap();
        assert_eq!(outbox_b.list_pending().unwrap().len(), DEFAULT_MAX_FILES);

        let verify_urgent = tmp.path.join("verify_urgent");
        write_sample_verdict(&verify_urgent.join("fk_urgent-verdict.json"), "fk_urgent", &head);
        let mut urgent_map = HashMap::new();
        urgent_map.insert(
            "fk_urgent".to_string(),
            TaskMapping::TaskId("T-URGENT".to_string()),
        );
        let daemon = ReporterDaemon::new(
            ReporterClient::new(&server.url, "tok-urgent", outbox_b, 5.0),
            Some(verify_urgent),
            urgent_map,
            None,
            "mac-1",
            0.1,
        );
        let res = daemon.run_once(true).unwrap();
        assert_eq!(res.enqueued.len(), 1);
        assert_eq!(res.enqueued[0].task_id, "T-URGENT");
        assert_eq!(res.flush.sent, 1);
        assert_eq!(res.flush.pending, DEFAULT_MAX_FILES - 1);
        assert!(!daemon.client().outbox().is_pending("u_old_000"));
        assert!(daemon.client().outbox().is_pending("u_old_001"));
        assert_eq!(
            server.evidence_requests.lock().unwrap()[0].payload["task_id"],
            "T-URGENT"
        );

        // Part C: mapped items are never evicted for other mapped items.
        let outbox_c = FileOutbox::new(tmp.path.join("outbox_mapped_only"), 2).unwrap();
        outbox_c
            .enqueue("m1", "/evidence", json!({"task_id": "T-1"}))
            .unwrap();
        outbox_c
            .enqueue("m2", "/evidence", json!({"task_id": "T-2"}))
            .unwrap();
        let err = outbox_c
            .enqueue("m3", "/evidence", json!({"task_id": "T-3"}))
            .unwrap_err();
        assert!(matches!(err, ReporterError::OutboxFull(_)));
        assert!(outbox_c.is_pending("m1"));
        assert!(outbox_c.is_pending("m2"));
    }

    #[test]
    fn ambiguous_fork_id_409_retries_and_succeeds_after_resolution() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_thread = thread::spawn(move || {
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let end = pos + 4;
                            header_end = Some(end);
                            for line in String::from_utf8_lossy(&raw[..pos]).lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let (code, body) = if idx == 0 {
                    (
                        "409 Conflict",
                        r#"{"error":"Ambiguous fork_id 'fk_amb': matches multiple tasks; task_id is required."}"#,
                    )
                } else {
                    ("200 OK", r#"{"ok":true,"task_status":"verified"}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let dir = TempDir::new("ambiguous_fork_409");
        let verify_dir = dir.path.join("verify");
        let head = "c".repeat(40);
        write_sample_verdict(&verify_dir.join("fk_amb-verdict.json"), "fk_amb", &head);
        let outbox = FileOutbox::new(dir.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let daemon = ReporterDaemon::new(
            ReporterClient::new(&format!("http://{addr}"), "tok-amb", outbox, 5.0),
            Some(verify_dir),
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        );

        let r1 = daemon.run_once(false).unwrap();
        assert_eq!(r1.enqueued.len(), 1);
        let key = r1.enqueued[0].idempotency_key.clone();
        assert_eq!(r1.flush.rejected, 0, "409 Ambiguous fork_id must not be rejected: {r1:?}");
        assert_eq!(r1.flush.failed, 1);
        assert_eq!(r1.flush.pending, 1);
        assert!(!daemon.client().outbox().is_rejected(&key));

        let r2 = daemon.run_once(false).unwrap();
        assert_eq!(r2.flush.sent, 1, "expected retry to succeed once hub resolves ambiguity: {r2:?}");
        assert_eq!(r2.flush.pending, 0);
        assert!(daemon.client().outbox().is_sent(&key));
        assert!(!daemon.client().outbox().is_rejected(&key));
        server_thread.join().unwrap();

        // Previously blacklisted Ambiguous fork_id key is released while preserving audit log.
        let dir2 = TempDir::new("ambiguous_release");
        let ob2 = FileOutbox::new(dir2.path.join("outbox"), 10).unwrap();
        let p = ob2
            .enqueue("k-amb-prev", "/evidence", json!({"fork_id": "fk_amb"}))
            .unwrap();
        ob2.remember_rejected_key("k-amb-prev").unwrap();
        ob2.mark_rejected(
            &p,
            "HTTP 409: {\"error\":\"Ambiguous fork_id 'fk_amb': matches multiple tasks; task_id is required.\"}",
        )
        .unwrap();
        let p2 = ob2
            .enqueue("k-perm-422", "/evidence", json!({"task_id": "T-2"}))
            .unwrap();
        ob2.remember_rejected_key("k-perm-422").unwrap();
        ob2.mark_rejected(&p2, "HTTP 422: {\"reject_reason\":\"same_model_family\"}")
            .unwrap();

        assert_eq!(ob2.release_retryable_rejections(), 1);
        assert!(!ob2.is_rejected("k-amb-prev"));
        assert!(ob2.is_rejected("k-perm-422"));
        assert_eq!(ob2.rejected_log().len(), 2);
    }

    #[test]
    fn unmapped_newest_first_evicts_old_404_and_delivers_fresh_verdict() {
        let tmp = TempDir::new("unmapped_newest_evict");
        let head = "d".repeat(40);

        // Part A: 405 old unmapped verdicts in verify_dir (alphabetically before fresh verdict)
        // on an empty outbox -> newest 400 are enqueued, including the fresh verdict.
        let verify_a = tmp.path.join("verify_a");
        fs::create_dir_all(&verify_a).unwrap();
        for i in 0..405usize {
            let fork_id = format!("aaa_old_{i:03}");
            write_sample_verdict(
                &verify_a.join(format!("{fork_id}-verdict.json")),
                &fork_id,
                &head,
            );
        }
        thread::sleep(Duration::from_millis(20));
        write_sample_verdict(&verify_a.join("zzz_newest-verdict.json"), "zzz_newest", &head);

        let outbox_a = FileOutbox::new(tmp.path.join("outbox_a"), DEFAULT_MAX_FILES).unwrap();
        let mut errs = Vec::new();
        let enq = scan_verify_dir(
            &verify_a,
            &HashMap::new(),
            &outbox_a,
            None,
            "mac-1",
            "/evidence",
            &mut errs,
        )
        .unwrap();
        assert_eq!(enq.len(), 400);
        assert!(
            enq.iter().any(|r| r.fork_id == "zzz_newest"),
            "newest unmapped verdict must be enqueued ahead of 405 older unmapped verdicts"
        );
        assert!(
            !enq.iter().any(|r| r.fork_id == "aaa_old_000"),
            "oldest unmapped verdict should be deferred when >400 exist"
        );

        // Part B: 405 old unmapped verdicts already queued in the outbox (with old_050..055
        // marked HTTP 404 and older items marked HTTP 503). A newly created unmapped verdict
        // enters the outbox, prefers evicting the 404 items over non-404 older items, and
        // delivers cleanly without starving or thrashing.
        let verify_b = tmp.path.join("verify_b");
        let outbox_b_dir = tmp.path.join("outbox_b");
        fs::create_dir_all(&verify_b).unwrap();
        fs::create_dir_all(&outbox_b_dir).unwrap();
        let future = now_sec_f64() + 3600.0;
        let mut old_keys = Vec::with_capacity(405);
        for i in 0..405usize {
            let fork_id = format!("aaa_old_{i:03}");
            let vpath = verify_b.join(format!("{fork_id}-verdict.json"));
            write_sample_verdict(&vpath, &fork_id, &head);
            let bundle = build_evidence_bundle(
                "",
                &fork_id,
                &vpath,
                &BundleOptions {
                    reporter_peer_id: "mac-1".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let key = bundle["idempotency_key"].as_str().unwrap().to_string();
            let last_error = if (50..56).contains(&i) {
                "HTTP 404: {\"error\":\"task not found\"}"
            } else {
                "HTTP 503: service unavailable"
            };
            let entry = OutboxItem {
                idempotency_key: key.clone(),
                endpoint: "/evidence".to_string(),
                payload: bundle,
                created_at: (i + 1) as u64,
                created_at_ns: (i + 1) as u128,
                attempts: 1,
                next_retry_at: future,
                last_error: Some(last_error.to_string()),
            };
            fs::write(
                outbox_b_dir.join(format!("{}.json", safe_key(&key))),
                serde_json::to_vec(&entry).unwrap(),
            )
            .unwrap();
            old_keys.push(key);
        }
        thread::sleep(Duration::from_millis(20));
        write_sample_verdict(&verify_b.join("zzz_fresh-verdict.json"), "zzz_fresh", &head);

        let server = MockTeamdServer::start();
        let outbox_b = FileOutbox::new(&outbox_b_dir, DEFAULT_MAX_FILES).unwrap();
        let daemon = ReporterDaemon::new(
            ReporterClient::new(&server.url, "tok-fresh", outbox_b, 5.0),
            Some(verify_b),
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        );
        let r1 = daemon.run_once(true).unwrap();
        assert_eq!(r1.enqueued.len(), 1);
        assert_eq!(r1.enqueued[0].fork_id, "zzz_fresh");
        assert_eq!(r1.flush.sent, 1);
        assert_eq!(r1.flush.pending, 399);
        assert_eq!(
            server.evidence_requests.lock().unwrap()[0].payload["fork_id"],
            "zzz_fresh"
        );
        // The 6 HTTP 404 items were evicted before older non-404 item aaa_old_000.
        for idx in 50..56 {
            assert!(
                !daemon.client().outbox().is_pending(&old_keys[idx]),
                "expected 404 item aaa_old_{idx:03} to be evicted first"
            );
        }
        assert!(
            daemon.client().outbox().is_pending(&old_keys[0]),
            "older non-404 item should survive while 404 items are available to evict"
        );
        let r2 = daemon.run_once(true).unwrap();
        assert!(
            r2.enqueued.iter().all(|r| r.fork_id != "zzz_fresh"),
            "already-sent fresh verdict must not be re-enqueued"
        );
        // After zzz_fresh is sent, the remaining 6 newer-than-oldest verdicts (aaa_old_055..050)
        // converge into the top 400 newest slots, displacing aaa_old_000..004.
        assert_eq!(r2.enqueued.len(), 6);
        assert!(daemon.client().outbox().is_sent(&r1.enqueued[0].idempotency_key));

        // Part C: fallback to oldest unmapped when none have 404, and never evict mapped items.
        let outbox_c = FileOutbox::new(tmp.path.join("outbox_c"), 5).unwrap();
        outbox_c
            .enqueue("m_keep", "/evidence", json!({"task_id": "T-KEEP"}))
            .unwrap();
        for i in 0..4usize {
            outbox_c
                .enqueue(&format!("u{i}"), "/evidence", json!({"fork_id": format!("fk_{i}")}))
                .unwrap();
            thread::sleep(Duration::from_millis(2));
        }
        outbox_c
            .enqueue("u4", "/evidence", json!({"fork_id": "fk_4"}))
            .unwrap();
        assert!(outbox_c.is_pending("m_keep"));
        assert!(!outbox_c.is_pending("u0"));
        assert!(outbox_c.is_pending("u1"));
        assert!(outbox_c.is_pending("u4"));

        let outbox_d = FileOutbox::new(tmp.path.join("outbox_d"), 5).unwrap();
        for i in 0..5usize {
            outbox_d
                .enqueue(&format!("m{i}"), "/evidence", json!({"task_id": format!("T-{i}")}))
                .unwrap();
        }
        let err = outbox_d
            .enqueue("u_blocked", "/evidence", json!({"fork_id": "fk_blocked"}))
            .unwrap_err();
        assert!(matches!(err, ReporterError::OutboxFull(_)));
        for i in 0..5usize {
            assert!(outbox_d.is_pending(&format!("m{i}")));
        }
    }

    #[test]
    fn legacy_hub_400_task_id_required_retries_and_releases_recorded_key() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_thread = thread::spawn(move || {
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let end = pos + 4;
                            header_end = Some(end);
                            for line in String::from_utf8_lossy(&raw[..pos]).lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let (code, body) = if idx == 0 {
                    ("400 Bad Request", r#"{"error":"task_id is required."}"#)
                } else {
                    ("200 OK", r#"{"ok":true,"task_status":"verified"}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let dir = TempDir::new("legacy_400_task_id");
        let verify_dir = dir.path.join("verify");
        let head = "e".repeat(40);
        write_sample_verdict(&verify_dir.join("fk_legacy-verdict.json"), "fk_legacy", &head);
        let outbox = FileOutbox::new(dir.path.join("outbox"), DEFAULT_MAX_FILES).unwrap();
        let daemon = ReporterDaemon::new(
            ReporterClient::new(&format!("http://{addr}"), "tok-legacy", outbox, 5.0),
            Some(verify_dir),
            HashMap::new(),
            None,
            "mac-1",
            0.1,
        );

        let r1 = daemon.run_once(false).unwrap();
        assert_eq!(r1.enqueued.len(), 1);
        let key = r1.enqueued[0].idempotency_key.clone();
        assert_eq!(
            r1.flush.rejected, 0,
            "400 'task_id is required.' must not be permanently rejected: {r1:?}"
        );
        assert_eq!(r1.flush.failed, 1);
        assert_eq!(r1.flush.pending, 1);
        assert!(!daemon.client().outbox().is_rejected(&key));

        let r2 = daemon.run_once(false).unwrap();
        assert_eq!(
            r2.flush.sent, 1,
            "expected retry to deliver once hub is upgraded: {r2:?}"
        );
        assert_eq!(r2.flush.pending, 0);
        assert!(daemon.client().outbox().is_sent(&key));
        assert!(!daemon.client().outbox().is_rejected(&key));
        server_thread.join().unwrap();

        // Previously blacklisted legacy 400 key is released while preserving .rejected_log.json.
        let dir2 = TempDir::new("legacy_400_release");
        let ob2 = FileOutbox::new(dir2.path.join("outbox"), 10).unwrap();
        let p_legacy = ob2
            .enqueue("k-legacy-400", "/evidence", json!({"fork_id": "fk_legacy"}))
            .unwrap();
        ob2.remember_rejected_key("k-legacy-400").unwrap();
        ob2.mark_rejected(&p_legacy, "HTTP 400: {\"error\":\"task_id is required.\"}")
            .unwrap();
        let p_bad = ob2
            .enqueue("k-bad-400", "/evidence", json!({"task_id": "T-1"}))
            .unwrap();
        ob2.remember_rejected_key("k-bad-400").unwrap();
        ob2.mark_rejected(&p_bad, "HTTP 400: {\"error\":\"invalid payload\"}")
            .unwrap();
        let p_422 = ob2
            .enqueue("k-perm-422", "/evidence", json!({"task_id": "T-2"}))
            .unwrap();
        ob2.remember_rejected_key("k-perm-422").unwrap();
        ob2.mark_rejected(&p_422, "HTTP 422: {\"reject_reason\":\"same_model_family\"}")
            .unwrap();

        assert_eq!(ob2.release_retryable_rejections(), 1);
        assert!(!ob2.is_rejected("k-legacy-400"));
        assert!(ob2.is_rejected("k-bad-400"));
        assert!(ob2.is_rejected("k-perm-422"));
        assert_eq!(ob2.rejected_log().len(), 3);
    }

    #[test]
    fn closed_task_409_and_400_stop_retrying_and_record_rejection() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let responses = vec![
            (
                "409 Conflict",
                r#"{"error":"Task T-DONE has no recorded worker yet (done). Claim it or move it to `verifying` before submitting a passing check."}"#,
            ),
            (
                "409 Conflict",
                r#"{"error":"Task T-CXL has no recorded worker yet (cancelled)."}"#,
            ),
            (
                "409 Conflict",
                r#"{"error":"Task T-HC is closed or already verified (human_closed)."}"#,
            ),
            (
                "400 Bad Request",
                r#"{"code":"task_closed","error":"task is closed"}"#,
            ),
            (
                "400 Bad Request",
                r#"{"status":"done","error":"already finalized"}"#,
            ),
        ];
        let expected_count = responses.len();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_thread = thread::spawn(move || {
            for (code, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let end = pos + 4;
                            header_end = Some(end);
                            for line in String::from_utf8_lossy(&raw[..pos]).lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let resp = format!(
                    "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let dir = TempDir::new("reporter_closed_tasks");
        let outbox = FileOutbox::new(dir.path.join("outbox"), 10).unwrap();
        let keys = [
            "fk_done:1:aaa",
            "fk_cxl:1:bbb",
            "fk_hc:1:ccc",
            "fk_tc:1:ddd",
            "fk_st:1:eee",
        ];
        for (idx, key) in keys.iter().enumerate() {
            outbox
                .enqueue(key, "/evidence", json!({"task_id": format!("T-{idx}")}))
                .unwrap();
        }

        let client = ReporterClient::new(&format!("http://{addr}"), "tok", outbox, 5.0);
        let flush = client.flush_outbox(false);
        assert_eq!(flush.rejected, expected_count, "{flush:?}");
        assert_eq!(flush.failed, 0, "{flush:?}");
        assert_eq!(flush.pending, 0, "{flush:?}");
        assert!(client.outbox().list_pending().unwrap().is_empty());

        for key in keys {
            assert!(client.outbox().is_rejected(key), "{key} must stay rejected");
        }
        assert_eq!(client.outbox().rejected_log().len(), expected_count);
        assert_eq!(
            client.outbox().release_retryable_rejections(),
            0,
            "closed-task rejections must never be released back into the outbox"
        );
        for key in keys {
            assert!(
                client.outbox().is_rejected(key),
                "{key} must remain rejected after release_retryable_rejections"
            );
        }

        server_thread.join().unwrap();
    }

    #[test]
    fn release_retryable_rejections_checks_only_latest_record_per_key() {
        let dir = TempDir::new("reporter_latest_reject_only");
        let outbox = FileOutbox::new(dir.path.join("outbox"), 10).unwrap();

        // Key 1: earlier record was retryable "no recorded worker yet", latest record is a
        // different permanent 409 -> MUST NOT be released.
        let k1 = "k-retryable-then-permanent";
        let p1 = outbox.enqueue(k1, "/evidence", json!({"task_id": "T-1"})).unwrap();
        outbox.remember_rejected_key(k1).unwrap();
        outbox
            .mark_rejected(
                &p1,
                "HTTP 409: {\"error\":\"Task T-1 has no recorded worker yet (running).\"}",
            )
            .unwrap();
        let p1_again = outbox.enqueue(k1, "/evidence", json!({"task_id": "T-1"})).unwrap();
        outbox
            .mark_rejected(
                &p1_again,
                "HTTP 409: {\"error\":\"You did the work of task T-1, so you cannot pass it yourself.\"}",
            )
            .unwrap();

        // Key 2: earlier record was retryable, latest record indicates closed task with
        // "no recorded worker yet (done)" -> MUST NOT be released.
        let k2 = "k-retryable-then-closed";
        let p2 = outbox.enqueue(k2, "/evidence", json!({"task_id": "T-2"})).unwrap();
        outbox.remember_rejected_key(k2).unwrap();
        outbox
            .mark_rejected(
                &p2,
                "HTTP 409: {\"error\":\"Task T-2 has no recorded worker yet (running).\"}",
            )
            .unwrap();
        let p2_again = outbox.enqueue(k2, "/evidence", json!({"task_id": "T-2"})).unwrap();
        outbox
            .mark_rejected(
                &p2_again,
                "HTTP 409: {\"error\":\"Task T-2 has no recorded worker yet (done).\"}",
            )
            .unwrap();

        // Key 3: earlier record was permanent, latest record is retryable -> MUST be released.
        let k3 = "k-permanent-then-retryable";
        let p3 = outbox.enqueue(k3, "/evidence", json!({"task_id": "T-3"})).unwrap();
        outbox.remember_rejected_key(k3).unwrap();
        outbox
            .mark_rejected(&p3, "HTTP 409: {\"error\":\"transient conflict\"}")
            .unwrap();
        let p3_again = outbox.enqueue(k3, "/evidence", json!({"task_id": "T-3"})).unwrap();
        outbox
            .mark_rejected(
                &p3_again,
                "HTTP 409: {\"error\":\"Task T-3 has no recorded worker yet (running).\"}",
            )
            .unwrap();

        let released = outbox.release_retryable_rejections();
        assert_eq!(released, 1, "only key whose latest record is retryable should be released");
        assert!(outbox.is_rejected(k1), "latest permanent 409 must keep k1 rejected");
        assert!(outbox.is_rejected(k2), "latest closed-task 409 must keep k2 rejected");
        assert!(!outbox.is_rejected(k3), "latest retryable 409 must release k3");
        // Audit log stays intact across all historical entries.
        assert_eq!(outbox.rejected_log().len(), 6);
        assert_eq!(outbox.release_retryable_rejections(), 0);
    }
}
