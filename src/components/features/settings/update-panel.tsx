import { AlertTriangle, CheckCircle2, Download, ExternalLink, Loader2, RefreshCw, ShieldCheck } from "lucide-react";
import { Card } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { api, parseErrorMessage } from "@/api";
import { formatBytes } from "@/lib/usage";
import {
  progressPercent,
  progressStageLabel,
  RELEASES_FALLBACK_URL,
  type UpdateController,
} from "@/hooks/use-updater";

interface Props {
  updater: UpdateController;
  reportError: (message: string) => void;
}

export function UpdatePanel({ updater, reportError }: Props) {
  const {
    currentVersion,
    info,
    checking,
    installing,
    progress,
    error,
    lastCheckedAt,
    checkForUpdates,
    installUpdate,
  } = updater;

  const version = info?.current_version ?? currentVersion;
  const releaseUrl = info?.release_url ?? RELEASES_FALLBACK_URL;
  const pct = progressPercent(progress);

  function openReleases(url: string) {
    void api.openExternalUrl(url).catch((err: unknown) => reportError(parseErrorMessage(err)));
  }

  return (
    <Card className="gap-4 p-5" aria-label="App updates">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-sm font-semibold">App updates</h2>
            {version ? (
              <Badge variant="secondary" className="font-mono text-xs font-normal">
                v{version}
              </Badge>
            ) : null}
            {info?.update_available && info.latest_version ? (
              <Badge className="text-xs">v{info.latest_version} available</Badge>
            ) : null}
          </div>
          <p className="mt-0.5 text-[13px] text-muted-foreground">
            Check GitHub Releases for newer versions and download verified Windows installers.
          </p>
        </div>
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={checking || installing}
          onClick={() => void checkForUpdates()}
        >
          {checking ? (
            <Loader2 aria-hidden="true" className="animate-spin" />
          ) : (
            <RefreshCw aria-hidden="true" />
          )}
          {checking ? "Checking…" : "Check for updates"}
        </Button>
      </div>

      {error ? (
        <div
          role="alert"
          className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-warning/40 bg-warning/5 p-3 text-xs text-warning"
        >
          <span className="flex min-w-0 items-start gap-2">
            <AlertTriangle aria-hidden="true" className="mt-0.5 size-4 shrink-0" />
            <span className="break-words">{error}</span>
          </span>
          <div className="flex shrink-0 items-center gap-1.5">
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={checking || installing}
              onClick={() => void checkForUpdates()}
            >
              Retry
            </Button>
            <Button
              type="button"
              size="xs"
              variant="ghost"
              onClick={() => openReleases(releaseUrl)}
            >
              Open releases
              <ExternalLink aria-hidden="true" className="size-3.5" />
            </Button>
          </div>
        </div>
      ) : null}

      {installing && progress ? (
        <div role="status" className="space-y-2 rounded-md border bg-muted/40 p-3 text-xs">
          <div className="flex items-center justify-between gap-2">
            <span className="flex items-center gap-2 font-medium">
              <Loader2 aria-hidden="true" className="size-3.5 animate-spin text-primary" />
              {progressStageLabel(progress.stage)}
            </span>
            <span className="tabular-nums text-muted-foreground">
              {progress.total_bytes
                ? `${formatBytes(progress.downloaded_bytes)} / ${formatBytes(progress.total_bytes)}${pct !== null ? ` (${pct}%)` : ""}`
                : progress.downloaded_bytes > 0
                  ? formatBytes(progress.downloaded_bytes)
                  : ""}
            </span>
          </div>
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
            <div
              className="h-full rounded-full bg-primary transition-[width] duration-150"
              style={{ width: `${pct ?? 15}%` }}
            />
          </div>
        </div>
      ) : null}

      {info?.update_available && info.latest_version ? (
        <div className="space-y-3 rounded-md border bg-muted/35 p-3.5">
          <div className="flex flex-wrap items-start justify-between gap-2">
            <div className="min-w-0">
              <p className="text-sm font-medium">
                {info.release_name ?? `Release v${info.latest_version}`}
              </p>
              <p className="mt-0.5 text-xs text-muted-foreground">
                Current v{info.current_version} → Latest v{info.latest_version}
                {info.published_at
                  ? ` · Published ${new Date(info.published_at).toLocaleDateString()}`
                  : ""}
              </p>
            </div>
            {info.has_sha256 ? (
              <span className="inline-flex items-center gap-1 rounded-md border bg-background px-2 py-0.5 text-xs text-success">
                <ShieldCheck aria-hidden="true" className="size-3.5" />
                SHA-256 verified
              </span>
            ) : null}
          </div>

          {info.installer_name ? (
            <p className="text-xs text-muted-foreground">
              Installer:{" "}
              <code className="font-mono text-foreground">{info.installer_name}</code>
              {info.installer_size ? ` (${formatBytes(info.installer_size)})` : ""}
            </p>
          ) : null}

          {info.release_notes ? (
            <details className="rounded-md border bg-background/60 px-3 py-2 text-xs">
              <summary className="cursor-pointer font-medium">Release notes</summary>
              <pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words font-sans text-xs leading-relaxed text-muted-foreground">
                {info.release_notes}
              </pre>
            </details>
          ) : null}

          <div className="flex flex-wrap items-center gap-2">
            {info.can_install_in_app ? (
              <Button
                type="button"
                size="sm"
                disabled={installing || checking}
                onClick={() => void installUpdate()}
              >
                {installing ? (
                  <Loader2 aria-hidden="true" className="animate-spin" />
                ) : (
                  <Download aria-hidden="true" />
                )}
                {installing ? "Updating…" : "Download & install update"}
              </Button>
            ) : null}
            <Button
              type="button"
              size="sm"
              variant={info.can_install_in_app ? "outline" : "default"}
              onClick={() => openReleases(releaseUrl)}
            >
              <ExternalLink aria-hidden="true" />
              Open release page
            </Button>
          </div>
        </div>
      ) : info && !error ? (
        <div role="status" className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
          <span className="flex items-center gap-1.5">
            <CheckCircle2 aria-hidden="true" className="size-4 text-success" />
            {info.latest_version
              ? `You are on the latest version (v${info.current_version}).`
              : `No app releases published on GitHub yet (installed v${info.current_version}).`}
          </span>
          <Button
            type="button"
            variant="ghost"
            size="xs"
            onClick={() => openReleases(releaseUrl)}
          >
            View releases
            <ExternalLink aria-hidden="true" className="size-3.5" />
          </Button>
        </div>
      ) : null}

      {lastCheckedAt ? (
        <p className="text-xs text-muted-foreground">
          Last checked {new Date(lastCheckedAt).toLocaleTimeString()}.
        </p>
      ) : null}
    </Card>
  );
}
