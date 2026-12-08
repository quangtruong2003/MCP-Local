import { openUrl } from "@tauri-apps/plugin-opener";

export type ExternalUrlErrorCode = "EMPTY_URL" | "INVALID_URL" | "BLOCKED_SCHEME";

export type ExternalUrlValidation =
  | { ok: true; url: string }
  | { ok: false; code: ExternalUrlErrorCode; message: string };

const HTTP_URL_PATTERN = /https?:\/\/[^\s<>"'`]+/gi;

function hasTauriInternals(): boolean {
  return (
    typeof window !== "undefined" &&
    Boolean((window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__)
  );
}

function errorMessageOf(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  if (err && typeof err === "object" && "message" in err && typeof (err as { message: unknown }).message === "string") {
    return (err as { message: string }).message;
  }
  return String(err);
}

/**
 * Validates that a candidate external URL is non-empty, syntactically valid,
 * and strictly uses `http:` or `https:`.
 */
export function validateExternalUrl(raw: string): ExternalUrlValidation {
  const trimmed = typeof raw === "string" ? raw.trim() : "";
  if (!trimmed) {
    return {
      ok: false,
      code: "EMPTY_URL",
      message: "Cannot open an empty URL.",
    };
  }

  if (/[\u0000-\u001f\u007f]/.test(trimmed)) {
    return {
      ok: false,
      code: "INVALID_URL",
      message: "URL contains invalid control characters.",
    };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return {
      ok: false,
      code: "INVALID_URL",
      message: "The link is not a valid http(s) URL.",
    };
  }

  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return {
      ok: false,
      code: "BLOCKED_SCHEME",
      message: `Blocked unsafe or unsupported URL scheme "${parsed.protocol}" — only http: and https: links can be opened.`,
    };
  }

  if (!parsed.hostname) {
    return {
      ok: false,
      code: "INVALID_URL",
      message: "The link is missing a valid hostname.",
    };
  }

  return { ok: true, url: parsed.toString() };
}

/**
 * Validates and opens an external `http(s)` URL using either a supplied opener,
 * the Tauri opener plugin when Tauri IPC is active, or `window.open` fallback.
 */
export async function openExternalLink(
  raw: string,
  opener?: (url: string) => Promise<void>,
): Promise<string> {
  const validation = validateExternalUrl(raw);
  if (!validation.ok) {
    throw new Error(validation.message);
  }

  const url = validation.url;

  if (opener) {
    try {
      await opener(url);
      return url;
    } catch (err) {
      const detail = errorMessageOf(err);
      throw new Error(
        `Could not open external link (${url}): ${detail}. Copy the URL and open it in your browser manually.`,
      );
    }
  }

  if (hasTauriInternals()) {
    try {
      await openUrl(url);
      return url;
    } catch (err) {
      const detail = errorMessageOf(err);
      throw new Error(
        `Could not open external link (${url}): ${detail}. Copy the URL and open it in your browser manually.`,
      );
    }
  }

  if (typeof window === "undefined" || typeof window.open !== "function") {
    throw new Error(
      `Cannot open external link (${url}): no browser window opener is available. Copy the URL manually.`,
    );
  }

  const opened = window.open(url, "_blank", "noopener,noreferrer");
  if (opened === null) {
    throw new Error(
      `Browser blocked opening ${url}. Allow popups for this app or copy the URL manually.`,
    );
  }

  return url;
}

function trimTrailingUrlPunctuation(candidate: string): string {
  let value = candidate;
  while (value.length > 0) {
    const last = value[value.length - 1];
    if (".,;:!?'\"`".includes(last)) {
      value = value.slice(0, -1);
      continue;
    }
    if (last === ")") {
      const opens = (value.match(/\(/g) ?? []).length;
      const closes = (value.match(/\)/g) ?? []).length;
      if (closes > opens) {
        value = value.slice(0, -1);
        continue;
      }
    }
    if (last === "]") {
      const opens = (value.match(/\[/g) ?? []).length;
      const closes = (value.match(/\]/g) ?? []).length;
      if (closes > opens) {
        value = value.slice(0, -1);
        continue;
      }
    }
    if (last === "}") {
      const opens = (value.match(/\{/g) ?? []).length;
      const closes = (value.match(/\}/g) ?? []).length;
      if (closes > opens) {
        value = value.slice(0, -1);
        continue;
      }
    }
    break;
  }
  return value;
}

/**
 * Extracts unique validated `http(s)` URLs from strings or nested JSON metadata,
 * stripping trailing punctuation while ignoring unsafe schemes.
 */
export function extractSafeUrls(input: unknown): string[] {
  const urls = new Set<string>();
  const seenObjects = new Set<object>();

  function collectFromString(text: string): void {
    const matches = text.match(HTTP_URL_PATTERN);
    if (!matches) return;
    for (const match of matches) {
      const cleaned = trimTrailingUrlPunctuation(match);
      const checked = validateExternalUrl(cleaned);
      if (checked.ok) {
        urls.add(checked.url);
      }
    }
  }

  function visit(value: unknown, depth: number): void {
    if (value === null || value === undefined || depth > 16) return;
    if (typeof value === "string") {
      collectFromString(value);
      return;
    }
    if (typeof value !== "object") return;
    if (seenObjects.has(value)) return;
    seenObjects.add(value);

    if (Array.isArray(value)) {
      for (const item of value) {
        visit(item, depth + 1);
      }
      return;
    }

    for (const entry of Object.values(value)) {
      visit(entry, depth + 1);
    }
  }

  visit(input, 0);
  return Array.from(urls);
}

/**
 * Installs a delegated document click & middle-click (`auxclick`) interceptor
 * for `a[href]` links and `[data-open-url]` buttons, ignoring pure `#fragment`
 * anchors and `[download]` links. Inside Tauri WebView2 (which has no tab bar),
 * Ctrl/Cmd/Shift+Click on external triggers also routes to the system browser.
 */
export function installExternalLinkHandler(
  openFn: (url: string) => Promise<unknown>,
  onError: (message: string) => void,
): () => void {
  if (typeof document === "undefined") {
    return () => {};
  }

  const handleEvent = (event: MouseEvent): void => {
    if (event.defaultPrevented) return;
    if (event.type === "click") {
      if (event.button !== 0 || event.altKey) return;
      const modified = event.metaKey || event.ctrlKey || event.shiftKey;
      if (modified && !hasTauriInternals()) return;
    } else if (event.type === "auxclick") {
      if (event.button !== 1) return;
    } else {
      return;
    }

    const target =
      event.target instanceof Element
        ? event.target
        : event.target instanceof Node
          ? event.target.parentElement
          : null;
    const trigger = target?.closest("a[href], [data-open-url]");
    if (!trigger) return;

    const rawUrl = trigger.hasAttribute("data-open-url")
      ? trigger.getAttribute("data-open-url")
      : !trigger.hasAttribute("download")
        ? trigger.getAttribute("href")
        : null;
    if (rawUrl === null) return;
    if (!trigger.hasAttribute("data-open-url") && rawUrl.trim().startsWith("#")) return;

    event.preventDefault();
    void Promise.resolve()
      .then(() => openFn(rawUrl))
      .catch((err: unknown) => {
        onError(errorMessageOf(err));
      });
  };

  document.addEventListener("click", handleEvent);
  document.addEventListener("auxclick", handleEvent);

  return () => {
    document.removeEventListener("click", handleEvent);
    document.removeEventListener("auxclick", handleEvent);
  };
}
