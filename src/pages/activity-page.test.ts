import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import ActivityPage, { matchesFilter, matchesQuery, matchesWorkspace } from "./activity-page";
import type { AuditEvent } from "../api";
import type { Workspace } from "@/lib/types";

function ev(overrides: Partial<AuditEvent>): AuditEvent {
  return {
    id: 1,
    ts: "2026-08-26T00:00:00Z",
    source: "mcp",
    op: "read_file",
    decision: "allow",
    ...overrides,
  };
}

describe("activity filter tabs", () => {
  it("blocked shows deny rows and errors does not claim them", () => {
    const denied = ev({ decision: "deny", error_code: "access_denied" });
    expect(matchesFilter(denied, "blocked")).toBe(true);
    expect(matchesFilter(denied, "errors")).toBe(false);
  });

  it("errors shows only rows whose decision is error", () => {
    const failed = ev({ decision: "error", error_code: "io_error" });
    expect(matchesFilter(failed, "errors")).toBe(true);
    expect(matchesFilter(failed, "blocked")).toBe(false);
    expect(matchesFilter(failed, "allowed")).toBe(false);
  });

  it("an error decision counts as an error even without an error_code", () => {
    const failed = ev({ decision: "error", error_code: null });
    expect(matchesFilter(failed, "errors")).toBe(true);
  });

  it("allowed shows allow rows", () => {
    expect(matchesFilter(ev({ decision: "allow" }), "allowed")).toBe(true);
    expect(matchesFilter(ev({ decision: "allow" }), "blocked")).toBe(false);
    expect(matchesFilter(ev({ decision: "allow" }), "errors")).toBe(false);
  });

  it("all shows every row", () => {
    for (const decision of ["allow", "deny", "error"]) {
      expect(matchesFilter(ev({ decision }), "all")).toBe(true);
    }
  });
});

describe("activity search", () => {
  it("matches words across operation, workspace and source regardless of case", () => {
    expect(matchesQuery(ev({ op: "read_file" }), " READ file chatGPT project ", "Project Alpha")).toBe(true);
  });
  it("requires all search terms", () => {
    expect(matchesQuery(ev({ op: "read_file" }), "read missing")).toBe(false);
  });
  it("matches paths and error codes", () => {
    expect(matchesQuery(ev({ path: "src/main.ts", error_code: "io_error" }), "main.ts io_error")).toBe(true);
  });
  it("does not search hidden detail payloads", () => {
    expect(matchesQuery(ev({ detail: { token: "hidden-value" } }), "hidden-value")).toBe(false);
  });
  it("accepts empty or whitespace-only queries", () => {
    expect(matchesQuery(ev({}), "   ")).toBe(true);
  });
});

describe("activity workspace filter", () => {
  it("matches all events when workspace filter is empty and isolates matching workspace ids", () => {
    const wsA = ev({ id: 1, workspace_id: "ws-a" });
    const wsB = ev({ id: 2, workspace_id: "ws-b" });
    const globalEv = ev({ id: 3, workspace_id: undefined });

    expect(matchesWorkspace(wsA, "")).toBe(true);
    expect(matchesWorkspace(wsB, "")).toBe(true);
    expect(matchesWorkspace(globalEv, "")).toBe(true);

    expect(matchesWorkspace(wsA, "ws-a")).toBe(true);
    expect(matchesWorkspace(wsB, "ws-a")).toBe(false);
    expect(matchesWorkspace(globalEv, "ws-a")).toBe(false);
  });

  it("renders workspace filter options in ActivityPage", () => {
    const workspaces: Workspace[] = [
      {
        id: "ws-1",
        name: "Project Alpha",
        root_path: "D:/alpha",
        can_read: true,
        can_write: false,
        can_execute: false,
        execution_mode: "approved_commands",
        created_at: "2026-08-26T00:00:00Z",
        updated_at: "2026-08-26T00:00:00Z",
      },
    ];
    const html = renderToStaticMarkup(
      createElement(ActivityPage, {
        auditEvents: [ev({ id: 1, workspace_id: "ws-1" })],
        workspaces,
        onRefresh: async () => {},
        reportError: () => {},
      }),
    );
    expect(html).toContain('aria-label="Filter by workspace"');
    expect(html).toContain("All workspaces");
    expect(html).toContain("Project Alpha");
  });
});
