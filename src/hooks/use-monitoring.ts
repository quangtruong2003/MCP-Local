import { api } from "@/api";
import { useVisibleQuery } from "./use-visible-query";
import type { UsageHours } from "@/lib/usage";

export function useMonitoring(hours: UsageHours) {
  return useVisibleQuery("monitor:"+hours, () => api.monitorSnapshot(hours), 15000);
}
export function useSessionDetail(id: string | null, before: number | undefined) {
  const query = useVisibleQuery(id === null ? null : "session:"+id+":"+(before ?? "latest"), () => api.sessionDetail(id!,before), before === undefined ? 10000 : null);
  return id === null ? null : query;
}
