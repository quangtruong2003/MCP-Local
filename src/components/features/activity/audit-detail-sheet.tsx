import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import { toast } from "sonner";
import { ExternalLink, FolderKey, Settings2 } from "lucide-react";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { Button } from "@/components/ui/button";
import { CopyButton } from "@/components/shared/copy-button";
import { sourceLabel, humanizeOp, badgeLabel } from "./audit-table";
import { formatTime } from "@/lib/format";
import { extractSafeUrls } from "@/lib/external-links";
import { api, parseErrorMessage, type AuditEvent } from "@/api";
import type { SettingsTab, ViewId } from "@/lib/types";

interface Props {
  event: AuditEvent | null;
  workspaceName?: string;
  onClose: () => void;
  onNavigate?: (view: ViewId, settingsTab?: SettingsTab) => void;
}

type RecoveryTarget =
  | { view: "workspaces"; label: string }
  | { view: "settings"; settingsTab: SettingsTab; label: string };

const WORKSPACE_DENIAL_CODES = new Set([
  "READ_DISABLED",
  "WRITE_DISABLED",
  "EXECUTE_DISABLED",
  "POWERSHELL_DISABLED",
  "COMMAND_NOT_ALLOWED",
  "WORKSPACE_NOT_FOUND",
  "PATH_OUTSIDE_WORKSPACE",
  "SENSITIVE_FILE_BLOCKED",
]);

function recoveryTargetFor(event: AuditEvent | null): RecoveryTarget | null {
  if (!event || event.decision !== "deny") return null;
  const code = event.error_code ?? "";
  if (WORKSPACE_DENIAL_CODES.has(code)) {
    return { view: "workspaces", label: "Open Workspaces" };
  }
  if (code === "BROWSER_AUTOMATION_DISABLED") {
    return { view: "settings", settingsTab: "browser", label: "Open Settings" };
  }
  if (code === "SCREEN_CAPTURE_DISABLED") {
    return { view: "settings", settingsTab: "agent", label: "Open Settings" };
  }
  if (code === "COMPUTER_USE_DENIED" || code === "SETTINGS_ELEVATION_REQUIRES_USER") {
    return { view: "settings", settingsTab: "computer", label: "Open Settings" };
  }
  return null;
}

function DefinitionRow({ label, value }: { label: string; value: React.ReactNode }) {
  if (value === null || value === undefined || value === "") return null;
  return (
    <div className="flex flex-col gap-0.5 border-b py-2 last:border-b-0 sm:flex-row sm:items-start sm:justify-between">
      <dt className="shrink-0 text-[13px] text-muted-foreground">{label}</dt>
      <dd className="min-w-0 break-all text-left text-sm sm:text-right">{value}</dd>
    </div>
  );
}

const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

export function AuditDetailSheet({ event, workspaceName, onClose, onNavigate }: Props) {
  // Keep outgoing metadata in place while Radix plays the exit animation.
  const previous = useRef<{ event: AuditEvent; workspaceName?: string } | null>(null);
  const opener = useRef<HTMLElement | null>(null);
  useIsomorphicLayoutEffect(() => {
    if (event) previous.current = { event, workspaceName };
  }, [event, workspaceName]);
  const shown = event ?? previous.current?.event ?? null;
  const shownWorkspace = event ? workspaceName : previous.current?.workspaceName;

  const detailText = useMemo(
    () =>
      shown && shown.detail !== undefined && shown.detail !== null
        ? JSON.stringify(shown.detail, null, 2)
        : null,
    [shown],
  );

  const safeUrls = useMemo(
    () => (shown ? extractSafeUrls([shown.path, shown.detail]) : []),
    [shown],
  );

  const recovery = useMemo(
    () => (onNavigate ? recoveryTargetFor(shown) : null),
    [onNavigate, shown],
  );

  return (
    <Sheet open={event !== null} onOpenChange={(o) => !o && onClose()}>
      <SheetContent
        side="right"
        className="w-full gap-0 overflow-hidden sm:max-w-md"
        onOpenAutoFocus={(e) => {
          opener.current =
            document.activeElement instanceof HTMLElement ? document.activeElement : null;
          const contentEl = e.currentTarget as HTMLElement | null;
          const closeBtn = contentEl?.querySelector<HTMLElement>(":scope > button");
          e.preventDefault();
          (closeBtn ?? contentEl)?.focus({ preventScroll: true });
        }}
        onCloseAutoFocus={(e) => {
          if (opener.current?.isConnected) {
            e.preventDefault();
            opener.current.focus({ preventScroll: true });
          }
          previous.current = null;
        }}
      >
        <SheetHeader className="shrink-0 border-b bg-background pr-14">
          <SheetTitle>{shown ? humanizeOp(shown.op) : "Activity detail"}</SheetTitle>
          <SheetDescription>
            Structured metadata recorded by the manager. Never contains file contents or script bodies.
          </SheetDescription>
        </SheetHeader>
        {shown ? (
          <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto overscroll-contain px-4 py-4 pb-6">
            <dl>
              <DefinitionRow label="Time" value={formatTime(shown.ts)} />
              <DefinitionRow label="Source" value={sourceLabel(shown.source)} />
              <DefinitionRow
                label="Workspace"
                value={
                  shown.workspace_id
                    ? (shownWorkspace ?? shown.workspace_id)
                    : null
                }
              />
              <DefinitionRow label="Tool" value={shown.tool ?? null} />
              <DefinitionRow label="Decision" value={badgeLabel(shown)} />
              <DefinitionRow label="Error code" value={shown.error_code ?? null} />
              <DefinitionRow
                label="Path"
                value={
                  shown.path ? (
                    <div className="flex items-start justify-between gap-1 sm:justify-end">
                      <code className="font-mono text-xs break-all">{shown.path}</code>
                      <CopyButton value={shown.path} label="Copy path" />
                    </div>
                  ) : null
                }
              />
            </dl>

            {recovery && onNavigate ? (
              <div className="flex flex-wrap items-center gap-2 rounded-md border bg-muted/40 p-3">
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  onClick={() => {
                    onClose();
                    if (recovery.view === "workspaces") {
                      onNavigate("workspaces");
                    } else {
                      onNavigate("settings", recovery.settingsTab);
                    }
                  }}
                >
                  {recovery.view === "workspaces" ? (
                    <FolderKey aria-hidden="true" className="size-4" />
                  ) : (
                    <Settings2 aria-hidden="true" className="size-4" />
                  )}
                  {recovery.label}
                </Button>
              </div>
            ) : null}

            {safeUrls.length > 0 ? (
              <div className="flex flex-col gap-1.5">
                <h3 className="text-[13px] font-medium">External links</h3>
                <div className="flex flex-col gap-1.5">
                  {safeUrls.map((url) => (
                    <div key={url} className="flex min-w-0 items-center gap-1">
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        className="h-auto min-w-0 flex-1 justify-between gap-2 py-1.5 text-left font-mono text-xs"
                        onClick={() => {
                          void api
                            .openExternalUrl(url)
                            .catch((err: unknown) => toast.error(parseErrorMessage(err)));
                        }}
                      >
                        <span className="min-w-0 truncate">{url}</span>
                        <ExternalLink aria-hidden="true" className="size-3.5 shrink-0" />
                      </Button>
                      <CopyButton value={url} label="Copy external link" />
                    </div>
                  ))}
                </div>
              </div>
            ) : null}

            {detailText !== null ? (
              <div className="flex flex-col gap-1.5">
                <div className="flex items-center justify-between gap-2">
                  <h3 className="text-[13px] font-medium">Detail</h3>
                  <CopyButton value={detailText} label="Copy detail JSON" />
                </div>
                <pre className="overflow-x-auto rounded-md bg-muted p-3 font-mono text-xs">
                  {detailText}
                </pre>
              </div>
            ) : null}
          </div>
        ) : null}
      </SheetContent>
    </Sheet>
  );
}
