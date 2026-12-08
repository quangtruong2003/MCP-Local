import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { progressPercent, progressStageLabel, type UpdateController } from "./use-updater";
import { UpdatePanel } from "@/components/features/settings/update-panel";

function controller(overrides: Partial<UpdateController> = {}): UpdateController {
  return {
    currentVersion: "0.2.2",
    info: null,
    checking: false,
    installing: false,
    progress: null,
    error: null,
    lastCheckedAt: null,
    checkForUpdates: async () => null,
    installUpdate: async () => null,
    ...overrides,
  };
}

describe("updater helpers", () => {
  it("computes bounded percentages and human-readable stage labels", () => {
    expect(progressPercent(null)).toBeNull();
    expect(progressPercent({ stage: "downloading", downloaded_bytes: 50, total_bytes: 200 })).toBe(25);
    expect(progressPercent({ stage: "downloading", downloaded_bytes: 500, total_bytes: 200 })).toBe(100);
    expect(progressPercent({ stage: "downloading", downloaded_bytes: 50, total_bytes: null })).toBeNull();
    expect(progressPercent({ stage: "verifying", downloaded_bytes: 0, total_bytes: null })).toBe(100);
    expect(progressStageLabel("downloading")).toContain("Downloading");
    expect(progressStageLabel("verifying")).toContain("Verifying");
    expect(progressStageLabel("launching")).toContain("Launching");
  });
});

describe("UpdatePanel", () => {
  it("renders up-to-date status cleanly", () => {
    const html = renderToStaticMarkup(
      createElement(UpdatePanel, {
        updater: controller({
          info: {
            current_version: "0.2.2",
            latest_version: "0.2.2",
            update_available: false,
            release_tag: "v0.2.2",
            release_name: "v0.2.2",
            release_notes: null,
            release_url: "https://github.com/quangtruong2003/MCP-Local/releases/tag/v0.2.2",
            published_at: null,
            installer_name: null,
            installer_size: null,
            has_sha256: false,
            can_install_in_app: false,
          },
        }),
        reportError: () => {},
      }),
    );
    expect(html).toContain("v0.2.2");
    expect(html).toContain("You are on the latest version");
    expect(html).not.toContain("Download &amp; install update");
  });

  it("renders update-available details, SHA-256 badge, release notes, and install button", () => {
    const html = renderToStaticMarkup(
      createElement(UpdatePanel, {
        updater: controller({
          info: {
            current_version: "0.2.2",
            latest_version: "0.3.0",
            update_available: true,
            release_tag: "v0.3.0",
            release_name: "Release v0.3.0",
            release_notes: "- Faster startup\n- Reliable link opening",
            release_url: "https://github.com/quangtruong2003/MCP-Local/releases/tag/v0.3.0",
            published_at: "2026-12-08T10:00:00Z",
            installer_name: "Local Workspace MCP Manager_0.3.0_x64-setup.exe",
            installer_size: 18 * 1024 * 1024,
            has_sha256: true,
            can_install_in_app: true,
          },
        }),
        reportError: () => {},
      }),
    );
    expect(html).toContain("v0.3.0 available");
    expect(html).toContain("SHA-256 verified");
    expect(html).toContain("Download &amp; install update");
    expect(html).toContain("Release notes");
    expect(html).toContain("Faster startup");
  });

  it("renders error banner with Retry and Open releases actions", () => {
    const html = renderToStaticMarkup(
      createElement(UpdatePanel, {
        updater: controller({ error: "GitHub API rate limit reached." }),
        reportError: () => {},
      }),
    );
    expect(html).toContain("GitHub API rate limit reached.");
    expect(html).toContain("Retry");
    expect(html).toContain("Open releases");
  });
});
