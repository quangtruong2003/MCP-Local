//! Redacted MCP lifecycle diagnostics used to distinguish server-side failures
//! from connector/tool-registry failures that happen before a request reaches
//! this process.
//!
//! Security invariants:
//! - never stores tool arguments, file paths, file contents, capability tokens,
//!   public endpoint URLs, or raw MCP session ids;
//! - session ids are represented only by a short SHA-256 fingerprint;
//! - the tool schema is represented only by a count and SHA-256 fingerprint.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc::{sync_channel, Receiver, SyncSender},
    Arc, Mutex,
};
use std::time::{SystemTime, UNIX_EPOCH};

use rmcp::model::Tool;
use serde::Serialize;
use sha2::{Digest, Sha256};

const EVENT_CAP: usize = 200;
const SESSION_FINGERPRINT_HEX: usize = 16;
const LOG_QUEUE_CAP: usize = 512;
const LOG_FILE_CAP: u64 = 4 * 1024 * 1024;

#[derive(Debug)]
enum LogJob {
    Event(McpDiagnosticEvent),
    #[cfg(test)]
    Flush(std::sync::mpsc::Sender<()>),
}

#[derive(Debug, Clone, Serialize)]
pub struct McpDiagnosticEvent {
    pub seq: u64,
    pub ts_unix_ms: u128,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handler_instance_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_matches_baseline: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_session_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_session_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_ok: Option<bool>,
}

impl McpDiagnosticEvent {
    fn new(kind: &str) -> Self {
        Self {
            seq: 0,
            ts_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            kind: kind.to_string(),
            handler_instance_id: None,
            protocol_version: None,
            tool_name: None,
            tool_count: None,
            schema_sha256: None,
            schema_matches_baseline: None,
            http_method: None,
            http_path: None,
            request_session_fingerprint: None,
            response_session_fingerprint: None,
            http_status: None,
            duration_ms: None,
            resource_label: None,
            resource_ok: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct McpDiagnosticsSnapshot {
    pub baseline_tool_count: usize,
    pub baseline_schema_sha256: String,
    pub schema_change_count: u64,
    pub handler_instance_count: u64,
    pub log_dropped: u64,
    pub recent_events: Vec<McpDiagnosticEvent>,
}

#[derive(Debug, Default)]
struct Inner {
    baseline_tool_count: Option<usize>,
    baseline_schema_sha256: Option<String>,
    schema_change_count: u64,
    next_handler_instance_id: u64,
    next_event_seq: u64,
    recent_events: VecDeque<McpDiagnosticEvent>,
    known_tools: HashSet<String>,
    log_sender: Option<SyncSender<LogJob>>,
}

#[derive(Default)]
pub struct McpDiagnostics {
    pub usage: crate::usage::Usage,
    pub(crate) computer: crate::computer_use::ComputerUse,
    pub(crate) tasks: crate::execution::tasks::TaskRegistry,
    inner: Mutex<Inner>,
    log_dropped: Arc<AtomicU64>,
}

impl McpDiagnostics {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bounded asynchronous diagnostics; authoritative security audit is separate.
    pub fn set_log_file(&self, path: PathBuf) {
        let mut inner = self.inner.lock().unwrap();
        if inner.log_sender.is_some() {
            return;
        }
        let (sender, receiver) = sync_channel(LOG_QUEUE_CAP);
        let dropped = self.log_dropped.clone();
        match std::thread::Builder::new()
            .name("mcp-diagnostic-log".into())
            .spawn(move || log_worker(path, receiver, dropped))
        {
            Ok(_) => inner.log_sender = Some(sender),
            Err(_) => {
                self.log_dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn register_handler(&self, tools: &[Tool]) -> u64 {
        self.register_handler_with_fingerprint(tools, &schema_fingerprint(tools))
    }

    pub(crate) fn register_handler_with_fingerprint(&self, tools: &[Tool], fingerprint: &(usize,String)) -> u64 {
        let (count, hash) = (fingerprint.0, &fingerprint.1);
        let handler_id = {
            let mut inner = self.inner.lock().unwrap();
            let matches = inner.baseline_tool_count == Some(count) && inner.baseline_schema_sha256.as_deref() == Some(hash.as_str());
            if !matches {
                inner.known_tools.extend(tools.iter().map(|t| t.name.to_string()));
            }
            ensure_baseline(&mut inner, count, hash);
            inner.next_handler_instance_id += 1;
            let handler_id = inner.next_handler_instance_id;
            let mut event = McpDiagnosticEvent::new("handler_created");
            event.handler_instance_id = Some(handler_id);
            event.tool_count = Some(count);
            event.schema_sha256 = Some(hash.clone());
            event.schema_matches_baseline = Some(
                inner.baseline_tool_count == Some(count)
                    && inner.baseline_schema_sha256.as_deref() == Some(hash.as_str()),
            );
            push_event(&mut inner, event, &self.log_dropped);
            handler_id
        };
        handler_id
    }

    pub fn record_initialized(&self, handler_id: u64, protocol_version: Option<String>) {
        let mut event = McpDiagnosticEvent::new("initialized");
        event.handler_instance_id = Some(handler_id);
        event.protocol_version = protocol_version.map(|v| safe_protocol(&v));
        self.push(event);
    }

    pub fn record_tools_list(
        &self,
        handler_id: u64,
        protocol_version: Option<String>,
        tools: &[Tool],
    ) {
        let (count, hash) = schema_fingerprint(tools);
        {
            let mut inner = self.inner.lock().unwrap();
            ensure_baseline(&mut inner, count, &hash);
            let matches = inner.baseline_tool_count == Some(count)
                && inner.baseline_schema_sha256.as_deref() == Some(hash.as_str());
            if !matches {
                inner.schema_change_count += 1;
            }
            let mut event = McpDiagnosticEvent::new("tools_list");
            event.handler_instance_id = Some(handler_id);
            event.protocol_version = protocol_version.map(|v| safe_protocol(&v));
            event.tool_count = Some(count);
            event.schema_sha256 = Some(hash);
            event.schema_matches_baseline = Some(matches);
            push_event(&mut inner, event, &self.log_dropped);
        }
    }

    pub fn record_resources_list(&self, handler_id: u64) {
        let mut event = McpDiagnosticEvent::new("resources_list");
        event.handler_instance_id = Some(handler_id);
        self.push(event);
    }

    pub fn record_resource_read(&self, handler_id: u64, uri: &str, ok: bool) {
        let mut event = McpDiagnosticEvent::new("resource_read");
        event.handler_instance_id = Some(handler_id);
        event.resource_label = Some(match uri {
            "ui://local-workspace/screenshot-v1.html" => "screenshot-v1",
            "ui://local-workspace/screenshot-v2.html" => "screenshot-v2",
            "ui://local-workspace/ui-probe-v1.html" => "ui-probe-v1",
            _ => "(unknown resource)",
        }.into());
        event.resource_ok = Some(ok);
        self.push(event);
    }

    pub fn record_tool_call(&self, handler_id: u64, tool_name: &str) {
        let mut event = McpDiagnosticEvent::new("tool_call");
        event.handler_instance_id = Some(handler_id);
        let mut inner = self.inner.lock().unwrap();
        event.tool_name = Some(if inner.known_tools.contains(tool_name) {
            tool_name.to_string()
        } else {
            "(unknown tool)".into()
        });
        push_event(&mut inner, event, &self.log_dropped);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_http_request(
        &self,
        method: &str,
        path: &str,
        request_session_id: Option<&str>,
        response_session_id: Option<&str>,
        status: u16,
        duration_ms: u64,
    ) {
        let mut event = McpDiagnosticEvent::new("http_request");
        event.http_method = Some(
            match method {
                "GET" | "POST" | "DELETE" | "HEAD" | "OPTIONS" => method,
                _ => "(other)",
            }
            .to_string(),
        );
        event.http_path = Some(
            match path {
                "/" | "/mcp" | "/mcp/" => path,
                _ => "(other)",
            }
            .to_string(),
        );
        event.request_session_fingerprint = request_session_id.map(session_fingerprint);
        event.response_session_fingerprint = response_session_id.map(session_fingerprint);
        event.http_status = Some(status);
        event.duration_ms = Some(duration_ms);
        self.push(event);
    }

    pub fn snapshot(&self) -> McpDiagnosticsSnapshot {
        let inner = self.inner.lock().unwrap();
        McpDiagnosticsSnapshot {
            baseline_tool_count: inner.baseline_tool_count.unwrap_or_default(),
            baseline_schema_sha256: inner.baseline_schema_sha256.clone().unwrap_or_default(),
            schema_change_count: inner.schema_change_count,
            handler_instance_count: inner.next_handler_instance_id,
            log_dropped: self.log_dropped.load(Ordering::Relaxed),
            recent_events: inner.recent_events.iter().cloned().collect(),
        }
    }

    fn push(&self, event: McpDiagnosticEvent) {
        push_event(&mut self.inner.lock().unwrap(), event, &self.log_dropped);
    }

    #[cfg(test)]
    fn flush_log(&self) {
        let sender = self.inner.lock().unwrap().log_sender.clone().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        sender.send(LogJob::Flush(tx)).unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    }
}

// Only well-formed, date-shaped protocol versions are retained; Debug may
// include a wrapper. Never persist arbitrary client-provided version strings.
fn safe_protocol(value: &str) -> String {
    let candidate = value
        .strip_prefix("ProtocolVersion(\"")
        .and_then(|v| v.strip_suffix("\")"))
        .unwrap_or(value);
    let b = candidate.as_bytes();
    if b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
    {
        candidate.to_owned()
    } else {
        "(unknown version)".into()
    }
}
fn log_worker(path: PathBuf, rx: Receiver<LogJob>, dropped: Arc<AtomicU64>) {
    for job in rx {
        match job {
            LogJob::Event(event) => {
                if append_log(&path, &event).is_err() {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
            #[cfg(test)]
            LogJob::Flush(reply) => {
                let _ = reply.send(());
            }
        }
    }
}
fn append_log(path: &std::path::Path, event: &McpDiagnosticEvent) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut line = serde_json::to_vec(event).map_err(std::io::Error::other)?;
    line.push(b'\n');
    if std::fs::metadata(path)
        .map(|m| m.len())
        .unwrap_or(0)
        .saturating_add(line.len() as u64)
        > LOG_FILE_CAP
    {
        let mut backup = path.as_os_str().to_os_string();
        backup.push(".1");
        let backup = PathBuf::from(backup);
        match std::fs::remove_file(&backup) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        std::fs::rename(path, backup)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}

fn ensure_baseline(inner: &mut Inner, count: usize, hash: &str) {
    if inner.baseline_schema_sha256.is_none() {
        inner.baseline_tool_count = Some(count);
        inner.baseline_schema_sha256 = Some(hash.to_string());
    }
}

fn push_event(inner: &mut Inner, mut event: McpDiagnosticEvent, dropped: &AtomicU64) {
    inner.next_event_seq += 1;
    event.seq = inner.next_event_seq;
    if inner.recent_events.len() == EVENT_CAP {
        inner.recent_events.pop_front();
    }
    // Assign sequence and enqueue the exact event under the same short lock.
    // Concurrent callers cannot persist a newer event twice or reorder sends.
    if let Some(sender) = &inner.log_sender {
        if sender.try_send(LogJob::Event(event.clone())).is_err() {
            dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    inner.recent_events.push_back(event);
}

fn session_fingerprint(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let full = format!("{digest:x}");
    full[..SESSION_FINGERPRINT_HEX].to_string()
}

pub(crate) fn schema_fingerprint(tools: &[Tool]) -> (usize, String) {
    let mut value = serde_json::to_value(tools).unwrap_or(serde_json::Value::Null);
    canonicalize_json(&mut value);
    let bytes = serde_json::to_vec(&value).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    (tools.len(), format!("{digest:x}"))
}

fn canonicalize_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                canonicalize_json(item);
            }
        }
        serde_json::Value::Object(map) => {
            let mut sorted = std::collections::BTreeMap::new();
            for (key, mut child) in std::mem::take(map) {
                canonicalize_json(&mut child);
                sorted.insert(key, child);
            }
            map.extend(sorted);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_diagnostics_never_store_untrusted_uri() {
        let d = McpDiagnostics::new();
        d.record_resources_list(1);
        d.record_resource_read(1, "ui://local-workspace/ui-probe-v1.html", true);
        d.record_resource_read(1, "ui://secret/private-token", false);
        let snapshot = d.snapshot();
        assert_eq!(snapshot.recent_events[1].resource_label.as_deref(), Some("ui-probe-v1"));
        assert_eq!(snapshot.recent_events[2].resource_ok, Some(false));
        assert!(!serde_json::to_string(&snapshot).unwrap().contains("private-token"));
    }

    #[test]
    fn concurrent_logging_is_ordered_and_untrusted_labels_are_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("diagnostics.jsonl");
        let diagnostics = Arc::new(McpDiagnostics::new());
        diagnostics.set_log_file(path.clone());
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let diagnostics = diagnostics.clone();
                scope.spawn(move || {
                    for _ in 0..20 {
                        diagnostics.record_tool_call(1, "secret-input");
                        diagnostics.record_http_request(
                            "POST",
                            "/secret-path",
                            Some("secret-session"),
                            None,
                            404,
                            1,
                        );
                    }
                });
            }
        });
        diagnostics.record_initialized(1, Some("secret-version".into()));
        diagnostics.flush_log();
        let log = std::fs::read_to_string(path).unwrap();
        assert!(!log.contains("secret-"));
        let seq: Vec<u64> = log
            .lines()
            .map(|l| {
                serde_json::from_str::<serde_json::Value>(l).unwrap()["seq"]
                    .as_u64()
                    .unwrap()
            })
            .collect();
        assert_eq!(seq, (1..=321).collect::<Vec<_>>());
        assert_eq!(diagnostics.snapshot().log_dropped, 0);
        assert_eq!(safe_protocol("2026-07-28"), "2026-07-28");
    }

    #[test]
    fn session_fingerprint_never_contains_raw_session_id() {
        let raw = "secret-session-id-123";
        let fingerprint = session_fingerprint(raw);
        assert_eq!(fingerprint.len(), SESSION_FINGERPRINT_HEX);
        assert!(!fingerprint.contains(raw));
    }

    /// Regression: the persisted JSONL line must carry the same monotonically
    /// increasing `seq` as the in-memory ring buffer (the old implementation
    /// serialized before `push_event` assigned the seq, so every JSONL line
    /// was written with `seq: 0`).
    #[test]
    fn jsonl_lines_carry_assigned_seq() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("mcp_diagnostics.jsonl");
        let diagnostics = McpDiagnostics::new();
        diagnostics.set_log_file(log_path.clone());

        let handler = diagnostics.register_handler(&[]);
        diagnostics.record_tool_call(handler, "list_workspaces");
        diagnostics.record_tool_call(handler, "read_file");

        diagnostics.flush_log();
        let contents = std::fs::read_to_string(&log_path).unwrap();
        let lines: Vec<&str> = contents.lines().collect();
        assert_eq!(lines.len(), 3, "register + two tool calls");
        for (index, line) in lines.iter().enumerate() {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(
                event["seq"],
                serde_json::json!(index as u64 + 1),
                "JSONL line {index} must carry seq {}",
                index + 1
            );
        }

        // The in-memory snapshot agrees with the persisted lines.
        let snapshot = diagnostics.snapshot();
        let persisted: Vec<u64> = lines
            .iter()
            .map(|line| {
                serde_json::from_str::<serde_json::Value>(line).unwrap()["seq"]
                    .as_u64()
                    .unwrap()
            })
            .collect();
        let in_memory: Vec<u64> = snapshot.recent_events.iter().map(|e| e.seq).collect();
        assert_eq!(persisted, in_memory);
    }
}
