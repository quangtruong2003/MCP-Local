import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Activity, Bot, Copy, Download, FolderOpen, Globe, LayoutDashboard, Link2, Loader2, MousePointer2, PanelLeftClose, PanelLeftOpen, PauseCircle, PlayCircle, Search, Settings as SettingsIcon, ShieldCheck, SlidersHorizontal } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { cn } from "@/lib/utils";
import { VIEW_META, type SettingsTab, type ViewId } from "@/lib/types";
import { Dialog, DialogContent, DialogTitle, DialogDescription } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { PageHeader } from "./page-header";
import { PausedBanner } from "./paused-banner";
import { UnrestrictedBanner } from "./unrestricted-banner";

const TABS: Array<{ id: ViewId; label: string; icon: LucideIcon }> = [
  { id: "dashboard", label: "Dashboard", icon: LayoutDashboard },
  { id: "workspaces", label: "Workspaces", icon: FolderOpen },
  { id: "activity", label: "Activity", icon: Activity },
  { id: "settings", label: "Settings", icon: SettingsIcon },
];

const SETTINGS_SECTIONS: Array<{ tab: SettingsTab; label: string; subtitle: string; icon: LucideIcon }> = [
  { tab: "general", label: "Settings: General", subtitle: "App launch, tray, appearance and backups", icon: SlidersHorizontal },
  { tab: "connection", label: "Settings: Connection", subtitle: "Tailscale hostname, URL rotation and execution bounds", icon: Link2 },
  { tab: "browser", label: "Settings: Browser", subtitle: "Lightpanda WSL2 runtime and automation toggle", icon: Globe },
  { tab: "agent", label: "Settings: Agent", subtitle: "Autonomy mode, screen capture and visual verification", icon: Bot },
  { tab: "computer", label: "Settings: Computer Use", subtitle: "Desktop window targeting and session controls", icon: MousePointer2 },
  { tab: "diagnostics", label: "Settings: Diagnostics", subtitle: "Protocol events, schema drift and sidecar logs", icon: Activity },
];

interface PaletteItem {
  key: string;
  label: string;
  subtitle: string;
  icon: LucideIcon;
  current?: boolean;
  run: () => void;
}

interface Props {
  page: ViewId;
  onNavigate: (p: ViewId, settingsTab?: SettingsTab) => void;
  ready: boolean;
  paused: boolean;
  unrestricted: boolean;
  children: ReactNode;
  workspaceCount: number;
  pausePending: boolean;
  canPause: boolean;
  onPause: (next: boolean) => void;
  onCopyEndpoint?: () => void;
  updateAvailable?: boolean;
  latestVersion?: string | null;
  onCheckUpdates?: () => void;
}

export function AppShell({ page, onNavigate, ready, paused, unrestricted, children, workspaceCount, pausePending, canPause, onPause, onCopyEndpoint, updateAvailable = false, latestVersion = null, onCheckUpdates }: Props) {
  const meta = VIEW_META[page];
  const scrollRef = useRef<HTMLElement>(null);
  const searchTrigger=useRef<HTMLButtonElement>(null);
  const [railCollapsed,setRailCollapsed]=useState(()=>{try{return localStorage.getItem("mcp.navigation.compact")==="true";}catch{return false;}});
  const [palette,setPalette]=useState(false);
  const [query,setQuery]=useState("");
  const [selected,setSelected]=useState(0);

  const items = useMemo<PaletteItem[]>(() => {
    const list: PaletteItem[] = [
      ...TABS.map((t) => ({
        key: `page:${t.id}`,
        label: t.label,
        subtitle: VIEW_META[t.id].subtitle,
        icon: t.icon,
        current: page === t.id,
        run: () => onNavigate(t.id),
      })),
      ...SETTINGS_SECTIONS.map((s) => ({
        key: `settings:${s.tab}`,
        label: s.label,
        subtitle: s.subtitle,
        icon: s.icon,
        run: () => onNavigate("settings", s.tab),
      })),
    ];
    if (canPause && !pausePending) {
      list.push({
        key: "action:pause",
        label: paused ? "Resume MCP access" : "Pause MCP access",
        subtitle: paused
          ? "Allow new ChatGPT tool calls again"
          : "Block new ChatGPT tool calls without disconnecting",
        icon: paused ? PlayCircle : PauseCircle,
        run: () => onPause(!paused),
      });
    }
    if (onCopyEndpoint) {
      list.push({
        key: "action:copy-endpoint",
        label: "Copy MCP endpoint URL",
        subtitle: "Copy the active public endpoint to clipboard",
        icon: Copy,
        run: onCopyEndpoint,
      });
    }
    if (onCheckUpdates) {
      list.push({
        key: "action:check-updates",
        label: updateAvailable && latestVersion ? `Update app to v${latestVersion}` : "Check for updates",
        subtitle: "Inspect GitHub Releases for a newer app version",
        icon: Download,
        run: onCheckUpdates,
      });
    }
    return list;
  }, [page, onNavigate, canPause, pausePending, paused, onPause, onCopyEndpoint, onCheckUpdates, updateAvailable, latestVersion]);

  const matches = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return items;
    return items.filter((item) =>
      `${item.label} ${item.subtitle}`.toLowerCase().includes(needle),
    );
  }, [items, query]);
  const activeIndex = matches.length ? Math.min(selected, matches.length - 1) : 0;

  function toggleRail(){setRailCollapsed(old=>!old);}
  useEffect(()=>{try{localStorage.setItem("mcp.navigation.compact",String(railCollapsed));}catch{}},[railCollapsed]);
  function openPalette(){setQuery("");setSelected(0);setPalette(true);}
  useEffect(()=>{
    function key(e:KeyboardEvent){
      if(e.defaultPrevented||e.isComposing||e.repeat||e.altKey||e.shiftKey||!(e.ctrlKey||e.metaKey)||e.key.toLowerCase()!=="k")return;
      if(document.querySelector('[role="dialog"],[role="alertdialog"]'))return;
      e.preventDefault();openPalette();
    }
    window.addEventListener("keydown",key);
    return()=>window.removeEventListener("keydown",key);
  },[]);
  function choose(item: PaletteItem){setPalette(false);item.run();}

  useEffect(() => { scrollRef.current?.scrollTo({ top: 0, behavior: "instant" }); }, [page]);

  return (
    <div className="app-desktop-shell flex h-dvh flex-col overflow-hidden bg-background">
      <header className="app-desktop-header flex min-h-12 shrink-0 items-center justify-between gap-2 border-b bg-card/60 px-3 sm:px-5">
        <div className="app-brand flex min-w-0 items-center gap-2">
          <div className="grid size-7 shrink-0 place-items-center rounded-md bg-primary/12 text-primary"><LayoutDashboard aria-hidden="true" className="size-4"/></div>
          <span className="truncate text-sm font-semibold tracking-tight">MCP Workspace</span>
        </div>
        <div className="app-global-controls flex shrink-0 items-center gap-2 sm:gap-3">
          {updateAvailable ? (
            <button
              type="button"
              onClick={() => onNavigate("settings", "general")}
              aria-label={latestVersion ? `Update available: v${latestVersion}` : "Update available"}
              className="flex min-h-8 items-center gap-1.5 rounded-md border border-primary/40 bg-primary/10 px-2 text-xs font-medium text-primary hover:bg-primary/15 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Download aria-hidden="true" className="size-3.5 shrink-0" />
              <span className="hidden sm:inline">{latestVersion ? `Update v${latestVersion}` : "Update"}</span>
            </button>
          ) : null}
          <span className="flex items-center gap-1.5 text-xs text-muted-foreground" aria-live="polite"><span aria-hidden="true" className={cn("size-2 rounded-full",paused?"bg-warning":ready?"bg-success":"bg-muted-foreground")}/>{paused?"Paused":ready?"Connected":"Offline"}</span>
          <button type="button" disabled={!canPause||pausePending} onClick={()=>onPause(!paused)} aria-label={paused?"Resume MCP access globally":"Pause MCP access globally"} className="flex min-h-8 items-center gap-1.5 rounded-md border px-2 text-xs font-medium hover:bg-muted disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring">{pausePending?<Loader2 className="size-4 animate-spin" aria-hidden="true"/>:paused?<PlayCircle className="size-4" aria-hidden="true"/>:<PauseCircle className="size-4" aria-hidden="true"/>}<span className="hidden sm:inline">{paused?"Resume":"Pause"}</span></button>
          <button ref={searchTrigger} type="button" aria-label="Quick navigation" aria-keyshortcuts="Control+K Meta+K" onClick={openPalette} className="flex min-h-8 items-center gap-2 rounded-md border px-2 text-xs text-muted-foreground hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"><Search aria-hidden="true" className="size-4"/><kbd className="hidden sm:inline">Ctrl K</kbd></button>
        </div>
      </header>
      <UnrestrictedBanner active={unrestricted} />
      <PausedBanner paused={paused} />
      <div className="app-desktop-body flex min-h-0 flex-1 flex-col min-[1280px]:flex-row">
        <nav aria-label="Primary" data-compact={railCollapsed} className="desktop-navigation shrink-0 border-b bg-card/45 px-2 min-[1280px]:flex min-[1280px]:w-16 min-[1280px]:flex-col min-[1280px]:border-r min-[1280px]:border-b-0 min-[1280px]:py-3">
          <div className="mb-3 hidden items-center justify-end px-1 min-[1440px]:flex">
            <button type="button" onClick={toggleRail} aria-label={railCollapsed?"Expand navigation":"Collapse navigation"} aria-expanded={!railCollapsed} className="grid size-8 place-items-center rounded-md text-muted-foreground hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring">{railCollapsed?<PanelLeftOpen aria-hidden="true" className="size-4"/>:<PanelLeftClose aria-hidden="true" className="size-4"/>}</button>
          </div>
          <ul className="grid grid-cols-4 gap-1 min-[1280px]:flex min-[1280px]:flex-col">
            {TABS.map(({id,label,icon:Icon})=>{const active=page===id;return <li key={id} className="min-w-0">
              <button type="button" aria-current={active?"page":undefined} aria-label={label} title={label} onClick={()=>onNavigate(id)} className={cn("desktop-nav-item relative flex min-h-10 w-full items-center justify-center gap-2 rounded-md px-2 py-2 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring sm:text-sm min-[1280px]:min-h-11",active?"bg-primary/10 text-primary":"text-muted-foreground hover:bg-muted hover:text-foreground")}>
                <Icon aria-hidden="true" className="size-[18px] shrink-0"/>
                <span className="desktop-nav-label">{label}</span>
              </button>
            </li>})}
          </ul>
          <div className="desktop-nav-footer mt-auto hidden flex-col gap-2 px-2 pt-3 text-xs text-muted-foreground min-[1280px]:flex">
            <span className="flex items-center gap-2"><FolderOpen aria-hidden="true" className="size-4 shrink-0"/><span className="desktop-nav-label">{workspaceCount} approved roots</span></span>
            <span className="flex items-center gap-2"><ShieldCheck aria-hidden="true" className={cn("size-4 shrink-0",unrestricted?"text-destructive":"text-success")}/><span className="desktop-nav-label">{unrestricted?"Full access":"Workspace policy"}</span></span>
          </div>
        </nav>
        <main ref={scrollRef} className="app-desktop-main min-h-0 min-w-0 flex-1 overflow-y-auto overscroll-contain">
          <div key={page} className={cn("page-enter mx-auto w-full px-3 py-3 sm:px-5 lg:px-6",page==="dashboard"?"max-w-[1920px]":"max-w-[1500px]")}>
            {page==="dashboard"?<h1 className="mb-3 text-xl font-semibold tracking-tight">Dashboard</h1>:<PageHeader title={meta.title} subtitle={meta.subtitle} />}
            {children}
          </div>
        </main>
      </div>
      <Dialog open={palette} onOpenChange={setPalette}>
        <DialogContent className="max-h-[85dvh] overflow-y-auto gap-3 p-4 sm:p-5" onCloseAutoFocus={e=>{e.preventDefault();searchTrigger.current?.focus();}}>
          <DialogTitle>Quick navigation</DialogTitle>
          <DialogDescription id="quick-nav-hint">Find a page, settings section, or quick action. Arrow keys and Enter navigate; Escape closes.</DialogDescription>
          <Input autoFocus aria-label="Search pages" aria-describedby="quick-nav-hint" placeholder="Search pages, settings, or actions…" value={query} onChange={e=>{setQuery(e.target.value);setSelected(0);}} onKeyDown={e=>{
            if(e.key==="ArrowDown"||e.key==="ArrowUp"){e.preventDefault();setSelected(i=>matches.length?(i+(e.key==="ArrowDown"?1:-1)+matches.length)%matches.length:0);}
            else if(e.key==="Enter"&&matches[activeIndex]){e.preventDefault();choose(matches[activeIndex]);}
          }}/>
          <div className="space-y-1" aria-label="Matching pages">{matches.length?matches.map((item,i)=>{const Icon=item.icon;return <button key={item.key} type="button" onMouseEnter={()=>setSelected(i)} onClick={()=>choose(item)} className={cn("flex w-full items-center gap-3 rounded-md px-3 py-2 text-left focus-visible:ring-2 focus-visible:ring-ring",i===activeIndex?"bg-accent text-accent-foreground":"hover:bg-muted")}><Icon className="size-4 shrink-0" aria-hidden="true"/><span className="min-w-0 flex-1"><span className="block text-sm font-medium">{item.label}</span><span className="block text-xs text-muted-foreground">{item.subtitle}</span></span>{item.current?<span className="text-xs text-muted-foreground">Current</span>:null}</button>;}):<p className="p-3 text-sm text-muted-foreground">No matching pages.</p>}</div>
        </DialogContent>
      </Dialog>
    </div>
  );
}
