import { useCallback, useEffect, useRef, useState } from "react";
import { parseErrorMessage } from "@/api";

type Result<T> = { key: string; data?: T; error?: string };
type Request<T> = { key: string; load: () => Promise<T>; interval: number | null; revision: number };

/**
 * One IPC request at a time per mounted consumer, even if its query key
 * changes during the request. Hidden windows don't poll; visibility restores
 * immediately. Manual refresh coalesces with changes made during a request.
 */
export function useVisibleQuery<T>(key: string | null, load: () => Promise<T>, interval: number | null) {
  const [result, setResult] = useState<Result<T> | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [revision, setRevision] = useState(0);
  const current = useRef<Request<T> | null>(null);
  const scheduleRef = useRef<(() => void) | null>(null);
  const busy = useRef(false);
  const failures = useRef(0);
  const refresh = useCallback(() => setRevision(n => n + 1), []);
  useEffect(() => {
    const request = key === null ? null : { key, load, interval, revision };
    current.current = request;
    failures.current = 0;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const clear = () => { if (timer !== undefined) clearTimeout(timer); timer = undefined; };
    const schedule = () => {
      clear();
      if (disposed || !request || document.hidden || busy.current) return;
      void run();
    };
    async function run() {
      if (!request || disposed || document.hidden || busy.current) return;
      busy.current = true;
      setRefreshing(true);
      try {
        const data = await request.load();
        if (!disposed && current.current === request) {
          failures.current = 0;
          setResult({ key: request.key, data });
        }
      } catch (error) {
        if (!disposed && current.current === request) {
          failures.current += 1;
          setResult(old => ({ key: request.key, data: old?.key === request.key ? old.data : undefined, error: parseErrorMessage(error) }));
        }
      } finally {
        busy.current = false;
        if (disposed || current.current !== request) {
          scheduleRef.current?.();
          return;
        }
        setRefreshing(false);
        if (!document.hidden && (request.interval !== null || failures.current > 0)) {
          const base = request.interval ?? 3000;
          timer = setTimeout(schedule, Math.min(60_000, base * 2 ** Math.min(4, failures.current)));
        }
      }
    }
    function visibility() {
      clear();
      if (!document.hidden) schedule();
    }
    scheduleRef.current = schedule;
    document.addEventListener("visibilitychange", visibility);
    if (!request) setRefreshing(false);
    else schedule();
    return () => {
      disposed = true;
      clear();
      if (scheduleRef.current === schedule) scheduleRef.current = null;
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [key, interval, revision]);

  return { data: result?.key === key ? result.data : undefined, error: result?.key === key ? result.error : undefined, refreshing, refresh };
}
