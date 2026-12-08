//! Durable, redacted operational history; all writes/queries run on the usage worker.
use crate::{now, resources::ResourceSample, ActiveCall};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

const HEALTH_GAP: i64 = 45;
const SAMPLE_CAP: i64 = 200_000;

#[derive(Clone, Copy)]
pub enum HealthState {
    Stopped,
    StartingServer,
    StartingTunnel,
    NeedsLogin,
    NeedsFunnelPermission,
    NeedsHttpsSetup,
    Verifying,
    Online,
    Degraded,
    Stopping,
    Error,
}
impl HealthState {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::StartingServer => "starting_server",
            Self::StartingTunnel => "starting_tunnel",
            Self::NeedsLogin => "needs_login",
            Self::NeedsFunnelPermission => "needs_funnel_permission",
            Self::NeedsHttpsSetup => "needs_https_setup",
            Self::Verifying => "verifying",
            Self::Online => "online",
            Self::Degraded => "degraded",
            Self::Stopping => "stopping",
            Self::Error => "error",
        }
    }
}
#[derive(Clone, Copy)]
pub enum ProbeOutcome {
    Ok,
    Timeout,
    Network,
    HttpError,
    InvalidMarker,
    InvalidEndpoint,
}
impl ProbeOutcome {
    fn tag(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Timeout => "timeout",
            Self::Network => "network",
            Self::HttpError => "http_error",
            Self::InvalidMarker => "invalid_marker",
            Self::InvalidEndpoint => "invalid_endpoint",
        }
    }
}

pub(crate) fn initialize(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS resource_history(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, sample TEXT NOT NULL);
      CREATE INDEX IF NOT EXISTS resource_ts ON resource_history(ts);
      CREATE TABLE IF NOT EXISTS connection_history(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, run_id TEXT NOT NULL, state TEXT NOT NULL, paused INTEGER NOT NULL, transition INTEGER NOT NULL);
      CREATE INDEX IF NOT EXISTS connection_ts ON connection_history(ts);
      CREATE INDEX IF NOT EXISTS connection_run ON connection_history(run_id,id);
      CREATE TABLE IF NOT EXISTS probe_history(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, outcome TEXT NOT NULL, duration_ms INTEGER NOT NULL);
      CREATE INDEX IF NOT EXISTS probe_ts ON probe_history(ts);")?;
    // Add columns without rebuilding or dropping old analytics.
    let mut stmt = db.prepare("PRAGMA table_info(usage_events)")?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    if !cols.iter().any(|c| c == "session_id") {
        db.execute_batch("ALTER TABLE usage_events ADD COLUMN session_id TEXT;")?;
    }
    if !cols.iter().any(|c| c == "started_at") {
        db.execute_batch("ALTER TABLE usage_events ADD COLUMN started_at INTEGER;")?;
    }
    db.execute_batch("CREATE INDEX IF NOT EXISTS usage_session_id ON usage_events(session_id,id) WHERE session_id IS NOT NULL;")?;
    Ok(())
}
pub(crate) fn prune(db: &Connection, cutoff: i64) -> rusqlite::Result<()> {
    for table in ["resource_history", "connection_history", "probe_history"] {
        db.execute(&format!("DELETE FROM {table} WHERE ts < ?1"), [cutoff])?;
        db.execute(&format!("DELETE FROM {table} WHERE id <= (SELECT id FROM {table} ORDER BY id DESC LIMIT 1 OFFSET ?1)"),[SAMPLE_CAP])?;
    }
    Ok(())
}
pub(crate) fn resource(db: &Connection, s: &ResourceSample) -> rusqlite::Result<()> {
    let encoded = serde_json::to_string(s)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    db.execute(
        "INSERT INTO resource_history(ts,sample) VALUES (?1,?2)",
        params![s.ts, encoded],
    )?;
    Ok(())
}
pub(crate) fn connection(
    db: &Connection,
    ts: i64,
    run: &str,
    state: HealthState,
    paused: bool,
) -> rusqlite::Result<()> {
    let prev = db
        .query_row(
            "SELECT state,paused FROM connection_history WHERE run_id=?1 ORDER BY id DESC LIMIT 1",
            [run],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?;
    let transition = prev
        .as_ref()
        .is_none_or(|(s, p)| s != state.tag() || *p != paused);
    db.execute(
        "INSERT INTO connection_history(ts,run_id,state,paused,transition) VALUES (?1,?2,?3,?4,?5)",
        params![ts, run, state.tag(), paused, transition],
    )?;
    Ok(())
}
pub(crate) fn probe(
    db: &Connection,
    ts: i64,
    outcome: ProbeOutcome,
    duration_ms: u64,
) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO probe_history(ts,outcome,duration_ms) VALUES (?1,?2,?3)",
        params![ts, outcome.tag(), duration_ms],
    )?;
    Ok(())
}
#[derive(Serialize)]
pub struct HealthEvent {
    pub ts: i64,
    pub state: String,
    pub paused: bool,
}
#[derive(Serialize)]
pub struct ProbeEvent {
    pub ts: i64,
    pub outcome: String,
    pub duration_ms: u64,
}
#[derive(Serialize)]
pub struct HealthBucket {
    pub start: i64,
    pub online: u64,
    pub observed: u64,
    pub probes: u64,
    pub successful: u64,
    pub average_probe_ms: Option<u64>,
}
#[derive(Serialize)]
pub struct HealthHistory {
    pub observed_seconds: u64,
    pub online_seconds: u64,
    pub paused_seconds: u64,
    pub unknown_seconds: u64,
    pub probes: u64,
    pub successful_probes: u64,
    pub average_probe_ms: Option<u64>,
    pub state_changes: u64,
    pub latest_state: Option<HealthEvent>,
    pub latest_probe: Option<ProbeEvent>,
    pub transitions: Vec<HealthEvent>,
    pub recent_probes: Vec<ProbeEvent>,
    pub buckets: Vec<HealthBucket>,
}
#[derive(Serialize)]
pub struct SessionSummary {
    pub id: String,
    pub workspace: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub calls: u64,
    pub unsuccessful: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub active: usize,
}
#[derive(Serialize)]
pub struct SessionEvent {
    pub id: u64,
    pub tool: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub duration_ms: u64,
    pub outcome: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
}
#[derive(Serialize)]
pub struct SessionDetail {
    pub id: String,
    pub events: Vec<SessionEvent>,
    pub active: Vec<ActiveCall>,
    pub next_before: Option<u64>,
}
#[derive(Serialize)]
pub struct MonitorSnapshot {
    pub since: i64,
    pub until: i64,
    pub resources: Vec<serde_json::Value>,
    pub latest_resource: Option<serde_json::Value>,
    pub health: HealthHistory,
    pub sessions: Vec<SessionSummary>,
    pub sessions_truncated: bool,
    pub dropped: u64,
}
const SESSION_SUMMARY_SQL: &str = "WITH candidates AS (
        SELECT session_id, max(ts) AS ended_at, max(id) AS last_id, 0 AS priority
        FROM usage_events WHERE session_id IS NOT NULL AND ts BETWEEN ?1 AND ?2 GROUP BY session_id
        UNION ALL
        SELECT e.session_id,max(e.ts),max(e.id),1 FROM json_each(?3) a
        JOIN usage_events e ON e.session_id=a.value WHERE e.ts<=?2 GROUP BY e.session_id
    ), chosen AS (
        SELECT session_id,max(priority) AS priority FROM candidates GROUP BY session_id
        ORDER BY max(priority) DESC,max(ended_at) DESC,max(last_id) DESC LIMIT 51
    )
    SELECT e.session_id,e.workspace,min(e.started_at),max(e.ts),count(*),
        count(CASE WHEN e.outcome NOT IN ('success','incomplete') THEN 1 END),sum(e.tokens_in),sum(e.tokens_out)
    FROM chosen c JOIN usage_events e ON e.session_id=c.session_id WHERE e.ts<=?2
    GROUP BY e.session_id,e.workspace ORDER BY max(c.priority) DESC,max(e.ts) DESC,max(e.id) DESC LIMIT 51";

pub(crate) fn query(
    db: &Connection,
    range: i64,
    active_ids: &[String],
) -> rusqlite::Result<MonitorSnapshot> {
    let until = now();
    let since = until - range;
    let width = (range / 60).max(1);
    let parse = |s: String| {
        serde_json::from_str::<serde_json::Value>(&s).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })
    };
    let mut stmt=db.prepare("SELECT sample FROM resource_history WHERE id IN (SELECT max(id) FROM resource_history WHERE ts BETWEEN ?1 AND ?2 GROUP BY min((ts-?1)/?3,59)) ORDER BY ts,id")?;
    let resources = stmt
        .query_map(params![since, until, width], |r| parse(r.get(0)?))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let latest_resource = db
        .query_row(
            "SELECT sample FROM resource_history ORDER BY ts DESC,id DESC LIMIT 1",
            [],
            |r| parse(r.get(0)?),
        )
        .optional()?;
    let mut health = health_query(db, since, until)?;
    health.unknown_seconds = (range as u64).saturating_sub(health.observed_seconds);
    let active = serde_json::to_string(active_ids)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    // Select the bounded recent groups first; aggregate full retained totals only
    // for those groups, not every historical session in the selected range.
    let mut stmt=db.prepare(SESSION_SUMMARY_SQL)?;
    let mut sessions = stmt
        .query_map(params![since, until, active], |r| {
            Ok(SessionSummary {
                id: r.get(0)?,
                workspace: r.get(1)?,
                started_at: r.get(2)?,
                ended_at: r.get(3)?,
                calls: r.get(4)?,
                unsuccessful: r.get(5)?,
                tokens_in: r.get(6)?,
                tokens_out: r.get(7)?,
                active: 0,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let sessions_truncated = sessions.len() > 50;
    sessions.truncate(50);
    Ok(MonitorSnapshot {
        since,
        until,
        resources,
        latest_resource,
        health,
        sessions,
        sessions_truncated,
        dropped: 0,
    })
}
fn health_query(db: &Connection, since: i64, until: i64) -> rusqlite::Result<HealthHistory> {
    let width = ((until - since) / 24).max(1);
    let mut buckets: Vec<HealthBucket> = (0..24)
        .map(|i| HealthBucket {
            start: since + i * width,
            online: 0,
            observed: 0,
            probes: 0,
            successful: 0,
            average_probe_ms: None,
        })
        .collect();
    // The last sample before the window is eligible only if the next sample
    // confirms a short same-process interval. Gaps/suspend/restart stay unknown.
    let mut stmt=db.prepare("SELECT ts,run_id,state,paused FROM connection_history WHERE ts BETWEEN ?1 AND ?2 ORDER BY ts,id")?;
    let mut rows = stmt.query(params![since - HEALTH_GAP, until])?;
    let mut prev: Option<(i64, String, String, bool)> = None;
    let (mut observed, mut online, mut paused_seconds) = (0u64, 0u64, 0u64);
    while let Some(r) = rows.next()? {
        let curr = (
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, bool>(3)?,
        );
        if let Some((ts, run, state, paused)) = prev.take() {
            if run == curr.1 && curr.0 - ts <= HEALTH_GAP && curr.0 >= ts {
                let start = ts.max(since);
                let end = curr.0.min(until);
                if end > start {
                    let delta = (end - start) as u64;
                    observed += delta;
                    if state == "online" {
                        online += delta;
                        if paused {
                            paused_seconds += delta;
                        }
                    }
                    let mut cursor = start;
                    while cursor < end {
                        let i = (((cursor - since) / width) as usize).min(23);
                        let boundary = if i == 23 {
                            until
                        } else {
                            since + (i as i64 + 1) * width
                        };
                        let next = end.min(boundary);
                        let d = (next - cursor) as u64;
                        buckets[i].observed += d;
                        if state == "online" {
                            buckets[i].online += d;
                        }
                        cursor = next;
                    }
                }
            }
        }
        prev = Some(curr);
    }
    let (probes,successful_probes,average_probe_ms)=db.query_row("SELECT count(*),count(CASE WHEN outcome='ok' THEN 1 END),CAST(avg(CASE WHEN outcome='ok' THEN duration_ms END) AS INTEGER) FROM probe_history WHERE ts BETWEEN ?1 AND ?2",params![since,until],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    let mut stmt=db.prepare("SELECT min((ts-?1)/?3,23),count(*),count(CASE WHEN outcome='ok' THEN 1 END),CAST(avg(CASE WHEN outcome='ok' THEN duration_ms END) AS INTEGER) FROM probe_history WHERE ts BETWEEN ?1 AND ?2 GROUP BY 1")?;
    let mut rows = stmt.query(params![since, until, width])?;
    while let Some(r) = rows.next()? {
        let i: usize = r.get(0)?;
        buckets[i].probes = r.get(1)?;
        buckets[i].successful = r.get(2)?;
        buckets[i].average_probe_ms = r.get(3)?;
    }
    let read_state = |r: &rusqlite::Row<'_>| {
        Ok(HealthEvent {
            ts: r.get(0)?,
            state: r.get(1)?,
            paused: r.get(2)?,
        })
    };
    let latest_state = db
        .query_row(
            "SELECT ts,state,paused FROM connection_history ORDER BY ts DESC,id DESC LIMIT 1",
            [],
            read_state,
        )
        .optional()?;
    let latest_probe = db
        .query_row(
            "SELECT ts,outcome,duration_ms FROM probe_history ORDER BY ts DESC,id DESC LIMIT 1",
            [],
            |r| {
                Ok(ProbeEvent {
                    ts: r.get(0)?,
                    outcome: r.get(1)?,
                    duration_ms: r.get(2)?,
                })
            },
        )
        .optional()?;
    let state_changes = db.query_row(
        "SELECT count(*) FROM connection_history WHERE transition=1 AND ts BETWEEN ?1 AND ?2",
        params![since, until],
        |r| r.get(0),
    )?;
    let mut stmt=db.prepare("SELECT ts,state,paused FROM connection_history WHERE transition=1 AND ts BETWEEN ?1 AND ?2 ORDER BY ts DESC,id DESC LIMIT 40")?;
    let transitions = stmt
        .query_map(params![since, until], read_state)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut stmt=db.prepare("SELECT ts,outcome,duration_ms FROM probe_history WHERE ts BETWEEN ?1 AND ?2 ORDER BY ts DESC,id DESC LIMIT 30")?;
    let recent_probes = stmt
        .query_map(params![since, until], |r| {
            Ok(ProbeEvent {
                ts: r.get(0)?,
                outcome: r.get(1)?,
                duration_ms: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(HealthHistory {
        observed_seconds: observed,
        online_seconds: online,
        paused_seconds,
        unknown_seconds: 0,
        probes,
        successful_probes,
        average_probe_ms,
        state_changes,
        latest_state,
        latest_probe,
        transitions,
        recent_probes,
        buckets,
    })
}
pub(crate) fn session_detail(
    db: &Connection,
    id: String,
    before: Option<u64>,
) -> rusqlite::Result<SessionDetail> {
    let before = before.unwrap_or(i64::MAX as u64).min(i64::MAX as u64);
    let mut stmt=db.prepare("SELECT id,label,started_at,ts,duration_ms,outcome,tokens_in,tokens_out FROM usage_events WHERE session_id=?1 AND id<?2 ORDER BY id DESC LIMIT 51")?;
    let mut events = stmt
        .query_map(params![id, before], |r| {
            Ok(SessionEvent {
                id: r.get(0)?,
                tool: r.get(1)?,
                started_at: r.get(2)?,
                ended_at: r.get(3)?,
                duration_ms: r.get(4)?,
                outcome: r.get(5)?,
                tokens_in: r.get(6)?,
                tokens_out: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = events.len() > 50;
    events.truncate(50);
    let next_before = if more {
        events.last().map(|e| e.id)
    } else {
        None
    };
    Ok(SessionDetail {
        id,
        events,
        active: vec![],
        next_before,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrated_history_and_active_sessions_keep_retained_totals() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE usage_events(id INTEGER PRIMARY KEY,ts INTEGER NOT NULL,kind TEXT NOT NULL,label TEXT NOT NULL,workspace TEXT NOT NULL,outcome TEXT NOT NULL,duration_ms INTEGER NOT NULL,tokens_in INTEGER NOT NULL,tokens_out INTEGER NOT NULL);
          INSERT INTO usage_events VALUES (1,100,'tool','old','ws','success',1,3,4);").unwrap();
        initialize(&db).unwrap();
        initialize(&db).unwrap();
        let t = now();
        db.execute("INSERT INTO usage_events VALUES(2,?1,'tool','read_file','ws','success',100,10,20,'session',?2)",params![t-7200,t-7201]).unwrap();
        db.execute("INSERT INTO usage_events VALUES(3,?1,'tool','write_file','ws','blocked',50,1,2,'other',?2)",params![t-60,t-61]).unwrap();
        let snapshot = query(&db, 3600, &["session".to_string()]).unwrap();
        assert_eq!(snapshot.sessions.len(), 2);
        assert_eq!(snapshot.sessions[0].id, "session");
        assert_eq!(snapshot.sessions[0].tokens_out, 20);
        assert_eq!(
            session_detail(&db, "session".into(), None)
                .unwrap()
                .events
                .len(),
            1
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM usage_events WHERE session_id IS NULL",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
    #[test]
    fn gaps_and_restart_are_unknown() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE usage_events(id INTEGER PRIMARY KEY);")
            .unwrap();
        initialize(&db).unwrap();
        connection(&db, 100, "a", HealthState::Online, false).unwrap();
        connection(&db, 115, "a", HealthState::Online, true).unwrap();
        connection(&db, 130, "a", HealthState::Degraded, false).unwrap();
        connection(&db, 200, "a", HealthState::Online, false).unwrap();
        connection(&db, 215, "b", HealthState::Online, false).unwrap();
        connection(&db, 230, "b", HealthState::Online, false).unwrap();
        let s = health_query(&db, 90, 240).unwrap();
        assert_eq!(s.observed_seconds, 45);
        assert_eq!(s.online_seconds, 45);
        assert_eq!(s.paused_seconds, 15);
        assert_eq!(s.buckets.iter().map(|b| b.observed).sum::<u64>(), 45);
        assert_eq!(s.state_changes, 5);
    }
}
