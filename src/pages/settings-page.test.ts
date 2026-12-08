import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import SettingsPage, {
  BROWSER_NATIVE_CAPABILITY_COPY,
  REMOVE_RUNTIME_BODY,
  RESET_DATA_BODY,
} from "./settings-page";

describe("native Lightpanda settings copy", () => {
  it("describes exact native parity and session support", () => {
    expect(BROWSER_NATIVE_CAPABILITY_COPY).toEqual([
      "Lightpanda native MCP over a private local HTTP channel",
      "31/31 native MCP tools available when the pinned runtime contract is verified",
      "Native isolated browser sessions are supported",
      "Lightpanda has no graphical rendering or browser screenshots",
    ]);
  });

  it("distinguishes reset from runtime removal for PandaScripts", () => {
    expect(RESET_DATA_BODY).toMatch(/preserv.*PandaScript/i);
    expect(REMOVE_RUNTIME_BODY).toMatch(/remov.*PandaScript/i);
  });
});

describe("SettingsPage requestedTab", () => {
  it("renders the Computer Use section when requestedTab targets computer", () => {
    const html = renderToStaticMarkup(
      createElement(SettingsPage, {
        settings: null,
        connection: null,
        requestedTab: { tab: "computer", seq: 1 },
        onSaveSettings: async () => {},
        onConnectionChanged: () => {},
        reportError: () => {},
      }),
    );
    expect(html).toContain('aria-label="Computer Use"');
    expect(html).toContain('id="computer-use-enabled"');
  });

  it("renders the Connection section when requestedTab targets connection", () => {
    const html = renderToStaticMarkup(
      createElement(SettingsPage, {
        settings: null,
        connection: null,
        requestedTab: { tab: "connection", seq: 2 },
        onSaveSettings: async () => {},
        onConnectionChanged: () => {},
        reportError: () => {},
      }),
    );
    expect(html).toContain("Rotate connection URL");
    expect(html).toContain("Execution bounds");
  });
});
