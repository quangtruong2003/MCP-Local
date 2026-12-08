import { ShieldAlert } from "lucide-react";

/** Global danger strip shown while unrestricted MCP access is on. */
export function UnrestrictedBanner({ active }: { active: boolean }) {
  if (!active) return null;
  return (
    <div
      role="alert"
      className="flex items-center gap-2 border-b bg-destructive/15 px-4 py-1.5 text-xs font-medium text-destructive"
    >
      <ShieldAlert aria-hidden="true" className="size-4 shrink-0" />
      <span>
        Full access is ON — workspace and execution safeguards are bypassed; execution limits are raised. Pause blocks new calls.
      </span>
    </div>
  );
}
