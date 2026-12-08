import { useState } from "react";
import { Loader2, ShieldAlert } from "lucide-react";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";

interface Props {
  id: string;
  compact?: boolean;
  checked: boolean;
  disabled?: boolean;
  label: string;
  description: string;
  /** Shown while the toggle is on. */
  onNote?: string;
  /** Defaults to true; safety actions such as Pause must be immediate. */
  confirmEnable?: boolean;
  /** Typed-keyword confirmation required to enable. */
  confirmTitle: string;
  confirmBody: string;
  confirmKeyword: string;
  confirmLabel: string;
  /** Toggling off never asks. */
  onToggle: (next: boolean) => void | Promise<void>;
  /** True while the underlying request is in flight. */
  pending?: boolean;
}

/**
 * A switch for consequential capabilities: enabling goes through a
 * typed-keyword confirmation; disabling is immediate. Shared by the
 * Dashboard and Settings surfaces so the ritual stays identical.
 */
export function RestrictedSwitch({
  id,
  compact = false,
  checked,
  disabled,
  label,
  description,
  onNote,
  confirmEnable = true,
  confirmTitle,
  confirmBody,
  confirmKeyword,
  confirmLabel,
  onToggle,
  pending,
}: Props) {
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [confirmText, setConfirmText] = useState("");

  function requestToggle(next: boolean) {
    if (next && confirmEnable) {
      setConfirmText("");
      setConfirmOpen(true);
    } else {
      void onToggle(next);
    }
  }

  return (
    <div
      className={cn(
        "flex items-start justify-between rounded-lg border",
        compact ? "gap-2 p-2.5" : "gap-4 p-4",
        checked && "border-destructive/40 bg-destructive/5",
      )}
    >
      <div className="min-w-0">
        <Label htmlFor={id} className="text-sm font-semibold">
          {label}
        </Label>
        <p className={cn("mt-0.5 text-muted-foreground",compact?"text-xs":"text-[13px]")}>
          {checked && onNote ? onNote : description}
        </p>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {pending ? <Loader2 aria-hidden="true" className="size-4 animate-spin text-muted-foreground" /> : null}
        <Switch
          id={id}
          checked={checked}
          disabled={disabled || pending}
          onCheckedChange={requestToggle}
        />
      </div>

      {confirmEnable ? <AlertDialog open={confirmOpen} onOpenChange={(o) => { if (!o && !pending) setConfirmOpen(false); }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle className="flex items-center gap-2">
              <ShieldAlert aria-hidden="true" className="size-5 text-destructive" />
              {confirmTitle}
            </AlertDialogTitle>
            <AlertDialogDescription>{confirmBody}</AlertDialogDescription>
          </AlertDialogHeader>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor={`${id}-confirm-input`}>Type {confirmKeyword} to confirm</Label>
            <Input
              id={`${id}-confirm-input`}
              value={confirmText}
              autoFocus
              disabled={pending}
              onChange={(event) => setConfirmText(event.target.value)}
              placeholder={confirmKeyword}
              spellCheck={false}
            />
          </div>
          <AlertDialogFooter>
            <AlertDialogCancel onClick={() => setConfirmOpen(false)} disabled={pending}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                setConfirmOpen(false);
                void onToggle(true);
              }}
              disabled={pending || confirmText !== confirmKeyword}
              className="bg-destructive text-white hover:bg-destructive/90"
            >
              {confirmLabel}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog> : null}
    </div>
  );
}
