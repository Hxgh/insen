export const defaults = { theme: "system", language: "system" } as const;

export type ThemeMode = "system" | "light" | "dark";
export type HeaderStyle = "standard" | "compact";
export type CloseBehavior = "tray" | "quit";

export function preferences<T extends Record<string, unknown>>(saved: T, languages: readonly string[]) {
  const source: Record<string, unknown> = saved && typeof saved === "object" && !Array.isArray(saved) ? saved : {};
  const { theme, language } = source;
  return {
    ...(source as Omit<T, "theme" | "language">),
    theme: theme === "light" || theme === "dark" ? theme : defaults.theme,
    language: typeof language === "string" && languages.includes(language) ? language : defaults.language,
  };
}

export function resolveTheme(mode: ThemeMode): "light" | "dark" {
  if (mode === "light" || mode === "dark") return mode;
  return typeof matchMedia === "function" && matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

export function applyTheme(mode: ThemeMode) {
  const root = document.documentElement;
  root.dataset.theme = mode;
  root.classList.toggle("dark", resolveTheme(mode) === "dark");
}

/** Subscribe to operating-system theme changes without forcing a global listener. */
export function watchSystemTheme(onChange: (mode: "light" | "dark") => void): () => void {
  if (typeof matchMedia !== "function") return () => {};
  const media = matchMedia("(prefers-color-scheme: dark)");
  const listener = (event: MediaQueryListEvent) => onChange(event.matches ? "dark" : "light");
  if (typeof media.addEventListener === "function" && typeof media.removeEventListener === "function") {
    media.addEventListener("change", listener);
    return () => media.removeEventListener("change", listener);
  }
  media.addListener?.(listener);
  return () => media.removeListener?.(listener);
}

export function resolveHeaderStyle(
  mode: string | null | undefined,
  fallback: HeaderStyle = "standard",
): HeaderStyle {
  if (mode === "compact" || mode === "standard") return mode;
  return fallback;
}

export function applyHeaderStyle(
  mode: string | null | undefined,
  fallback: HeaderStyle = "standard",
): HeaderStyle {
  const style = resolveHeaderStyle(mode, fallback);
  if (typeof document !== "undefined") {
    document.documentElement.dataset.header = style;
  }
  return style;
}
