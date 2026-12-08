export type UsageHours = 1 | 24 | 168 | 720;
export interface UsageTotals {
  http_requests: number; http_errors: number; tool_calls: number; succeeded: number; failed: number;
  blocked: number; timed_out: number; cancelled: number; incomplete: number;
  tokens_in: number; tokens_out: number; bytes_in: number; bytes_out: number; approximate_payloads: number;
  average_ms: number; p50_ms: number; p95_ms: number; p99_ms: number;
}
export interface UsageBreakdown { label: string; calls: number; tokens_in: number; tokens_out: number; failed: number; average_ms: number }
export interface UsageBucket { start: number; http_requests: number; tool_calls: number; tokens_in: number; tokens_out: number }
export interface UsageRecent { ts: number; tool: string; workspace: string; outcome: string; duration_ms: number; tokens_in: number; tokens_out: number }
export interface UsageActive { id: number; tool: string; workspace: string; started_at: number }
export interface UsageSnapshot {
  since: number; until: number; collected_since: number; totals: UsageTotals;
  tools: UsageBreakdown[]; workspaces: UsageBreakdown[]; buckets: UsageBucket[];
  recent: UsageRecent[]; active: UsageActive[]; active_count: number; peak_active: number; dropped: number; retention_truncated: boolean;
}
export const formatCount = (n: number) => n.toLocaleString(undefined, { maximumFractionDigits: 0 });
export const formatCompact = (n: number) => n.toLocaleString(undefined, { notation: "compact", maximumFractionDigits: 2 });
export const formatMs = (ms: number) => ms >= 1000 ? (ms / 1000).toFixed(1) + " s" : formatCount(ms) + " ms";
export function formatBytes(n: number): string {
  if (n < 1024) return n + " B";
  if (n < 1024 ** 2) return (n / 1024).toFixed(1) + " KiB";
  if (n < 1024 ** 3) return (n / 1024 ** 2).toFixed(1) + " MiB";
  return (n / 1024 ** 3).toFixed(2) + " GiB";
}
export function successRate(t: UsageTotals): string {
  const finished = t.tool_calls - t.incomplete;
  return finished > 0 ? (100 * t.succeeded / finished).toFixed(1) + "%" : "—";
}
export function usageCsv(snapshot: UsageSnapshot): string {
  const rows = [["timestamp_utc","http_requests","tool_calls","estimated_mcp_tokens_in","estimated_mcp_tokens_out"],
    ...snapshot.buckets.map(b => [new Date(b.start * 1000).toISOString(), b.http_requests, b.tool_calls, b.tokens_in, b.tokens_out])];
  return rows.map(row => row.join(",")).join("\r\n");
}

/** Time prior to collection cannot be interpreted as observed zero traffic. */
export function usageCoverage(snapshot: Pick<UsageSnapshot,"since"|"until"|"collected_since">) {
  const span=Math.max(0,snapshot.until-snapshot.since);
  const observed=Math.max(0,snapshot.until-Math.max(snapshot.since,snapshot.collected_since));
  return {partial:snapshot.collected_since>snapshot.since,seconds:observed,percent:span>0?Math.min(100,observed/span*100):0};
}
/** Numeric telemetry and known labels only; no tool payloads or paths. */
export function usageJson(snapshot:UsageSnapshot):string {
  const {since,until,collected_since,totals,tools,workspaces,buckets,recent,active_count,peak_active,dropped,retention_truncated}=snapshot;
  return JSON.stringify({schema_version:1,measurement:"Estimated MCP payload tokens, not model billing",since,until,collected_since,totals,tools,workspaces,buckets,recent,active_count,peak_active,dropped,retention_truncated},null,2);
}
