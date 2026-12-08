import { createContext, useContext, useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import type { ThemePreference } from "@/lib/types";

interface ThemeContextValue {
  theme: ThemePreference;
  resolvedTheme: "light" | "dark";
  setTheme: (t: ThemePreference) => void;
}

const ThemeContext = createContext<ThemeContextValue | null>(null);

function systemPrefersDark(): boolean {
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

export function ThemeProvider({ initialTheme, onThemeChange, children }: {
  initialTheme: ThemePreference;
  onThemeChange: (t: ThemePreference) => void;
  children: ReactNode;
}) {
  // The saved setting is authoritative. A failed save cannot leave an
  // optimistic theme selected indefinitely; successful changes repaint once.
  const theme=initialTheme;
  const [systemDark, setSystemDark] = useState(systemPrefersDark);

  // Keep React consumers (including toasts) in sync with the OS preference.
  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const update = () => setSystemDark(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  const resolvedTheme = theme === "dark" || (theme === "system" && systemDark) ? "dark" : "light";
  useEffect(() => {
    document.documentElement.classList.toggle("dark", resolvedTheme === "dark");
  }, [resolvedTheme]);

  const value = useMemo<ThemeContextValue>(() => ({
    theme,
    resolvedTheme,
    setTheme: (next) => { onThemeChange(next); },
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }), [theme, resolvedTheme, onThemeChange]);

  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

export function useTheme(): ThemeContextValue {
  const ctx = useContext(ThemeContext);
  if (!ctx) throw new Error("useTheme must be used within ThemeProvider");
  return ctx;
}
