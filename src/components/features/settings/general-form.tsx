import { useRef, useState } from "react";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import type { AppSettings } from "@/lib/types";

interface Props {
  settings: AppSettings | null;
  /** Persists via api.updateAppSettings; throws propagate for rollback. */
  onSaveSettings: (next: Partial<Omit<AppSettings,"version">>) => Promise<void>;
  reportError: (message: string) => void;
}

interface Flags {
  start_on_launch: boolean;
  launch_on_startup: boolean;
  close_to_tray: boolean;
  start_minimized_to_tray: boolean;
}

const ROWS: ReadonlyArray<{
  key: keyof Flags;
  id: string;
  label: string;
  description: string;
}> = [
  {
    key: "start_on_launch",
    id: "setting-start-tunnel",
    label: "Auto-start tunnel on app launch",
    description: "Starts the local MCP server and Tailscale Funnel connection as soon as the app opens.",
  },
  {
    key: "launch_on_startup",
    id: "setting-launch-startup",
    label: "Start with Windows",
    description: "Registers the app to launch automatically when you sign in to Windows.",
  },
  {
    key: "start_minimized_to_tray",
    id: "setting-start-tray",
    label: "Start minimized to the system tray",
    description:
      "Launches the app hidden in the tray instead of opening a window. Reopen it any time from the tray icon.",
  },
  {
    key: "close_to_tray",
    id: "setting-close-tray",
    label: "Keep running in the system tray when closed",
    description:
      "Closing the window hides it to the tray and keeps the MCP server reachable. Turn off to quit the app instead.",
  },
];

export function GeneralForm({ settings, onSaveSettings, reportError }: Props) {
  const [saving,setSaving]=useState(false);
  const busy=useRef(false);
  async function toggle(key:keyof Flags,next:boolean){
    if(!settings||busy.current)return;
    busy.current=true;setSaving(true);
    try{await onSaveSettings({[key]:next});}
    catch(err){reportError(typeof err==="object"&&err!==null&&"message" in err?String(err.message):String(err));}
    finally{busy.current=false;setSaving(false);}
  }

  return (
    <div role="group" aria-label="General behavior" className="flex flex-col divide-y">
      {ROWS.map((row) => (
        <div key={row.key} className="flex min-h-14 items-center justify-between gap-4 py-2 first:pt-0 last:pb-0">
          <Label htmlFor={row.id} className="min-w-0 flex-col items-start gap-0.5 font-normal">
            <span className="text-sm font-medium">{row.label}</span>
            <span className="text-[13px] text-muted-foreground">{row.description}</span>
          </Label>
          <Switch
            id={row.id}
            checked={settings?.[row.key]??(row.key==="close_to_tray")}
            disabled={!settings||saving}
            onCheckedChange={next => void toggle(row.key,next)}
          />
        </div>
      ))}
    </div>
  );
}
