import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import { api, parseErrorMessage } from "@/api";
import type { InstallUpdateResult, UpdateInfo, UpdateProgress } from "@/lib/types";

export const RELEASES_FALLBACK_URL = "https://github.com/quangtruong2003/MCP-Local/releases";

export interface UpdateController {
  currentVersion: string | null;
  info: UpdateInfo | null;
  checking: boolean;
  installing: boolean;
  progress: UpdateProgress | null;
  error: string | null;
  lastCheckedAt: number | null;
  checkForUpdates: (opts?: { silent?: boolean }) => Promise<UpdateInfo | null>;
  installUpdate: () => Promise<InstallUpdateResult | null>;
}

export function progressPercent(progress: UpdateProgress | null): number | null {
  if (!progress) return null;
  if (progress.stage === "verifying" || progress.stage === "launching" || progress.stage === "done") {
    return 100;
  }
  if (!progress.total_bytes || progress.total_bytes <= 0) return null;
  return Math.max(0, Math.min(100, Math.round((progress.downloaded_bytes / progress.total_bytes) * 100)));
}

export function progressStageLabel(stage: string): string {
  switch (stage) {
    case "checking":
      return "Checking latest release…";
    case "downloading":
      return "Downloading installer…";
    case "verifying":
      return "Verifying installer integrity…";
    case "launching":
      return "Launching installer…";
    case "done":
      return "Installer started — closing app to finish update…";
    default:
      return "Updating…";
  }
}

export function useUpdater(reportError: (message: string) => void): UpdateController {
  const [currentVersion, setCurrentVersion] = useState<string | null>(null);
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [lastCheckedAt, setLastCheckedAt] = useState<number | null>(null);

  const checkingRef = useRef(false);
  const installingRef = useRef(false);
  const infoRef = useRef<UpdateInfo | null>(null);
  infoRef.current = info;

  const checkForUpdates = useCallback(
    async (opts?: { silent?: boolean }): Promise<UpdateInfo | null> => {
      if (checkingRef.current || installingRef.current) return infoRef.current;
      checkingRef.current = true;
      setChecking(true);
      if (!opts?.silent) setError(null);
      try {
        const result = await api.checkForUpdate();
        setInfo(result);
        setCurrentVersion(result.current_version);
        setLastCheckedAt(Date.now());
        setError(null);
        return result;
      } catch (err) {
        const msg = parseErrorMessage(err);
        if (!opts?.silent) {
          setError(msg);
          reportError(msg);
        }
        return null;
      } finally {
        checkingRef.current = false;
        setChecking(false);
      }
    },
    [reportError],
  );

  const installUpdate = useCallback(async (): Promise<InstallUpdateResult | null> => {
    if (installingRef.current || checkingRef.current) return null;
    installingRef.current = true;
    setInstalling(true);
    setError(null);
    setProgress({ stage: "checking", downloaded_bytes: 0, total_bytes: null });
    try {
      const result = await api.installUpdate(infoRef.current?.release_tag ?? null);
      setProgress({ stage: "done", downloaded_bytes: 0, total_bytes: null });
      toast.success(`Installer for v${result.version} launched. Follow the setup window to finish.`);
      return result;
    } catch (err) {
      const msg = parseErrorMessage(err);
      setError(msg);
      setProgress(null);
      reportError(msg);
      return null;
    } finally {
      installingRef.current = false;
      setInstalling(false);
    }
  }, [reportError]);

  // Read installed app version once and run one quiet background update check.
  useEffect(() => {
    let disposed = false;
    void api
      .appVersion()
      .then((ver) => {
        if (!disposed) setCurrentVersion(ver);
      })
      .catch(() => {});

    const timer = window.setTimeout(() => {
      if (!disposed) void checkForUpdates({ silent: true });
    }, 2500);

    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [checkForUpdates]);

  // Listen to live progress events pushed while downloading/verifying an update.
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen<UpdateProgress>("update-progress", (event) => {
      if (!disposed) setProgress(event.payload);
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  return useMemo(
    () => ({
      currentVersion,
      info,
      checking,
      installing,
      progress,
      error,
      lastCheckedAt,
      checkForUpdates,
      installUpdate,
    }),
    [
      currentVersion,
      info,
      checking,
      installing,
      progress,
      error,
      lastCheckedAt,
      checkForUpdates,
      installUpdate,
    ],
  );
}
