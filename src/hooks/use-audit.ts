import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, parseErrorMessage } from "../api";
import type { AuditEvent } from "../api";

export const MAX_EVENTS = 100;

/** Merges incoming audit rows into the current state by persisted id:
 * dedupes duplicate ids, sorts newest (highest id) first, caps at
 * MAX_EVENTS. The merge is a union, so a stale snapshot can never drop a
 * newer live event already in state. */
export function mergeAuditEvents(
  events: AuditEvent[],
  incoming: AuditEvent[],
): AuditEvent[] {
  const byId = new Map(events.map((event) => [event.id, event]));
  for (const event of incoming) byId.set(event.id, event);
  return [...byId.values()].sort((a, b) => b.id - a.id).slice(0, MAX_EVENTS);
}

/** Coalesce bursty live rows without growing an unbounded pending queue.
 * Persisted audit rows are immutable; only the latest 100 are ever displayed. */
export function createAuditBatch(apply: (rows: AuditEvent[]) => void, delay = 40) {
  const pending = new Map<number, AuditEvent>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  return {
    push(rows: AuditEvent[]) {
      if (disposed || !rows.length) return;
      for (const row of rows) pending.set(row.id, row);
      // Compact only when the bounded staging map fills, rather than sorting
      // the entire visible list for every individual incoming event.
      if (pending.size > MAX_EVENTS * 2) {
        const newest = mergeAuditEvents([], [...pending.values()]);
        pending.clear();
        for (const row of newest) pending.set(row.id, row);
      }
      if (timer === undefined) timer = setTimeout(() => {
        timer = undefined;
        const batch = mergeAuditEvents([], [...pending.values()]);
        pending.clear();
        if (!disposed) apply(batch);
      }, delay);
    },
    dispose() {
      disposed = true;
      clearTimeout(timer);
      pending.clear();
    },
  };
}

export interface AuditSubscription {
  /** Registers the live-event listener; resolves with its unsubscribe. */
  listenAudit: (onEvent: (event: AuditEvent) => void) => Promise<() => void>;
  /** Reads the persisted snapshot (newest first). */
  fetchSnapshot: () => Promise<AuditEvent[]>;
  /** Merges rows into the visible state. */
  apply: (incoming: AuditEvent[]) => void;
  reportError: (message: string) => void;
}

/** Builds the manual-refresh path. Fetched rows are merged into the current
 * state by persisted id (never a replace), so a stale refresh cannot drop a
 * newer live event already in state. Errors are reported, not thrown. */
export function createAuditRefresh(
  apply: (update: (events: AuditEvent[]) => AuditEvent[]) => void,
  fetchRecent: () => Promise<AuditEvent[]>,
  reportError: (message: string) => void,
): () => Promise<void> {
  return async () => {
    try {
      const recent = await fetchRecent();
      apply((events) => mergeAuditEvents(events, recent));
    } catch (err) {
      reportError(parseErrorMessage(err));
    }
  };
}

/** Subscribes to live audit events BEFORE fetching the initial snapshot, so
 * records persisted during the fetch survive (the merge dedupes overlap).
 * If the listener cannot be registered, the error is reported and the
 * snapshot is still fetched so history remains visible.
 * Returns a synchronous cleanup that unsubscribes exactly the registered
 * listener, even if cleanup runs while `listenAudit` is still pending. */
export function subscribeToAuditEvents(sub: AuditSubscription): () => void {
  let disposed = false;
  let unlisten: (() => void) | null = null;
  void (async () => {
    try {
      const stop = await sub.listenAudit((event) => {
        if (!disposed) sub.apply([event]);
      });
      if (disposed) {
        stop();
        return;
      }
      unlisten = stop;
    } catch (err) {
      if (!disposed) sub.reportError(parseErrorMessage(err));
    }
    if (disposed) return;
    try {
      const snapshot = await sub.fetchSnapshot();
      if (!disposed) sub.apply(snapshot);
    } catch (err) {
      if (!disposed) sub.reportError(parseErrorMessage(err));
    }
  })();
  return () => {
    disposed = true;
    const stop = unlisten;
    unlisten = null;
    stop?.();
  };
}

let eventsSnapshot: AuditEvent[] = [];
let agentChangeSnapshot: number | undefined;
const eventListeners = new Set<() => void>();
const agentListeners = new Set<() => void>();

function sameAuditList(a: AuditEvent[], b: AuditEvent[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i].id !== b[i].id || a[i].ts !== b[i].ts || a[i].decision !== b[i].decision) {
      return false;
    }
  }
  return true;
}

function applyStoreUpdate(updater: (events: AuditEvent[]) => AuditEvent[]) {
  const next = updater(eventsSnapshot);
  if (sameAuditList(eventsSnapshot, next)) return;
  eventsSnapshot = next;
  for (const listener of eventListeners) listener();
}

function observeAgentChange(rows: AuditEvent[]) {
  const latest = rows.reduce(
    (id, row) =>
      row.op === "update_agent_settings" && row.decision === "allow"
        ? Math.max(id, row.id)
        : id,
    0,
  );
  if (latest > (agentChangeSnapshot ?? 0)) {
    agentChangeSnapshot = latest;
    for (const listener of agentListeners) listener();
  }
}

function subscribeEvents(listener: () => void) {
  eventListeners.add(listener);
  return () => {
    eventListeners.delete(listener);
  };
}

function getEventsSnapshot() {
  return eventsSnapshot;
}

function subscribeAgentChange(listener: () => void) {
  agentListeners.add(listener);
  return () => {
    agentListeners.delete(listener);
  };
}

function getAgentChangeSnapshot() {
  return agentChangeSnapshot;
}

/** Subscribes to live audit events without subscribing the caller to every row update. */
export function useAuditCapture(reportError: (m: string) => void) {
  // Stable error reporting so the subscription effect mounts exactly once.
  // Re-subscribing on callback identity changes would open gaps in which
  // recorded events could be missed.
  const reportErrorRef = useRef(reportError);
  useEffect(() => {
    reportErrorRef.current = reportError;
  }, [reportError]);

  const refreshAudit = useMemo(
    () =>
      createAuditRefresh(
        applyStoreUpdate,
        async () => {
          const rows = await api.recentAudit();
          observeAgentChange(rows);
          return rows;
        },
        (message) => reportErrorRef.current(message),
      ),
    [],
  );

  useEffect(() => {
    const batch = createAuditBatch((incoming) =>
      applyStoreUpdate((events) => mergeAuditEvents(events, incoming)),
    );
    const unsubscribe = subscribeToAuditEvents({
      listenAudit: (onEvent) =>
        listen<AuditEvent>("audit-recorded", (event) => onEvent(event.payload)),
      fetchSnapshot: api.recentAudit,
      apply: (incoming) => {
        observeAgentChange(incoming);
        batch.push(incoming);
      },
      reportError: (message) => reportErrorRef.current(message),
    });
    return () => {
      unsubscribe();
      batch.dispose();
    };
  }, []);

  return { refreshAudit };
}

/** Subscribes to the live audit list; mount only inside ActivityPage so bursts do not re-render App. */
export function useAuditEvents(): AuditEvent[] {
  return useSyncExternalStore(subscribeEvents, getEventsSnapshot, getEventsSnapshot);
}

/** Subscribes only to successful agent-settings changes made via MCP. */
export function useAgentSettingsSignal(): number | undefined {
  return useSyncExternalStore(
    subscribeAgentChange,
    getAgentChangeSnapshot,
    getAgentChangeSnapshot,
  );
}

export function useAudit(reportError: (m: string) => void) {
  const { refreshAudit } = useAuditCapture(reportError);
  const auditEvents = useAuditEvents();
  const lastAgentChange = useAgentSettingsSignal();
  const getRefresh = useCallback(() => refreshAudit(), [refreshAudit]);
  return { auditEvents, refreshAudit: getRefresh, lastAgentChange };
}
