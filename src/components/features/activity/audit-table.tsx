import { ChevronRight } from "lucide-react";
import { formatRelative } from "@/lib/format";
import { CopyButton } from "@/components/shared/copy-button";
import { Badge } from "@/components/ui/badge";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import type { AuditEvent } from "@/api";

/** "read_file" -> "Read file". */
export function humanizeOp(op: string): string {
  const spaced = op.replaceAll("_", " ");
  return spaced.charAt(0).toUpperCase() + spaced.slice(1);
}

/** mcp -> ChatGPT, ui -> App (raw source kept in the detail sheet). */
export function sourceLabel(source: string): string {
  if (source === "mcp") return "ChatGPT";
  if (source === "ui") return "App";
  return source;
}

export function badgeLabel(event: AuditEvent): string {
  if (event.decision === "allow") return "Allowed";
  if (event.decision === "deny") return "Blocked";
  return "Error";
}

function DecisionBadge({ event }: { event: AuditEvent }) {
  const tone = event.decision === "allow" ? "bg-success" : event.decision === "deny" ? "bg-warning" : "bg-destructive";
  return (
    <Badge variant="outline" className="gap-1.5">
      <span
        aria-hidden="true"
        className={cn("size-2 rounded-full", tone)}
      />
      {badgeLabel(event)}
    </Badge>
  );
}

interface RowProps {
  event: AuditEvent;
  workspaceName?: string;
  onOpen: (event: AuditEvent) => void;
}

function TableRowButton({ event, workspaceName, onOpen }: RowProps) {
  return (
    <TableRow
      onClick={(e) => {e.currentTarget.querySelector("button")?.focus();onOpen(event);}}
      className="group cursor-pointer focus-within:bg-primary/8 hover:bg-primary/5"
    >
      <TableCell className="whitespace-nowrap tabular-nums text-muted-foreground" title={new Date(event.ts).toLocaleString()}>
        {formatRelative(event.ts)}
      </TableCell>
      <TableCell>{sourceLabel(event.source)}</TableCell>
      <TableCell className="max-w-[28rem] whitespace-normal break-words font-medium">
        <button type="button" onClick={(e) => { e.stopPropagation(); onOpen(event); }} className="rounded-sm text-left hover:text-primary focus-visible:ring-2 focus-visible:ring-ring" aria-label={`Open details for ${humanizeOp(event.op)}`}>{humanizeOp(event.op)}</button>
        {workspaceName ? <span className="text-muted-foreground"> · {workspaceName}</span> : null}
      </TableCell>
      <TableCell>
        <DecisionBadge event={event} />
      </TableCell>
      <TableCell className="max-w-[16rem]">
        {event.path ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <code className="block truncate font-mono text-xs">{event.path}</code>
            </TooltipTrigger>
            <TooltipContent side="top" className="max-w-md break-all">
              {event.path}
            </TooltipContent>
          </Tooltip>
        ) : (
          <span className="text-muted-foreground">—</span>
        )}
      </TableCell>
      <TableCell className="w-8 pr-3"><ChevronRight aria-hidden="true" className="size-4 text-muted-foreground transition-transform group-hover:translate-x-0.5 group-hover:text-primary"/></TableCell>
    </TableRow>
  );
}

interface Props {
  events: AuditEvent[];
  workspaceNames: Map<string, string>;
  onOpen: (event: AuditEvent) => void;
}

export function AuditTable({ events, workspaceNames, onOpen }: Props) {
  return (
    <div className="overflow-hidden rounded-lg border bg-card/25">
      <Table>
        <TableHeader className="sticky top-0 z-[1] bg-card">
          <TableRow>
            <TableHead className="w-24">Time</TableHead>
            <TableHead className="w-24">Source</TableHead>
            <TableHead>Operation</TableHead>
            <TableHead className="w-32">Decision</TableHead>
            <TableHead>Path</TableHead><TableHead className="w-8"><span className="sr-only">Details</span></TableHead>
          </TableRow>
        </TableHeader>
        <TooltipProvider>
          <TableBody>
            {events.map((event) => (
              <TableRowButton
                key={event.id}
                event={event}
                workspaceName={
                  event.workspace_id ? workspaceNames.get(event.workspace_id) : undefined
                }
                onOpen={onOpen}
              />
            ))}
          </TableBody>
        </TooltipProvider>
      </Table>
    </div>
  );
}

/** Narrow-window rendering of the same filtered array. */
export function AuditCardList({ events, workspaceNames, onOpen }: Props) {
  return (
    <div className="flex flex-col gap-2">
      {events.map((event) => (
        <article key={event.id} className="flex min-w-0 items-center gap-1 rounded-md border bg-card transition-colors hover:bg-muted/50">
          <button
            type="button"
            onClick={() => onOpen(event)}
            className="flex min-w-0 flex-1 flex-col gap-1 rounded-md p-3 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            aria-label={`Open details for ${humanizeOp(event.op)}`}
          >
            <div className="flex w-full items-center justify-between gap-2">
              <span className="min-w-0 break-words font-medium">{humanizeOp(event.op)}</span>
              <DecisionBadge event={event} />
            </div>
            <div className="flex w-full flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
              <span>{sourceLabel(event.source)}{event.workspace_id && workspaceNames.get(event.workspace_id) ? ` · ${workspaceNames.get(event.workspace_id)}` : ""}</span>
              <span title={new Date(event.ts).toLocaleString()}>{formatRelative(event.ts)}</span>
            </div>
            {event.path ? <code className="w-full truncate font-mono text-xs">{event.path}</code> : null}
          </button>
          {event.path ? <div className="shrink-0 pr-2"><CopyButton value={event.path} label="Copy path" /></div> : null}
        </article>
      ))}
    </div>
  );
}
