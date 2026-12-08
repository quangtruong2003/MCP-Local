import { useState } from "react";
import { AlertTriangle, ExternalLink, Eye, EyeOff } from "lucide-react";
import { Button } from "@/components/ui/button";
import { CopyButton } from "@/components/shared/copy-button";

interface Props {
  url: string;
  compact?: boolean;
  label?: string;
  /** Amber caution line rendered under the field. */
  hint?: string;
  /** When provided, an external-link button opens the URL in the browser. */
  onOpen?: () => void;
}

/**
 * The secret-capability-URL field: label + actions on one row, the full URL
 * masked by default; Copy always uses the exact unmodified value,
 * and an optional caution line. Shared by Dashboard, Onboarding and Security.
 */
export function EndpointField({ url, compact = false, label = "Public MCP endpoint", hint, onOpen }: Props) {
  const [revealedFor,setRevealedFor]=useState<string|null>(null);
  const revealed=revealedFor===url;
  let masked="Hidden capability URL";
  try { const parsed=new URL(url); masked=parsed.origin+"/••••••/mcp"; } catch { /* Never render an invalid secret value by default. */ }
  return (
    <div className={compact?"flex flex-col gap-1.5 rounded-md border bg-muted/40 p-2":"flex flex-col gap-2 rounded-md border bg-muted/40 p-3"}>
      <div className="flex items-center justify-between gap-2">
        <span className="text-[13px] font-medium">{label}</span>
        <div className="flex items-center gap-0.5">
          <Button type="button" variant="ghost" size={compact?"icon-sm":"icon"} aria-label={revealed?"Hide endpoint URL":"Reveal endpoint URL"} aria-pressed={revealed} onClick={()=>setRevealedFor(revealed?null:url)}>{revealed?<EyeOff aria-hidden="true"/>:<Eye aria-hidden="true"/>}</Button>
          <CopyButton value={url} label="Copy endpoint URL" />
          {onOpen ? (
            <Button type="button" variant="ghost" size={compact?"icon-sm":"icon"} aria-label="Open endpoint in browser" onClick={onOpen}>
              <ExternalLink aria-hidden="true" />
            </Button>
          ) : null}
        </div>
      </div>
      <code className="block break-all rounded-sm border bg-background px-2 py-1.5 font-mono text-xs select-all">
        {revealed?url:masked}
      </code>
      {hint ? (
        <p className={compact?"flex items-start gap-1.5 text-xs text-warning":"flex items-start gap-1.5 text-[13px] text-warning"}>
          <AlertTriangle aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" />
          {hint}
        </p>
      ) : null}
    </div>
  );
}
