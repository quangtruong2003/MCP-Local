//! Append-only audit log: recording events and listing recent entries.

use crate::db::Database;
use crate::error::CoreError;
use crate::models::AuditEvent;

/// Inserts an audit event. `detail` is stored as a JSON string; `id` is
/// assigned by the database and ignored on input.
pub fn record(db: &Database, ev: &AuditEvent) -> Result<(), CoreError> {
    let id = db.with_conn(|c| {
        c.execute(
            "INSERT INTO audit_events (ts, source, tool, workspace_id, op, decision, error_code, path, detail)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            rusqlite::params![
                ev.ts,
                ev.source,
                ev.tool,
                ev.workspace_id,
                ev.op,
                ev.decision,
                ev.error_code,
                ev.path,
                ev.detail.as_ref().map(|d| d.to_string()),
            ],
        )?;
        Ok(c.last_insert_rowid())
    })?;
    let mut persisted = ev.clone();
    persisted.id = id;
    db.notify_audit_listener(&persisted);
    Ok(())
}

/// Convenience wrapper that fills `ts` with the current UTC RFC 3339 time.
#[allow(clippy::too_many_arguments)]
pub fn record_simple(
    db: &Database,
    source: &str,
    tool: Option<&str>,
    workspace_id: Option<&str>,
    op: &str,
    decision: &str,
    error_code: Option<&str>,
    path: Option<&str>,
    detail: Option<serde_json::Value>,
) -> Result<(), CoreError> {
    record(
        db,
        &AuditEvent {
            id: 0,
            ts: now_iso(),
            source: source.into(),
            tool: tool.map(Into::into),
            workspace_id: workspace_id.map(Into::into),
            op: op.into(),
            decision: decision.into(),
            error_code: error_code.map(Into::into),
            path: path.map(Into::into),
            detail,
        },
    )
}

/// Returns the most recent audit events, newest first.
pub fn list_recent(db: &Database, limit: u32) -> Result<Vec<AuditEvent>, CoreError> {
    db.with_conn(|c| {
        let mut stmt = c.prepare("SELECT * FROM audit_events ORDER BY id DESC LIMIT ?1")?;
        let rows = stmt.query_map([limit], row_to_event)?;
        rows.collect()
    })
}

fn row_to_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<AuditEvent> {
    Ok(AuditEvent {
        id: row.get("id")?,
        ts: row.get("ts")?,
        source: row.get("source")?,
        tool: row.get("tool")?,
        workspace_id: row.get("workspace_id")?,
        op: row.get("op")?,
        decision: row.get("decision")?,
        error_code: row.get("error_code")?,
        path: row.get("path")?,
        detail: row
            .get::<_, Option<String>>("detail")?
            .and_then(|s| serde_json::from_str(&s).ok()),
    })
}

#[derive(Debug, serde::Serialize)]
pub struct AuditPage {
    pub events: Vec<AuditEvent>,
    pub upper_id: i64,
    pub next_before: Option<i64>,
}

/// Stable keyset pagination over the append-only log. A new search captures
/// its upper ID; later pages cannot drift when concurrent tools append rows.
pub fn history_page(
    db: &Database,
    upper_id: Option<i64>,
    before: Option<i64>,
    decision: Option<&str>,
    query: &str,
) -> Result<AuditPage, CoreError> {
    use crate::error::ErrorCode;
    use rusqlite::types::Value;
    const PAGE_SIZE: usize = 50;
    if query.len() > 1024
        || query.split_whitespace().count() > 8
        || upper_id.is_some_and(|id| id < 0)
        || before.is_some_and(|id| id <= 0)
        || decision.is_some_and(|d| !matches!(d, "allow" | "deny" | "error"))
    {
        return Err(CoreError::new(
            ErrorCode::InvalidArgument,
            "Invalid history filter or cursor",
        ));
    }
    db.with_history_conn(|c| {
        let upper=match upper_id {Some(id)=>id,None=>c.query_row("SELECT coalesce(max(id),0) FROM audit_events",[],|r|r.get(0))?};
        let mut sql=String::from("SELECT a.* FROM audit_events a LEFT JOIN workspaces w ON w.id=a.workspace_id WHERE a.id<=?");
        // Give the planner one tight rowid upper bound, rather than two
        // inequalities which can cause a scan from the snapshot's newest ID.
        let bound=before.map_or(upper,|id|upper.min(id-1));
        let mut params=vec![Value::Integer(bound)];
        if let Some(d)=decision {sql.push_str(" AND a.decision=?");params.push(Value::Text(d.into()));}
        // Only searchable metadata, not detail JSON. Literal substring search;
        // % and _ are not wildcard operators. SQLite lower() is ASCII-only.
        for term in query.split_whitespace() {
            sql.push_str(" AND instr(lower(a.op||' '||replace(a.op,'_',' ')||' '||coalesce(a.tool,'')||' '||coalesce(a.path,'')||' '||coalesce(a.error_code,'')||' '||a.source||' '||CASE a.source WHEN 'mcp' THEN 'ChatGPT' WHEN 'ui' THEN 'App' ELSE '' END||' '||a.decision||' '||coalesce(w.name,'')||' '||coalesce(a.workspace_id,'')),?)>0");
            params.push(Value::Text(term.to_ascii_lowercase()));
        }
        sql.push_str(" ORDER BY a.id DESC LIMIT 51");
        let mut stmt=c.prepare(&sql)?;
        let mut events=stmt.query_map(rusqlite::params_from_iter(params),row_to_event)?.collect::<rusqlite::Result<Vec<_>>>()?;
        let more=events.len()>PAGE_SIZE;
        events.truncate(PAGE_SIZE);
        let next_before=if more {events.last().map(|e|e.id)} else {None};
        Ok(AuditPage{events,upper_id:upper,next_before})
    })
}

fn now_iso() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn setup() -> (Database, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("t.db")).unwrap();
        (db, dir)
    }

    #[test]
    fn history_reader_does_not_hold_writer_mutex() {
        let (db, _d) = setup();
        record_simple(
            &db,
            "mcp",
            None,
            None,
            "read_file",
            "allow",
            None,
            None,
            None,
        )
        .unwrap();
        db.with_history_conn(|c| {
            let tx = c.unchecked_transaction()?;
            let first: i64 = tx.query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))?;
            assert_eq!(first, 1);
            // The WAL writer can commit while this independent snapshot is open.
            record_simple(
                &db,
                "mcp",
                None,
                None,
                "read_file",
                "allow",
                None,
                None,
                None,
            )
            .unwrap();
            let count: i64 = tx.query_row("SELECT count(*) FROM audit_events", [], |r| r.get(0))?;
            assert_eq!(count, 1);
            assert!(tx.execute("DELETE FROM workspaces", []).is_err());
            Ok(())
        })
        .unwrap();
        assert_eq!(
            history_page(&db, None, None, None, "")
                .unwrap()
                .events
                .len(),
            2
        );
    }

    #[test]
    fn history_paginates_without_duplicates_during_concurrent_appends() {
        let (db, _d) = setup();
        for i in 0..125 {
            record_simple(
                &db,
                "mcp",
                None,
                None,
                "read_file",
                if i % 2 == 0 { "allow" } else { "deny" },
                None,
                Some("src/test.rs"),
                None,
            )
            .unwrap();
        }
        let first = history_page(&db, None, None, None, "").unwrap();
        assert_eq!(first.events.len(), 50);
        assert_eq!(first.upper_id, 125);
        for _ in 0..7 {
            record_simple(
                &db,
                "mcp",
                None,
                None,
                "read_file",
                "allow",
                None,
                None,
                None,
            )
            .unwrap();
        }
        let second = history_page(&db, Some(first.upper_id), first.next_before, None, "").unwrap();
        let third = history_page(&db, Some(first.upper_id), second.next_before, None, "").unwrap();
        assert_eq!(third.events.len(), 25);
        assert_eq!(third.next_before, None);
        let ids: Vec<i64> = first
            .events
            .iter()
            .chain(&second.events)
            .chain(&third.events)
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, (1..=125).rev().collect::<Vec<_>>());
        let previous = history_page(&db, Some(first.upper_id), None, None, "").unwrap();
        assert_eq!(previous.events[0].id, 125);
        assert_eq!(
            history_page(&db, None, None, None, "").unwrap().upper_id,
            132
        );
    }

    #[test]
    fn history_searches_literal_metadata_and_not_detail() {
        let (db, _d) = setup();
        let ws = crate::workspace_repo::insert_workspace(&db, "Project Alpha", "C:/test").unwrap();
        record_simple(
            &db,
            "mcp",
            Some("read_file"),
            Some(&ws.id),
            "read_file",
            "deny",
            Some("READ_DISABLED"),
            Some("src/100%_file.rs"),
            Some(serde_json::json!({"secret":"hidden-value"})),
        )
        .unwrap();
        record_simple(
            &db,
            "ui",
            None,
            None,
            "other",
            "allow",
            None,
            Some("src/100Xfile.rs"),
            None,
        )
        .unwrap();
        for query in [
            "project alpha read file",
            "CHATGPT 100%_file",
            "READ_DISABLED",
            "100%_file",
        ] {
            assert_eq!(
                history_page(&db, None, None, Some("deny"), query)
                    .unwrap()
                    .events
                    .len(),
                1
            );
        }
        for query in ["hidden-value", "' OR 1=1 --", "100%Xfile"] {
            assert!(history_page(&db, None, None, None, query)
                .unwrap()
                .events
                .is_empty());
        }
        assert!(history_page(&db, None, None, Some("invalid"), "").is_err());
        assert!(history_page(&db, None, Some(-1), None, "").is_err());
        assert!(history_page(&db, None, None, None, "a b c d e f g h i").is_err());
    }

    #[test]
    fn record_and_read_back() {
        let (db, _d) = setup();
        record_simple(
            &db,
            "mcp",
            Some("read_file"),
            Some("w1"),
            "read_file",
            "allow",
            None,
            Some(r"C:\w\f.txt"),
            Some(serde_json::json!({"bytes": 10})),
        )
        .unwrap();
        let events = list_recent(&db, 10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].decision, "allow");
        assert_eq!(events[0].detail.as_ref().unwrap()["bytes"], 10);
        assert!(!events[0].ts.is_empty());
    }

    #[test]
    fn newest_first_and_limit() {
        let (db, _d) = setup();
        for i in 0..5 {
            record_simple(
                &db,
                "mcp",
                None,
                None,
                &format!("op{i}"),
                "allow",
                None,
                None,
                None,
            )
            .unwrap();
        }
        let events = list_recent(&db, 3).unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].op, "op4");
    }

    #[test]
    fn successful_record_notifies_listener_with_persisted_event() {
        let (db, _d) = setup();
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let listener_received = received.clone();
        db.set_audit_listener(std::sync::Arc::new(move |event: &AuditEvent| {
            listener_received.lock().unwrap().push(event.clone());
        }));

        record_simple(
            &db,
            "mcp",
            Some("read_file"),
            Some("w1"),
            "read_file",
            "allow",
            None,
            Some("notes.txt"),
            None,
        )
        .unwrap();

        let received = received.lock().unwrap();
        assert_eq!(received.len(), 1);
        assert!(received[0].id > 0);
        assert_eq!(received[0].op, "read_file");
        assert_eq!(list_recent(&db, 1).unwrap()[0].id, received[0].id);
    }

    #[test]
    fn failed_record_does_not_notify_listener() {
        let (db, _d) = setup();
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let listener_received = received.clone();
        db.set_audit_listener(std::sync::Arc::new(move |event: &AuditEvent| {
            listener_received.lock().unwrap().push(event.clone());
        }));

        // Break the insert path so persistence fails (fail-closed).
        db.with_conn(|c| c.execute_batch("DROP TABLE audit_events"))
            .unwrap();

        let result = record_simple(&db, "mcp", None, None, "op", "allow", None, None, None);
        assert!(result.is_err());
        assert!(received.lock().unwrap().is_empty());
    }
}
