//! Local-only observability. Only numeric measurements and approved labels reach disk.
//! The bounded worker owns SQLite and tokenization; overload is visible, never blocks MCP.
pub mod monitor;
mod resources;
use monitor::{HealthState, MonitorSnapshot, ProbeOutcome, SessionDetail, SessionSummary};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PAYLOAD_CAP: usize = 64 * 1024;
const RETENTION_SECS: i64 = 30 * 86400;
const ROW_CAP: i64 = 200_000;
const QUEUE_CAP: usize = 128;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn elapsed(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}

#[derive(Default)]
pub struct Payload {
    bytes: u64,
    text: Vec<u8>,
    invalid: bool,
}
impl Write for Payload {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes = self.bytes.saturating_add(buf.len() as u64);
        if self.bytes <= PAYLOAD_CAP as u64 {
            self.text.extend_from_slice(buf);
        } else {
            self.text.clear();
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Payload {
    pub fn measure<T: Serialize>(value: &T) -> Self {
        let mut p = Self::default();
        if serde_json::to_writer(&mut p, value).is_err() {
            p.invalid = true;
            p.text.clear();
        }
        p
    }
    fn tokens(&self) -> (u64, bool) {
        if self.invalid {
            return (0, true);
        }
        if self.bytes == 0 {
            return (0, false);
        }
        if self.bytes > PAYLOAD_CAP as u64 {
            return (self.bytes.div_ceil(4), true);
        }
        match std::str::from_utf8(&self.text) {
            Ok(text) => (
                tiktoken_rs::o200k_base_singleton()
                    .encode_ordinary(text)
                    .len() as u64,
                false,
            ),
            Err(_) => (self.bytes.div_ceil(4), true),
        }
    }
}

struct Record {
    ts: i64,
    kind: &'static str,
    label: String,
    workspace: String,
    outcome: &'static str,
    duration_ms: u64,
    input: Payload,
    output: Payload,
    session_id: Option<String>,
    started_at: Option<i64>,
}
#[derive(Clone, Serialize)]
pub struct ActiveCall {
    pub id: u64,
    pub tool: String,
    pub workspace: String,
    pub started_at: i64,
    pub session_id: String,
}
struct SessionSlot {
    id: String,
    last: Instant,
    active: usize,
}
#[derive(Default)]
struct Live {
    active: BTreeMap<u64, ActiveCall>,
    peak: usize,
    sessions: BTreeMap<String, SessionSlot>,
}
enum Job {
    Record(Record),
    Connection {
        ts: i64,
        state: HealthState,
        paused: bool,
    },
    Probe {
        ts: i64,
        outcome: ProbeOutcome,
        duration_ms: u64,
    },
    Monitor {
        range: i64,
        active_ids: Vec<String>,
        reply: tokio::sync::oneshot::Sender<Result<MonitorSnapshot, String>>,
    },
    Session {
        id: String,
        before: Option<u64>,
        reply: tokio::sync::oneshot::Sender<Result<SessionDetail, String>>,
    },
    Snapshot {
        range: i64,
        reply: tokio::sync::oneshot::Sender<Result<Snapshot, String>>,
    },
}
#[derive(Default)]
pub struct Usage {
    sender: Mutex<Option<SyncSender<Job>>>,
    live: Mutex<Live>,
    next_id: AtomicU64,
    dropped: Arc<AtomicU64>,
}
#[derive(Default, Serialize)]
pub struct Totals {
    pub http_requests: u64,
    pub http_errors: u64,
    pub tool_calls: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub blocked: u64,
    pub timed_out: u64,
    pub cancelled: u64,
    pub incomplete: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub approximate_payloads: u64,
    pub average_ms: u64,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub p99_ms: u64,
}
#[derive(Serialize)]
pub struct Breakdown {
    pub label: String,
    pub calls: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub failed: u64,
    pub average_ms: u64,
}
#[derive(Serialize)]
pub struct Bucket {
    pub start: i64,
    pub http_requests: u64,
    pub tool_calls: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
}
#[derive(Serialize)]
pub struct Recent {
    pub ts: i64,
    pub tool: String,
    pub workspace: String,
    pub outcome: String,
    pub duration_ms: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
}
#[derive(Serialize)]
pub struct Snapshot {
    pub since: i64,
    pub until: i64,
    pub collected_since: i64,
    pub totals: Totals,
    pub tools: Vec<Breakdown>,
    pub workspaces: Vec<Breakdown>,
    pub buckets: Vec<Bucket>,
    pub recent: Vec<Recent>,
    pub active: Vec<ActiveCall>,
    pub active_count: usize,
    pub peak_active: usize,
    pub dropped: u64,
    pub retention_truncated: bool,
}

impl Usage {
    pub fn start(&self, path: PathBuf) -> Result<(), String> {
        let mut slot = self.sender.lock().unwrap();
        if slot.is_some() {
            return Ok(());
        }
        let data_dir = path
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .to_path_buf();
        let db = Connection::open(path).map_err(|e| e.to_string())?;
        db.busy_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
          CREATE TABLE IF NOT EXISTS usage_meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
          CREATE TABLE IF NOT EXISTS usage_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, kind TEXT NOT NULL,
            label TEXT NOT NULL, workspace TEXT NOT NULL, outcome TEXT NOT NULL,
            duration_ms INTEGER NOT NULL, bytes_in INTEGER NOT NULL, bytes_out INTEGER NOT NULL,
            tokens_in INTEGER NOT NULL, tokens_out INTEGER NOT NULL, approximate INTEGER NOT NULL);
          CREATE INDEX IF NOT EXISTS usage_ts ON usage_events(ts);",
        )
        .map_err(|e| e.to_string())?;
        db.execute(
            "INSERT OR IGNORE INTO usage_meta VALUES ('started', ?1)",
            [now()],
        )
        .map_err(|e| e.to_string())?;
        monitor::initialize(&db).map_err(|e| e.to_string())?;
        let (tx, rx) = sync_channel(QUEUE_CAP);
        let dropped = self.dropped.clone();
        std::thread::Builder::new()
            .name("mcp-usage".into())
            .spawn(move || worker(db, rx, dropped, data_dir))
            .map_err(|e| e.to_string())?;
        *slot = Some(tx);
        Ok(())
    }
    pub fn is_enabled(&self) -> bool {
        self.sender.lock().unwrap().is_some()
    }
    fn send(&self, job: Job) -> Result<(), String> {
        let slot = self.sender.lock().unwrap();
        slot.as_ref()
            .ok_or_else(|| "Usage collection is unavailable".to_string())?
            .try_send(job)
            .map_err(|_| "Usage collector is busy or unavailable".into())
    }
    fn record(&self, record: Record) {
        if self.send(Job::Record(record)).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    pub fn http(&self, status: u16, duration_ms: u64) {
        if !self.is_enabled() {
            return;
        }
        // No path, endpoint, header or request body is retained.
        self.record(Record {
            ts: now(),
            kind: "http",
            label: String::new(),
            workspace: String::new(),
            outcome: if status >= 400 { "failed" } else { "success" },
            duration_ms,
            input: Payload::default(),
            output: Payload::default(),
            session_id: None,
            started_at: None,
        });
    }
    pub fn begin(&self, tool: String, workspace: String, input: Payload) -> CallGuard<'_> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut live = self.live.lock().unwrap();
        let current = Instant::now();
        live.sessions.retain(|_, s| {
            s.active > 0 || current.duration_since(s.last) < Duration::from_secs(900)
        });
        let slot = live
            .sessions
            .entry(workspace.clone())
            .or_insert_with(|| SessionSlot {
                id: uuid::Uuid::new_v4().to_string(),
                last: current,
                active: 0,
            });
        slot.active += 1;
        slot.last = current;
        let session_id = slot.id.clone();
        let started_at = now();
        live.active.insert(
            id,
            ActiveCall {
                id,
                tool: tool.clone(),
                workspace: workspace.clone(),
                started_at,
                session_id: session_id.clone(),
            },
        );
        live.peak = live.peak.max(live.active.len());
        CallGuard {
            usage: self,
            id,
            started: Instant::now(),
            tool,
            workspace,
            input: Some(input),
            session_id,
            started_at,
        }
    }
    pub fn observe_connection(&self, state: HealthState, paused: bool) {
        if self.is_enabled()
            && self
                .send(Job::Connection {
                    ts: now(),
                    state,
                    paused,
                })
                .is_err()
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    pub fn observe_probe(&self, outcome: ProbeOutcome, duration_ms: u64) {
        if self.is_enabled()
            && self
                .send(Job::Probe {
                    ts: now(),
                    outcome,
                    duration_ms,
                })
                .is_err()
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    pub async fn monitor_snapshot(&self, hours: u32) -> Result<MonitorSnapshot, String> {
        let range = match hours {
            1 | 24 | 168 | 720 => i64::from(hours) * 3600,
            _ => return Err("Invalid monitor range".into()),
        };
        let active_ids = self
            .live
            .lock()
            .unwrap()
            .active
            .values()
            .map(|a| a.session_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .take(50)
            .collect();
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.send(Job::Monitor {
            range,
            active_ids,
            reply,
        })?;
        let mut result = tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| "Monitor query timed out".to_string())?
            .map_err(|_| "Usage collector stopped".to_string())??;
        let live = self.live.lock().unwrap();
        for a in live.active.values() {
            if let Some(s) = result.sessions.iter_mut().find(|s| s.id == a.session_id) {
                s.active += 1;
                s.started_at = s.started_at.min(a.started_at);
            } else {
                result.sessions.push(SessionSummary {
                    id: a.session_id.clone(),
                    workspace: a.workspace.clone(),
                    started_at: a.started_at,
                    ended_at: a.started_at,
                    calls: 0,
                    unsuccessful: 0,
                    tokens_in: 0,
                    tokens_out: 0,
                    active: 1,
                });
            }
        }
        result.sessions.sort_by_key(|s| (s.active > 0, s.ended_at));
        result.sessions.reverse();
        result.sessions_truncated |= result.sessions.len() > 50;
        result.sessions.truncate(50);
        result.dropped = self.dropped.load(Ordering::Relaxed);
        Ok(result)
    }
    pub async fn session_detail(
        &self,
        id: String,
        before: Option<u64>,
    ) -> Result<SessionDetail, String> {
        if uuid::Uuid::parse_str(&id).is_err() {
            return Err("Invalid activity session".into());
        }
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.send(Job::Session {
            id: id.clone(),
            before,
            reply,
        })?;
        let mut result = tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| "Session query timed out".to_string())?
            .map_err(|_| "Usage collector stopped".to_string())??;
        result.active = self
            .live
            .lock()
            .unwrap()
            .active
            .values()
            .filter(|a| a.session_id == id)
            .take(100)
            .cloned()
            .collect();
        Ok(result)
    }
    pub async fn snapshot(&self, hours: u32) -> Result<Snapshot, String> {
        let range = match hours {
            1 | 24 | 168 | 720 => i64::from(hours) * 3600,
            _ => return Err("Invalid usage range".into()),
        };
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.send(Job::Snapshot { range, reply })?;
        let mut result = tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| "Usage query timed out".to_string())?
            .map_err(|_| "Usage collector stopped".to_string())??;
        let live = self.live.lock().unwrap();
        result.active = live.active.values().take(100).cloned().collect();
        result.active_count = live.active.len();
        result.peak_active = live.peak;
        result.dropped = self.dropped.load(Ordering::Relaxed);
        Ok(result)
    }
}

pub struct CallGuard<'a> {
    usage: &'a Usage,
    id: u64,
    started: Instant,
    tool: String,
    workspace: String,
    input: Option<Payload>,
    session_id: String,
    started_at: i64,
}
impl CallGuard<'_> {
    pub fn finish(mut self, outcome: &'static str, output: Payload) {
        self.complete(outcome, output);
    }
    fn complete(&mut self, outcome: &'static str, output: Payload) {
        if let Some(input) = self.input.take() {
            {
                let mut live = self.usage.live.lock().unwrap();
                live.active.remove(&self.id);
                if let Some(slot) = live.sessions.get_mut(&self.workspace) {
                    if slot.id == self.session_id {
                        slot.active = slot.active.saturating_sub(1);
                        slot.last = Instant::now();
                    }
                }
            }
            self.usage.record(Record {
                ts: now(),
                kind: "tool",
                label: std::mem::take(&mut self.tool),
                workspace: std::mem::take(&mut self.workspace),
                outcome,
                duration_ms: elapsed(self.started),
                input,
                output,
                session_id: Some(std::mem::take(&mut self.session_id)),
                started_at: Some(self.started_at),
            });
        }
    }
}
impl Drop for CallGuard<'_> {
    fn drop(&mut self) {
        self.complete("cancelled", Payload::default());
    }
}

fn insert(db: &Connection, r: Record) -> rusqlite::Result<()> {
    let (tin, ai) = r.input.tokens();
    let (tout, ao) = r.output.tokens();
    db.execute("INSERT INTO usage_events(ts,kind,label,workspace,outcome,duration_ms,bytes_in,bytes_out,tokens_in,tokens_out,approximate,session_id,started_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        params![r.ts,r.kind,r.label,r.workspace,r.outcome,r.duration_ms,r.input.bytes,r.output.bytes,tin,tout,u64::from(ai)+u64::from(ao),r.session_id,r.started_at])?;
    Ok(())
}
fn prune(db: &Connection) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM usage_events WHERE ts < ?1",
        [now() - RETENTION_SECS],
    )?;
    monitor::prune(db, now() - RETENTION_SECS)?;
    let deleted = db.execute("DELETE FROM usage_events WHERE id <= (SELECT id FROM usage_events ORDER BY id DESC LIMIT 1 OFFSET ?1)", [ROW_CAP])?;
    if deleted > 0 {
        db.execute(
            "INSERT OR REPLACE INTO usage_meta VALUES ('capped', ?1)",
            [now()],
        )?;
    }
    Ok(())
}
fn worker(mut db: Connection, rx: Receiver<Job>, dropped: Arc<AtomicU64>, data_dir: PathBuf) {
    let run_id = uuid::Uuid::new_v4().to_string();
    let mut sampler = resources::Sampler::new(data_dir);
    let mut next_sample = Instant::now();
    // Monotonic schedule: idle windows and wall-clock rollback must not
    // prevent retention cleanup. Failed pruning retries on the next interval.
    let mut next_prune = Instant::now();
    let mut pending = None;
    loop {
        if Instant::now() >= next_sample {
            if monitor::resource(&db, &sampler.sample()).is_err() {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
            next_sample = Instant::now() + Duration::from_secs(15);
        }
        if Instant::now() >= next_prune {
            if prune(&db).is_err() {
                eprintln!("Usage retention cleanup failed; will retry");
            }
            next_prune = Instant::now() + Duration::from_secs(60);
        }
        let job = match pending.take() {
            Some(job) => job,
            None => match rx.recv_timeout(next_sample.min(next_prune).saturating_duration_since(Instant::now())) {
                Ok(job) => job,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            },
        };
        match job {
            Job::Record(first) => {
                let mut batch = vec![first];
                while batch.len() < 32 {
                    match rx.try_recv() {
                        Ok(Job::Record(r)) => batch.push(r),
                        Ok(job) => {
                            pending = Some(job);
                            break;
                        }
                        Err(_) => break,
                    }
                }
                let count = batch.len() as u64;
                let result = (|| -> rusqlite::Result<()> {
                    let tx = db.transaction()?;
                    for record in batch {
                        insert(&tx, record)?;
                    }
                    tx.commit()
                })();
                if result.is_err() {
                    dropped.fetch_add(count, Ordering::Relaxed);
                }
            }
            Job::Connection { ts, state, paused } => {
                if monitor::connection(&db, ts, &run_id, state, paused).is_err() {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
            Job::Probe {
                ts,
                outcome,
                duration_ms,
            } => {
                if monitor::probe(&db, ts, outcome, duration_ms).is_err() {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
            Job::Monitor {
                range,
                active_ids,
                reply,
            } => {
                if !reply.is_closed() {
                    let _ = reply.send(monitor::query(&db, range, &active_ids).map_err(|e| e.to_string()));
                }
            }
            Job::Session { id, before, reply } => {
                if !reply.is_closed() {
                    let _ = reply.send(monitor::session_detail(&db, id, before).map_err(|e| e.to_string()));
                }
            }
            Job::Snapshot { range, reply } => {
                if !reply.is_closed() {
                    let _ = reply.send(query(&db, range).map_err(|e| e.to_string()));
                }
            }
        }
    }
}
fn query(db: &Connection, range: i64) -> rusqlite::Result<Snapshot> {
    let until = now();
    let since = until - range;
    let collected_since = db.query_row(
        "SELECT value FROM usage_meta WHERE key='started'",
        [],
        |r| r.get(0),
    )?;
    let retention_truncated = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM usage_meta WHERE key='capped' AND value >= ?1)",
        [since],
        |r| r.get(0),
    )?;
    let mut totals = db.query_row("SELECT
        count(CASE WHEN kind='http' THEN 1 END), count(CASE WHEN kind='http' AND outcome='failed' THEN 1 END),
        count(CASE WHEN kind='tool' THEN 1 END), count(CASE WHEN kind='tool' AND outcome='success' THEN 1 END),
        count(CASE WHEN kind='tool' AND outcome='failed' THEN 1 END), count(CASE WHEN outcome='blocked' THEN 1 END),
        count(CASE WHEN outcome='timeout' THEN 1 END), count(CASE WHEN outcome='cancelled' THEN 1 END),
        count(CASE WHEN outcome='incomplete' THEN 1 END), coalesce(sum(tokens_in),0), coalesce(sum(tokens_out),0),
        coalesce(sum(bytes_in),0), coalesce(sum(bytes_out),0), coalesce(sum(approximate),0),
        CAST(coalesce(avg(CASE WHEN kind='tool' THEN duration_ms END),0) AS INTEGER)
        FROM usage_events WHERE ts>=?1 AND ts<=?2", params![since,until], |r| Ok(Totals {
        http_requests:r.get(0)?,http_errors:r.get(1)?,tool_calls:r.get(2)?,succeeded:r.get(3)?,failed:r.get(4)?,
        blocked:r.get(5)?,timed_out:r.get(6)?,cancelled:r.get(7)?,incomplete:r.get(8)?,tokens_in:r.get(9)?,tokens_out:r.get(10)?,
        bytes_in:r.get(11)?,bytes_out:r.get(12)?,approximate_payloads:r.get(13)?,average_ms:r.get(14)?,..Totals::default()
    }))?;
    if totals.tool_calls > 0 {
        let mut stmt = db.prepare("SELECT duration_ms FROM usage_events WHERE kind='tool' AND ts>=?1 AND ts<=?2 ORDER BY duration_ms")?;
        let mut rows = stmt.query(params![since, until])?;
        let targets = [50, 95, 99].map(|p| (totals.tool_calls * p).div_ceil(100) - 1);
        let mut values = [0; 3];
        let mut i = 0;
        while let Some(row) = rows.next()? {
            for j in 0..3 {
                if i == targets[j] {
                    values[j] = row.get(0)?;
                }
            }
            if i >= targets[2] {
                break;
            }
            i += 1;
        }
        [totals.p50_ms, totals.p95_ms, totals.p99_ms] = values;
    }
    let breakdown = |column: &str| -> rusqlite::Result<Vec<Breakdown>> {
        let sql = format!("SELECT {column},count(*),sum(tokens_in),sum(tokens_out),count(CASE WHEN outcome NOT IN ('success','incomplete') THEN 1 END),CAST(avg(duration_ms) AS INTEGER) FROM usage_events WHERE kind='tool' AND ts>=?1 AND ts<=?2 GROUP BY {column} ORDER BY count(*) DESC,{column} LIMIT 20");
        let mut stmt = db.prepare(&sql)?;
        let rows = stmt.query_map(params![since, until], |r| {
            Ok(Breakdown {
                label: r.get(0)?,
                calls: r.get(1)?,
                tokens_in: r.get(2)?,
                tokens_out: r.get(3)?,
                failed: r.get(4)?,
                average_ms: r.get(5)?,
            })
        })?;
        rows.collect()
    };
    let width = range / 24;
    let mut buckets: Vec<Bucket> = (0..24)
        .map(|i| Bucket {
            start: since + i * width,
            http_requests: 0,
            tool_calls: 0,
            tokens_in: 0,
            tokens_out: 0,
        })
        .collect();
    let mut stmt = db.prepare("SELECT min((ts-?1)/?3,23),count(CASE WHEN kind='http' THEN 1 END),count(CASE WHEN kind='tool' THEN 1 END),sum(tokens_in),sum(tokens_out) FROM usage_events WHERE ts>=?1 AND ts<=?2 GROUP BY 1")?;
    let mut rows = stmt.query(params![since, until, width])?;
    while let Some(r) = rows.next()? {
        let i: usize = r.get(0)?;
        if let Some(b) = buckets.get_mut(i) {
            b.http_requests = r.get(1)?;
            b.tool_calls = r.get(2)?;
            b.tokens_in = r.get(3)?;
            b.tokens_out = r.get(4)?;
        }
    }
    let mut stmt = db.prepare("SELECT ts,label,workspace,outcome,duration_ms,tokens_in,tokens_out FROM usage_events WHERE kind='tool' AND ts>=?1 AND ts<=?2 ORDER BY ts DESC,id DESC LIMIT 30")?;
    let recent = stmt
        .query_map(params![since, until], |r| {
            Ok(Recent {
                ts: r.get(0)?,
                tool: r.get(1)?,
                workspace: r.get(2)?,
                outcome: r.get(3)?,
                duration_ms: r.get(4)?,
                tokens_in: r.get(5)?,
                tokens_out: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Snapshot {
        since,
        until,
        collected_since,
        totals,
        tools: breakdown("label")?,
        workspaces: breakdown("workspace")?,
        buckets,
        recent,
        active: vec![],
        active_count: 0,
        peak_active: 0,
        dropped: 0,
        retention_truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_sessions_group_concurrent_calls_and_split_after_idle() {
        let usage = Usage::default();
        let first = usage.begin("read_file".into(), "a".into(), Payload::default());
        let second = usage.begin("run_command".into(), "a".into(), Payload::default());
        let other = usage.begin("read_file".into(), "b".into(), Payload::default());
        assert_eq!(first.session_id, second.session_id);
        assert_ne!(first.session_id, other.session_id);
        let old = first.session_id.clone();
        drop(first);
        drop(second);
        drop(other);
        usage
            .live
            .lock()
            .unwrap()
            .sessions
            .get_mut("a")
            .unwrap()
            .last = Instant::now() - Duration::from_secs(901);
        let next = usage.begin("read_file".into(), "a".into(), Payload::default());
        assert_ne!(next.session_id, old);
    }
    #[test]
    fn payload_counts_and_caps() {
        let p = Payload::measure(&serde_json::json!({"text":"hello world"}));
        assert_eq!(p.bytes, 22);
        assert!(!p.tokens().1);
        let p = Payload::measure(&"x".repeat(PAYLOAD_CAP + 1));
        assert!(p.text.is_empty());
        assert!(p.tokens().1);
    }
    #[tokio::test]
    async fn separates_http_and_tools_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.db");
        let usage = Usage::default();
        usage.start(path.clone()).unwrap();
        usage.http(200, 3);
        usage.http(404, 4);
        usage
            .begin(
                "read_file".into(),
                "ws".into(),
                Payload::measure(&"secret input"),
            )
            .finish("success", Payload::measure(&"secret output"));
        {
            let _call = usage.begin("run_command".into(), "".into(), Payload::default());
        }
        let s = usage.snapshot(24).await.unwrap();
        assert_eq!(s.totals.http_requests, 2);
        assert_eq!(s.totals.http_errors, 1);
        assert_eq!(s.totals.tool_calls, 2);
        assert_eq!(s.totals.succeeded, 1);
        assert_eq!(s.totals.cancelled, 1);
        assert!(s.totals.tokens_in > 0);
        assert!(s.active.is_empty());
        assert_eq!(s.peak_active, 1);
        assert_eq!(s.buckets.iter().map(|b| b.tool_calls).sum::<u64>(), 2);
        let encoded = serde_json::to_string(&s).unwrap();
        assert!(!encoded.contains("secret"));
        let reopened = Usage::default();
        reopened.start(path).unwrap();
        assert_eq!(reopened.snapshot(24).await.unwrap().totals.tool_calls, 2);
        assert!(reopened.snapshot(2).await.is_err());
    }
}
