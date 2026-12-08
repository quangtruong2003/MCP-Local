import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { Toaster } from "sonner";
import OnboardingFlow from "./components/features/onboarding/onboarding-dialog";
import { EmptyState } from "./components/shared/empty-state";
import { AppShell } from "./components/layout/app-shell";
import { ThemeProvider, useTheme } from "./hooks/use-theme";
import { useToast } from "./hooks/use-toast";
import { useAgentSettingsSignal, useAuditCapture } from "./hooks/use-audit";
import { useConnection } from "./hooks/use-connection";
import { useUpdater } from "./hooks/use-updater";
import { useWorkspaces } from "./hooks/use-workspaces";
import DashboardPage from "./pages/dashboard-page";
import { api, parseErrorMessage } from "./api";
import { installExternalLinkHandler } from "@/lib/external-links";
import type { AppSettings, SettingsTab, ThemePreference, ViewId } from "@/lib/types";

// Keep the primary dashboard eager; secondary routes load when needed.
const ActivityPage = lazy(() => import("./pages/activity-page"));
const SettingsPage = lazy(() => import("./pages/settings-page"));
const WorkspacesPage = lazy(() => import("./pages/workspaces-page"));

export default function App() {
  const [page, setPage] = useState<ViewId>("dashboard");
  const [requestedTab, setRequestedTab] = useState<{ tab: SettingsTab; seq: number } | null>(null);
  const requestedTabSeq = useRef(0);
  const toast = useToast();
  // Null until settings load decides whether onboarding should run at all.
  const [onboardingVisible, setOnboardingVisible] = useState<boolean | null>(null);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [initialLoadDone, setInitialLoadDone] = useState(false);
  const settingsQueue = useRef<Promise<unknown>>(Promise.resolve());
  const settingsRevision = useRef(0);
  const settingsReadRevision = useRef(0);

  const reportError = useCallback(
    (message: string) => {
      toast.error(message);
    },
    [toast],
  );

  useEffect(
    () => installExternalLinkHandler(api.openExternalUrl, (msg) => toast.error(msg)),
    [toast],
  );

  // Capture live audit events in the background store without subscribing App
  // to incoming tool-call bursts; ActivityPage reads via useAuditEvents().
  const { refreshAudit } = useAuditCapture(reportError);
  const lastAgentChange = useAgentSettingsSignal();
  const { workspaces, reloadWorkspaces } = useWorkspaces(reportError);
  const { connection, refreshConnection, setConnection } =
    useConnection(reportError);
  const updater = useUpdater(reportError);

  const navigate = useCallback((view: ViewId, settingsTab?: SettingsTab) => {
    setPage(view);
    if (view === "settings" && settingsTab) {
      requestedTabSeq.current += 1;
      setRequestedTab({ tab: settingsTab, seq: requestedTabSeq.current });
    } else if (view !== "settings") {
      setRequestedTab(null);
    }
  }, []);

  // Parallel startup load: settings and workspaces run concurrently while
  // DashboardPage mounts immediately with skeleton states.
  useEffect(() => {
    let disposed = false;
    void (async () => {
      try {
        const appSettings = await api.getAppSettings();
        if (!disposed) {
          if (settingsRevision.current === 0) setSettings((current) => current ?? appSettings);
          setOnboardingVisible(!appSettings.onboarding_complete);
        }
      } catch (err) {
        if (!disposed) reportError(parseErrorMessage(err));
      }
    })();
    void (async () => {
      try {
        await reloadWorkspaces();
      } catch (err) {
        if (!disposed) reportError(parseErrorMessage(err));
      } finally {
        if (!disposed) setInitialLoadDone(true);
      }
    })();
    return () => {
      disposed = true;
    };
  }, [reportError, reloadWorkspaces]);

  // Ready only when the funnel connection is fully online.
  const connectionReady = connection?.state.state === "online";

  // Onboarding completion persists ONLY via Finish at the Online stage;
  // dismissing the dialog never marks it complete (plan Task 17 Step 3).
  async function finishOnboarding() {
    if (!settings) return;
    try {
      await saveSettings({ onboarding_complete: true });
    } catch (err) {
      reportError(parseErrorMessage(err));
      return;
    }
    setOnboardingVisible(false);
  }

  // Settings updates persist then apply the returned value; throws
  // propagate to callers, which report and roll back.
  const saveSettings = useCallback((patch: Partial<Omit<AppSettings, "version">>) => {
    const run = settingsQueue.current.then(async () => {
      const revision = ++settingsRevision.current;
      const updated = await api.updateAppSettings(patch);
      if (revision === settingsRevision.current) setSettings(updated);
    });
    settingsQueue.current = run.catch(() => {});
    return run;
  }, []);

  useEffect(() => {
    let disposed = false;
    const reload = () => {
      if (document.hidden) return;
      const readRevision = ++settingsReadRevision.current;
      void settingsQueue.current.then(async () => {
        if (disposed || readRevision !== settingsReadRevision.current) return;
        const revision = settingsRevision.current;
        try {
          const current = await api.getAppSettings();
          if (!disposed && readRevision === settingsReadRevision.current && revision === settingsRevision.current) {
            setSettings(current);
          }
        } catch (error) {
          if (!disposed && readRevision === settingsReadRevision.current && revision === settingsRevision.current) {
            reportError(parseErrorMessage(error));
          }
        }
      });
    };
    if (lastAgentChange !== undefined) reload();
    document.addEventListener("visibilitychange", reload);
    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", reload);
    };
  }, [lastAgentChange, reportError]);

  const paused = connection?.paused === true;
  const pauseBusy = useRef(false);
  const [pausePending, setPausePending] = useState(false);

  const setPaused = useCallback(
    async (next: boolean) => {
      if (!connection || pauseBusy.current) return;
      pauseBusy.current = true;
      setPausePending(true);
      try {
        await api.setPaused(next);
      } catch (error) {
        reportError(parseErrorMessage(error));
      } finally {
        try {
          await refreshConnection();
        } catch (error) {
          reportError(parseErrorMessage(error));
        } finally {
          pauseBusy.current = false;
          setPausePending(false);
        }
      }
    },
    [connection, refreshConnection, reportError],
  );

  const onWorkspacesChanged = useCallback(async () => {
    await Promise.all([reloadWorkspaces(), refreshAudit()]);
  }, [reloadWorkspaces, refreshAudit]);

  const onlineEndpoint = connection?.state.state === "online" ? connection.state.endpoint : null;
  const copyEndpoint = useCallback(async () => {
    if (!onlineEndpoint) return;
    try {
      await navigator.clipboard.writeText(onlineEndpoint);
      toast.success("MCP endpoint URL copied.");
    } catch {
      reportError("Could not copy to clipboard. Try selecting and copying the text manually.");
    }
  }, [onlineEndpoint, reportError, toast]);

  const savedTheme: ThemePreference = settings?.theme ?? "system";

  const handleThemeChange = useCallback(
    async (t: ThemePreference) => {
      if (!settings) return;
      try {
        await saveSettings({ theme: t });
      } catch (err) {
        reportError(parseErrorMessage(err));
      }
    },
    [settings, saveSettings, reportError],
  );

  const handleThemeChangeSync = useCallback(
    (t: ThemePreference) => {
      void handleThemeChange(t);
    },
    [handleThemeChange],
  );

  const handleCopyEndpoint = useCallback(() => {
    void copyEndpoint();
  }, [copyEndpoint]);

  const handleCheckUpdates = useCallback(() => {
    navigate("settings", "general");
    void updater.checkForUpdates();
  }, [navigate, updater]);

  const handlePauseSync = useCallback(
    (next: boolean) => {
      void setPaused(next);
    },
    [setPaused],
  );

  return (
    <ThemeProvider
      initialTheme={savedTheme}
      onThemeChange={handleThemeChangeSync}
    >
      <AppShell
        page={page}
        onNavigate={navigate}
        ready={connectionReady}
        paused={paused}
        unrestricted={settings?.unrestricted_access === true}
        workspaceCount={workspaces.length}
        pausePending={pausePending}
        canPause={connection !== null}
        onPause={handlePauseSync}
        onCopyEndpoint={onlineEndpoint ? handleCopyEndpoint : undefined}
        updateAvailable={updater.info?.update_available === true}
        latestVersion={updater.info?.latest_version ?? null}
        onCheckUpdates={handleCheckUpdates}
      >
      {onboardingVisible ? (
        <OnboardingFlow
          connection={connection}
          workspaces={workspaces}
          onWorkspacesChanged={onWorkspacesChanged}
          onClose={() => setOnboardingVisible(false)}
          onFinish={() => finishOnboarding()}
          reportError={reportError}
        />
      ) : null}

      <Suspense fallback={<EmptyState title="Loading page…" message="Preparing the selected view." />}>
      {page === "dashboard" ? (
        <DashboardPage
          connection={connection}
          settings={settings}
          workspaces={workspaces}
          onSaveSettings={saveSettings}
          pausePending={pausePending}
          onPause={setPaused}
          onNavigate={navigate}
          reportError={reportError}
        />
      ) : page === "workspaces" ? (
        <WorkspacesPage
          workspaces={workspaces}
          workspacesLoading={!initialLoadDone}
          settings={settings}
          onWorkspacesChanged={onWorkspacesChanged}
          onSaveSettings={saveSettings}
          reportError={reportError}
        />
      ) : page === "activity" ? (
        <ActivityPage
          workspaces={workspaces}
          onRefresh={refreshAudit}
          onNavigate={navigate}
          reportError={reportError}
        />
      ) : page === "settings" ? (
        <SettingsPage
          settings={settings}
          connection={connection}
          requestedTab={requestedTab}
          updater={updater}
          onSaveSettings={saveSettings}
          onConnectionChanged={setConnection}
          reportError={reportError}
        />
      ) : null}
      </Suspense>
      </AppShell>
      <ThemedToaster />
    </ThemeProvider>
  );
}

/** Renders the themed toaster; lives inside ThemeProvider so it can read the
 * resolved light/dark value. */
function ThemedToaster() {
  const { resolvedTheme } = useTheme();
  return <Toaster position="bottom-right" theme={resolvedTheme} richColors closeButton />;
}
