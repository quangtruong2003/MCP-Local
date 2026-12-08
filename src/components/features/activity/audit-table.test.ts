import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { AuditCardList, AuditTable } from "./audit-table";
import type { AuditEvent } from "@/api";

const event: AuditEvent = { id: 1, ts: "2026-08-26T00:00:00Z", source: "mcp", op: "read_file", decision: "deny", path: "src/main.ts", workspace_id: "ws" };
const props = { events: [event], workspaceNames: new Map([["ws", "Project Alpha"]]), onOpen: () => {} };

describe("audit interaction semantics", () => {
  it("uses separate details and copy buttons in the narrow layout", () => {
    const markup = renderToStaticMarkup(createElement(AuditCardList, props));
    expect(markup).toContain('aria-label="Open details for Read file"');
    expect(markup).toContain('aria-label="Copy path"');
    expect(markup).toContain("Project Alpha");
    expect(markup).not.toMatch(/<button\b(?:(?!<\/button>)[\s\S])*<button\b/);
  });
  it("keeps table row semantics and a native details button", () => {
    const markup = renderToStaticMarkup(createElement(AuditTable, props));
    expect(markup).not.toMatch(/<tr[^>]*role="button"/);
    expect(markup).toContain('aria-label="Open details for Read file"');
  });
});
