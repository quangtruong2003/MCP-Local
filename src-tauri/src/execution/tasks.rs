//! In-memory ownership registry for commands launched by this manager only.
use serde::Serialize;
use std::{
    collections::{hash_map::RandomState, BTreeMap, VecDeque},
    hash::{BuildHasher, Hash},
    sync::{
        atomic::{AtomicU8, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

pub const MAX_EXECUTIONS: usize = 4;
#[derive(Default)]
pub struct TaskRegistry {
    inner: Mutex<Inner>,
    workers: Arc<AtomicUsize>,
    fingerprints: RandomState,
}
#[derive(Default)]
struct Inner {
    next: u64,
    tasks: BTreeMap<u64, Entry>,
    recent: VecDeque<FinishedTask>,
}
struct Entry {
    kind: &'static str,
    workspace: String,
    start: Instant,
    state: Arc<AtomicU8>,
    fingerprint: Option<u64>,
}
#[derive(Serialize)]
pub struct TaskSnapshot {
    pub limit: usize,
    pub tasks: Vec<TaskInfo>,
    pub recent: Vec<FinishedTask>,
    pub admitted: usize,
}
#[derive(Serialize)]
pub struct TaskInfo {
    pub id: String,
    pub kind: &'static str,
    pub workspace: String,
    pub elapsed_ms: u64,
    pub status: &'static str,
    pub matching_active: usize,
}
#[derive(Clone, Serialize)]
pub struct FinishedTask {
    pub id: String,
    pub kind: &'static str,
    pub workspace: String,
    pub elapsed_ms: u64,
    pub outcome: &'static str,
}
/// Owned by the blocking worker, even if the request future is dropped.
pub struct WorkerPermit(Arc<AtomicUsize>);
impl Drop for WorkerPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
pub struct TaskGuard<'a> {
    registry: &'a TaskRegistry,
    id: u64,
    state: Arc<AtomicU8>,
    outcome: &'static str,
}
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CancelResult {
    Requested,
    AlreadyRequested,
    Finishing,
    NotFound,
}
impl TaskRegistry {
    pub fn try_reserve_worker(&self) -> Option<WorkerPermit> {
        self.workers
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_EXECUTIONS).then_some(n + 1)
            })
            .ok()?;
        Some(WorkerPermit(self.workers.clone()))
    }
    /// Process-keyed, non-persisted advisory fingerprint. Collisions can
    /// only produce a warning; never authorize or suppress execution.
    pub fn fingerprint(&self, input: impl Hash) -> u64 {
        self.fingerprints.hash_one(input)
    }
    pub fn begin(&self, kind: &'static str, workspace: &str) -> Option<TaskGuard<'_>> {
        self.begin_tagged(kind, workspace, None)
    }
    pub fn begin_tagged(
        &self,
        kind: &'static str,
        workspace: &str,
        fingerprint: Option<u64>,
    ) -> Option<TaskGuard<'_>> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.tasks.len() >= MAX_EXECUTIONS {
            return None;
        }
        inner.next = inner.next.checked_add(1)?;
        let id = inner.next;
        let state = Arc::new(AtomicU8::new(0));
        inner.tasks.insert(
            id,
            Entry {
                kind,
                workspace: workspace.into(),
                start: Instant::now(),
                state: state.clone(),
                fingerprint,
            },
        );
        Some(TaskGuard {
            registry: self,
            id,
            state,
            outcome: "interrupted",
        })
    }
    pub fn snapshot(&self) -> TaskSnapshot {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        TaskSnapshot {
            limit: MAX_EXECUTIONS,
            admitted: self.workers.load(Ordering::Acquire),
            recent: inner.recent.iter().rev().cloned().collect(),
            tasks: inner
                .tasks
                .iter()
                .map(|(id, e)| TaskInfo {
                    id: id.to_string(),
                    kind: e.kind,
                    workspace: e.workspace.clone(),
                    elapsed_ms: e.start.elapsed().as_millis() as u64,
                    matching_active: e.fingerprint.map_or(0, |tag| {
                        inner
                            .tasks
                            .values()
                            .filter(|other| {
                                other.fingerprint == Some(tag)
                                    && other.kind == e.kind
                                    && other.workspace == e.workspace
                            })
                            .count()
                            .saturating_sub(1)
                    }),
                    status: match e.state.load(Ordering::Acquire) {
                        0 => "running",
                        1 => "cancelling",
                        _ => "finishing",
                    },
                })
                .collect(),
        }
    }
    pub fn cancel(&self, id: &str) -> CancelResult {
        let Ok(id) = id.parse::<u64>() else {
            return CancelResult::NotFound;
        };
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(e) = inner.tasks.get(&id) else {
            return CancelResult::NotFound;
        };
        match e
            .state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => CancelResult::Requested,
            Err(1) => CancelResult::AlreadyRequested,
            _ => CancelResult::Finishing,
        }
    }
}
impl TaskGuard<'_> {
    pub fn cancelled(&self) -> bool {
        self.state.load(Ordering::Acquire) == 1
    }
    pub fn finishing(&self) {
        self.state.store(2, Ordering::Release);
    }
    pub fn complete(&mut self, outcome: &'static str) {
        self.outcome = outcome;
        self.finishing();
    }
    pub fn id(&self) -> String {
        self.id.to_string()
    }
}
impl Drop for TaskGuard<'_> {
    fn drop(&mut self) {
        let mut inner = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = inner.tasks.remove(&self.id) {
            if inner.recent.len() >= 20 {
                inner.recent.pop_front();
            }
            inner.recent.push_back(FinishedTask {
                id: self.id.to_string(),
                kind: entry.kind,
                workspace: entry.workspace,
                elapsed_ms: entry.start.elapsed().as_millis() as u64,
                outcome: self.outcome,
            });
        }
    }
}
/// A successful transport response is not necessarily a successful command.
pub fn completed_outcome(value: Option<&serde_json::Value>) -> &'static str {
    match value {
        Some(v) if v.get("timed_out").and_then(|v| v.as_bool()) == Some(true) => "timeout",
        Some(v) if v.get("exit_code").and_then(|v| v.as_i64()) == Some(0) => "success",
        _ => "failed",
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_outcome_distinguishes_transport_and_exit_status() {
        use serde_json::json;
        assert_eq!(
            completed_outcome(Some(&json!({"timed_out":true,"exit_code":0}))),
            "timeout"
        );
        assert_eq!(
            completed_outcome(Some(&json!({"timed_out":false,"exit_code":0}))),
            "success"
        );
        assert_eq!(
            completed_outcome(Some(&json!({"timed_out":false,"exit_code":1}))),
            "failed"
        );
        assert_eq!(
            completed_outcome(Some(&json!({"exit_code":null}))),
            "failed"
        );
        assert_eq!(completed_outcome(None), "failed");
    }
    #[test]
    fn concurrent_admission_never_exceeds_capacity() {
        const THREADS: usize = 32;
        let registry = TaskRegistry::default();
        let ready = std::sync::Barrier::new(THREADS + 1);
        let attempted = std::sync::Barrier::new(THREADS + 1);
        let release = std::sync::Barrier::new(THREADS + 1);
        let admitted = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    ready.wait();
                    let permit = registry.try_reserve_worker();
                    if permit.is_some() {
                        admitted.fetch_add(1, Ordering::Relaxed);
                    }
                    attempted.wait();
                    release.wait();
                    drop(permit);
                });
            }
            ready.wait();
            attempted.wait();
            let count = admitted.load(Ordering::Acquire);
            let slots = registry.snapshot().admitted;
            release.wait();
            assert_eq!(count, MAX_EXECUTIONS);
            assert_eq!(slots, MAX_EXECUTIONS);
        });
        assert_eq!(registry.snapshot().admitted, 0);
    }

    #[test]
    fn snapshot_does_not_expose_fingerprints_or_request_payloads() {
        let r = TaskRegistry::default();
        let marker = "private-command-argument";
        let tag = r.fingerprint(("node", marker));
        let mut task = r.begin_tagged("run_command", "ws", Some(tag)).unwrap();
        let live = serde_json::to_string(&r.snapshot()).unwrap();
        assert!(!live.contains(marker) && !live.contains("fingerprint"));
        task.complete("success");
        drop(task);
        let recent = serde_json::to_string(&r.snapshot()).unwrap();
        assert!(!recent.contains(marker) && !recent.contains("fingerprint"));
    }

    #[test]
    fn worker_reservation_bounds_submissions_and_releases_on_drop() {
        let r = TaskRegistry::default();
        let mut permits: Vec<_> = (0..MAX_EXECUTIONS)
            .map(|_| r.try_reserve_worker().unwrap())
            .collect();
        assert!(r.try_reserve_worker().is_none());
        assert_eq!(r.snapshot().admitted, MAX_EXECUTIONS);
        permits.pop();
        assert!(r.try_reserve_worker().is_some());
        drop(permits);
        assert_eq!(r.snapshot().admitted, 0);
    }
    #[test]
    fn matching_tasks_are_advisory_and_recent_history_is_bounded() {
        let r = TaskRegistry::default();
        let tag = r.fingerprint(("git", ["status"]));
        let mut a = r.begin_tagged("run_command", "ws", Some(tag)).unwrap();
        let b = r.begin_tagged("run_command", "ws", Some(tag)).unwrap();
        let c = r.begin_tagged("run_command", "other", Some(tag)).unwrap();
        assert_eq!(
            r.snapshot()
                .tasks
                .iter()
                .map(|t| t.matching_active)
                .collect::<Vec<_>>(),
            vec![1, 1, 0]
        );
        a.complete("success");
        drop(a);
        drop(b);
        drop(c);
        assert_eq!(r.snapshot().recent[2].outcome, "success");
        assert!(r.snapshot().tasks.is_empty());
        for _ in 0..30 {
            let mut t = r.begin("run_command", "ws").unwrap();
            t.complete("cancelled");
        }
        let s = r.snapshot();
        assert_eq!(s.recent.len(), 20);
        assert!(s.recent.iter().all(|t| t.outcome == "cancelled"));
    }
    #[test]
    fn bounded_registry_and_cancellation_are_scoped() {
        let registry = TaskRegistry::default();
        let guards: Vec<_> = (0..MAX_EXECUTIONS)
            .map(|_| registry.begin("run_command", "ws").unwrap())
            .collect();
        assert!(registry.begin("run_command", "ws").is_none());
        let id = guards[0].id();
        assert_eq!(registry.cancel(&id), CancelResult::Requested);
        assert_eq!(registry.cancel(&id), CancelResult::AlreadyRequested);
        assert!(guards[0].cancelled());
        assert!(!guards[1].cancelled());
        guards[0].finishing();
        assert_eq!(registry.cancel(&id), CancelResult::Finishing);
        drop(guards);
        assert_eq!(registry.cancel(&id), CancelResult::NotFound);
        let new = registry.begin("run_command", "ws").unwrap();
        assert_ne!(new.id(), id);
    }
}
