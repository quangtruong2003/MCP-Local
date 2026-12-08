import { api } from "@/api";
import { useVisibleQuery } from "./use-visible-query";
import type { UsageHours } from "@/lib/usage";

export function useUsage(hours: UsageHours) {
  return useVisibleQuery("usage:"+hours, () => api.usageSnapshot(hours), hours === 1 ? 3000 : hours === 24 ? 5000 : 15000);
}
