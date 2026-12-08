import { afterEach, describe, expect, it, vi } from "vitest";
import {
  extractSafeUrls,
  installExternalLinkHandler,
  openExternalLink,
  validateExternalUrl,
} from "./external-links";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("validateExternalUrl", () => {
  it("accepts valid https and http URLs and trims surrounding whitespace", () => {
    expect(validateExternalUrl("  https://example.com/docs?q=1#top  ")).toEqual({
      ok: true,
      url: "https://example.com/docs?q=1#top",
    });
    expect(validateExternalUrl("http://127.0.0.1:4173/preview")).toEqual({
      ok: true,
      url: "http://127.0.0.1:4173/preview",
    });
  });

  it("rejects empty or whitespace-only URLs with EMPTY_URL", () => {
    for (const raw of ["", "   \t\n  "]) {
      const res = validateExternalUrl(raw);
      expect(res.ok).toBe(false);
      if (!res.ok) expect(res.code).toBe("EMPTY_URL");
    }
  });

  it("rejects malformed URLs with INVALID_URL", () => {
    for (const raw of ["not a url", "://missing-scheme", "http://"]) {
      const res = validateExternalUrl(raw);
      expect(res.ok).toBe(false);
      if (!res.ok) expect(res.code).toBe("INVALID_URL");
    }
  });

  it("rejects ASCII control characters in URLs with INVALID_URL", () => {
    for (const raw of [
      "ht\ttps://example.com",
      "https://example.com/a\nhttps://evil.com/b",
      "\u0000https://example.com",
      "https://example.com/\u0007bell",
    ]) {
      const res = validateExternalUrl(raw);
      expect(res.ok).toBe(false);
      if (!res.ok) {
        expect(res.code).toBe("INVALID_URL");
        expect(res.message).toMatch(/control characters/i);
      }
    }
  });

  it("blocks unsafe schemes with BLOCKED_SCHEME", () => {
    for (const raw of [
      "javascript:alert(1)",
      "data:text/html,<script>alert(1)</script>",
      "file:///C:/Windows/System32/drivers/etc/hosts",
      "vbscript:msgbox(1)",
      "blob:https://example.com/1234-5678",
    ]) {
      const res = validateExternalUrl(raw);
      expect(res.ok).toBe(false);
      if (!res.ok) {
        expect(res.code).toBe("BLOCKED_SCHEME");
        expect(res.message).toMatch(/Blocked unsafe or unsupported URL scheme/i);
      }
    }
  });
});

describe("openExternalLink", () => {
  it("invokes a custom opener with the normalized URL", async () => {
    const opener = vi.fn(async () => {});
    const opened = await openExternalLink("  https://chatgpt.com/gpts  ", opener);
    expect(opened).toBe("https://chatgpt.com/gpts");
    expect(opener).toHaveBeenCalledTimes(1);
    expect(opener).toHaveBeenCalledWith("https://chatgpt.com/gpts");
  });

  it("rejects blocked URLs before invoking the opener", async () => {
    const opener = vi.fn(async () => {});
    await expect(openExternalLink("javascript:alert(1)", opener)).rejects.toThrow(
      /Blocked unsafe or unsupported URL scheme/,
    );
    expect(opener).not.toHaveBeenCalled();
  });

  it("wraps opener/Tauri scope failures into an actionable error message", async () => {
    const opener = vi.fn(async () => {
      throw new Error("Url not allowed on the configured scope");
    });
    await expect(openExternalLink("https://example.com/path", opener)).rejects.toThrow(
      /Could not open external link \(https:\/\/example\.com\/path\): Url not allowed on the configured scope\. Copy the URL/,
    );
  });

  it("falls back to window.open with noopener,noreferrer outside Tauri", async () => {
    const open = vi.fn(() => ({ closed: false }));
    vi.stubGlobal("window", { open });
    const opened = await openExternalLink("https://example.com");
    expect(opened).toBe("https://example.com/");
    expect(open).toHaveBeenCalledWith("https://example.com/", "_blank", "noopener,noreferrer");
  });

  it("throws an explicit error when window.open returns null (popup blocked)", async () => {
    vi.stubGlobal("window", { open: vi.fn(() => null) });
    await expect(openExternalLink("https://example.com/blocked")).rejects.toThrow(
      /Browser blocked opening https:\/\/example\.com\/blocked/,
    );
  });

  it("throws an explicit error when no browser window opener is available", async () => {
    vi.stubGlobal("window", undefined);
    await expect(openExternalLink("https://example.com/headless")).rejects.toThrow(
      /no browser window opener is available/,
    );
  });
});

describe("extractSafeUrls", () => {
  it("extracts unique safe http(s) URLs from strings and nested objects/arrays", () => {
    const input = [
      "Visit https://example.com/a, and (https://en.wikipedia.org/wiki/Foo_(bar))!",
      {
        origin: "Server at http://127.0.0.1:8080/app; see logs.",
        dup: "https://example.com/a",
        unsafe: ["javascript:alert(1)", "file:///C:/secret.txt", "data:text/plain,hi"],
      },
    ];
    expect(extractSafeUrls(input)).toEqual([
      "https://example.com/a",
      "https://en.wikipedia.org/wiki/Foo_(bar)",
      "http://127.0.0.1:8080/app",
    ]);
  });

  it("handles circular references without looping", () => {
    const node: Record<string, unknown> = { url: "https://example.com/loop" };
    node.self = node;
    expect(extractSafeUrls(node)).toEqual(["https://example.com/loop"]);
  });

  it("extracts URLs followed by prose, multi-line/tab/comma lists, and trailing punctuation", () => {
    expect(extractSafeUrls("https://example.com/login returned 403")).toEqual([
      "https://example.com/login",
    ]);
    expect(extractSafeUrls("https://example.com/a\nhttps://example.com/b")).toEqual([
      "https://example.com/a",
      "https://example.com/b",
    ]);
    expect(extractSafeUrls("https://example.com/a\thttps://example.com/c")).toEqual([
      "https://example.com/a",
      "https://example.com/c",
    ]);
    expect(extractSafeUrls("https://example.com/a, https://example.com/b")).toEqual([
      "https://example.com/a",
      "https://example.com/b",
    ]);
    expect(extractSafeUrls("https://example.com/docs.")).toEqual([
      "https://example.com/docs",
    ]);
  });
});

describe("installExternalLinkHandler", () => {
  class FakeNode {
    parentElement: FakeElement | null = null;
  }

  class FakeElement extends FakeNode {
    attrs = new Map<string, string>();
    tagName: string;
    constructor(tagName: string, attrs: Record<string, string> = {}) {
      super();
      this.tagName = tagName;
      for (const [k, v] of Object.entries(attrs)) this.attrs.set(k, v);
    }
    hasAttribute(name: string) {
      return this.attrs.has(name);
    }
    getAttribute(name: string) {
      return this.attrs.get(name) ?? null;
    }
    closest(selector: string): FakeElement | null {
      const wantsAnchor = selector.includes("a[href]");
      const wantsDataOpen = selector.includes("[data-open-url]");
      let cur: FakeElement | null = this;
      while (cur) {
        if (wantsAnchor && cur.tagName === "A" && cur.attrs.has("href")) return cur;
        if (wantsDataOpen && cur.attrs.has("data-open-url")) return cur;
        cur = cur.parentElement;
      }
      return null;
    }
  }

  function setupFakeDom() {
    const listeners = new Map<string, Set<(e: unknown) => void>>();
    const doc = {
      addEventListener(type: string, fn: (e: unknown) => void) {
        if (!listeners.has(type)) listeners.set(type, new Set());
        listeners.get(type)!.add(fn);
      },
      removeEventListener(type: string, fn: (e: unknown) => void) {
        listeners.get(type)?.delete(fn);
      },
    };
    vi.stubGlobal("Node", FakeNode);
    vi.stubGlobal("Element", FakeElement);
    vi.stubGlobal("document", doc);
    return {
      listeners,
      dispatch(type: string, event: Record<string, unknown>) {
        let prevented = Boolean(event.defaultPrevented);
        const evObj = {
          type,
          button: 0,
          metaKey: false,
          ctrlKey: false,
          shiftKey: false,
          altKey: false,
          ...event,
          get defaultPrevented() {
            return prevented;
          },
          preventDefault() {
            prevented = true;
          },
        };
        for (const fn of listeners.get(type) ?? []) fn(evObj);
        return { prevented };
      },
    };
  }

  it("intercepts primary clicks and middle-click auxclicks on a[href] and reports rejections", async () => {
    const dom = setupFakeDom();
    const anchor = new FakeElement("A", { href: "https://example.com/help" });
    const span = new FakeElement("SPAN");
    span.parentElement = anchor;

    const openFn = vi.fn(async (url: string) => {
      if (url.includes("fail")) throw new Error("scope denied");
    });
    const onError = vi.fn();
    const dispose = installExternalLinkHandler(openFn, onError);

    const clickRes = dom.dispatch("click", { target: span, button: 0 });
    expect(clickRes.prevented).toBe(true);
    await vi.waitFor(() => expect(openFn).toHaveBeenCalledWith("https://example.com/help"));

    const failAnchor = new FakeElement("A", { href: "https://example.com/fail" });
    const auxRes = dom.dispatch("auxclick", { target: failAnchor, button: 1 });
    expect(auxRes.prevented).toBe(true);
    await vi.waitFor(() => expect(onError).toHaveBeenCalledWith("scope denied"));

    dispose();
    expect(dom.listeners.get("click")?.size).toBe(0);
    expect(dom.listeners.get("auxclick")?.size).toBe(0);
  });

  it("ignores #fragment anchors, [download] links, defaultPrevented events, and modified clicks", () => {
    const dom = setupFakeDom();
    const openFn = vi.fn(async () => {});
    const onError = vi.fn();
    const dispose = installExternalLinkHandler(openFn, onError);

    const hashAnchor = new FakeElement("A", { href: "#section-1" });
    expect(dom.dispatch("click", { target: hashAnchor }).prevented).toBe(false);

    const dlAnchor = new FakeElement("A", { href: "https://example.com/file.json", download: "" });
    expect(dom.dispatch("click", { target: dlAnchor }).prevented).toBe(false);

    const extAnchor = new FakeElement("A", { href: "https://example.com/doc" });
    dom.dispatch("click", { target: extAnchor, defaultPrevented: true });
    dom.dispatch("click", { target: extAnchor, ctrlKey: true });
    dom.dispatch("auxclick", { target: extAnchor, button: 2 });

    expect(openFn).not.toHaveBeenCalled();
    expect(onError).not.toHaveBeenCalled();
    dispose();
  });

  it("intercepts empty href=\"\" links and routes errors to onError instead of default navigation", async () => {
    const dom = setupFakeDom();
    const emptyAnchor = new FakeElement("A", { href: "" });
    const openFn = vi.fn(async (raw: string) => openExternalLink(raw));
    const onError = vi.fn();
    const dispose = installExternalLinkHandler(openFn, onError);

    const res = dom.dispatch("click", { target: emptyAnchor, button: 0 });
    expect(res.prevented).toBe(true);
    await vi.waitFor(() => expect(openFn).toHaveBeenCalledWith(""));
    await vi.waitFor(() => expect(onError).toHaveBeenCalledWith("Cannot open an empty URL."));
    dispose();
  });

  it("intercepts [data-open-url] buttons and Ctrl+Click inside Tauri WebView2", async () => {
    const dom = setupFakeDom();
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const btn = new FakeElement("BUTTON", { "data-open-url": "https://chatgpt.com/apps" });
    const icon = new FakeElement("SPAN");
    icon.parentElement = btn;
    const anchor = new FakeElement("A", { href: "https://example.com/ctrl-click" });

    const openFn = vi.fn(async () => {});
    const onError = vi.fn();
    const dispose = installExternalLinkHandler(openFn, onError);

    expect(dom.dispatch("click", { target: icon, button: 0 }).prevented).toBe(true);
    await vi.waitFor(() => expect(openFn).toHaveBeenCalledWith("https://chatgpt.com/apps"));

    expect(dom.dispatch("click", { target: anchor, button: 0, ctrlKey: true }).prevented).toBe(true);
    await vi.waitFor(() => expect(openFn).toHaveBeenCalledWith("https://example.com/ctrl-click"));

    expect(dom.dispatch("click", { target: anchor, button: 0, altKey: true }).prevented).toBe(false);
    expect(onError).not.toHaveBeenCalled();
    dispose();
  });
});
