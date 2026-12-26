import type { ThemeManifest } from "./ipc";

const THEME_CACHE_KEY = "sonora.activeTheme.v1";
const CUSTOM_CSS_STYLE_ID = "sonora-theme-custom-css";

export const FALLBACK_THEME: ThemeManifest = {
  schema_version: 1,
  id: "obsidian-glass",
  name: "曜石液态玻璃",
  author: "Sonora",
  version: "1.0.0",
  description: "经典暗夜曜石毛玻璃与靛蓝高光",
  appearance: "dark",
  preview_colors: ["#0e0f16", "#6c8bff", "#38bdf8"],
  tokens: {
    accent: "#6c8bff",
    accent_secondary: "#38bdf8",
    surface_window: "rgba(14, 15, 22, 0.68)",
    surface_sidebar: "rgba(24, 26, 36, 0.50)",
    surface_card: "rgba(255, 255, 255, 0.055)",
    surface_card_hover: "rgba(255, 255, 255, 0.095)",
    surface_dock: "rgba(22, 24, 34, 0.72)",
    surface_modal: "rgba(20, 22, 32, 0.90)",
    text_primary: "rgba(255, 255, 255, 0.94)",
    text_secondary: "rgba(255, 255, 255, 0.64)",
    text_muted: "rgba(255, 255, 255, 0.42)",
    rim_inner: "rgba(255, 255, 255, 0.12)",
    rim_subtle: "rgba(255, 255, 255, 0.07)",
    glass_blur_px: 28,
    border_radius_px: 14,
  },
  wallpaper: {
    kind: "gradient",
    value:
      "radial-gradient(circle at 18% 12%, rgba(108, 139, 255, 0.22), transparent 46%), radial-gradient(circle at 86% 88%, rgba(56, 189, 248, 0.16), transparent 48%), linear-gradient(135deg, #0b0d14 0%, #111524 100%)",
    opacity: 0.9,
    blur_px: 0,
  },
  custom_css: null,
  source_url: null,
  tags: ["默认", "暗色"],
  is_builtin: true,
};

function hexToRgba(hex: string, alpha: number): string | null {
  const clean = hex.trim().replace("#", "");
  if (clean.length === 3) {
    const r = parseInt(clean[0] + clean[0], 16);
    const g = parseInt(clean[1] + clean[1], 16);
    const b = parseInt(clean[2] + clean[2], 16);
    if ([r, g, b].some(Number.isNaN)) return null;
    return `rgba(${r}, ${g}, ${b}, ${alpha})`;
  }
  if (clean.length === 6) {
    const r = parseInt(clean.slice(0, 2), 16);
    const g = parseInt(clean.slice(2, 4), 16);
    const b = parseInt(clean.slice(4, 6), 16);
    if ([r, g, b].some(Number.isNaN)) return null;
    return `rgba(${r}, ${g}, ${b}, ${alpha})`;
  }
  return null;
}

function clientSanitizeCss(css: string): string {
  const forbidden = [
    "@import",
    "url(http:",
    "url(https:",
    "url(\"http",
    "url('http",
    "url(//",
    "url(\"//",
    "url('//",
    "expression(",
    "javascript:",
  ];
  return css
    .split(/\r?\n/)
    .filter((line) => {
      const compact = line.replace(/\s+/g, "").toLowerCase();
      return !forbidden.some((p) => compact.includes(p));
    })
    .join("\n")
    .slice(0, 32768);
}

/**
 * Applies a ThemeManifest directly onto `:root` CSS variables, `data-theme`,
 * and an isolated custom `<style>` tag. Also caches it to `localStorage` so
 * secondary windows (`tray-menu`, `perf-monitor`) sync with zero flash.
 */
export function applyThemeToDocument(theme: ThemeManifest, persistCache = true): void {
  const root = document.documentElement;
  const t = theme.tokens;

  root.dataset.theme = theme.appearance === "light" ? "light" : "dark";
  root.style.setProperty("--accent", t.accent);
  root.style.setProperty("--accent-secondary", t.accent_secondary);
  root.style.setProperty("--accent-soft", hexToRgba(t.accent, 0.2) ?? "rgba(108, 139, 255, 0.2)");
  root.style.setProperty("--accent-border", hexToRgba(t.accent, 0.42) ?? "rgba(108, 139, 255, 0.42)");
  root.style.setProperty("--surface-window", t.surface_window);
  root.style.setProperty("--surface-sidebar", t.surface_sidebar);
  root.style.setProperty("--surface-card", t.surface_card);
  root.style.setProperty("--surface-card-hover", t.surface_card_hover);
  root.style.setProperty("--surface-dock", t.surface_dock);
  root.style.setProperty("--surface-modal", t.surface_modal);
  root.style.setProperty("--text-primary", t.text_primary);
  root.style.setProperty("--text-secondary", t.text_secondary);
  root.style.setProperty("--text-muted", t.text_muted);
  root.style.setProperty("--rim-inner", t.rim_inner);
  root.style.setProperty("--rim-subtle", t.rim_subtle);
  root.style.setProperty("--glass-blur", `${Math.max(0, Math.min(64, t.glass_blur_px ?? 28))}px`);
  root.style.setProperty("--radius-shell", `${Math.max(0, Math.min(28, t.border_radius_px ?? 14))}px`);

  let styleEl = document.getElementById(CUSTOM_CSS_STYLE_ID) as HTMLStyleElement | null;
  const cleaned = theme.custom_css ? clientSanitizeCss(theme.custom_css).trim() : "";
  if (cleaned) {
    if (!styleEl) {
      styleEl = document.createElement("style");
      styleEl.id = CUSTOM_CSS_STYLE_ID;
      document.head.appendChild(styleEl);
    }
    styleEl.textContent = cleaned;
  } else if (styleEl) {
    styleEl.remove();
  }

  if (persistCache) {
    try {
      // Omit huge base64 images from localStorage cache used by tray/perf windows.
      const lightweight: ThemeManifest =
        theme.wallpaper.kind === "image" && theme.wallpaper.value.length > 65536
          ? { ...theme, wallpaper: { ...theme.wallpaper, kind: "none", value: "" } }
          : theme;
      localStorage.setItem(THEME_CACHE_KEY, JSON.stringify(lightweight));
    } catch {
      // Ignore quota errors
    }
  }
}

export function hydrateCachedTheme(): ThemeManifest {
  try {
    const raw = localStorage.getItem(THEME_CACHE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as ThemeManifest;
      if (parsed && parsed.tokens && parsed.id) {
        applyThemeToDocument(parsed, false);
        return parsed;
      }
    }
  } catch {
    // Ignore malformed cache
  }
  applyThemeToDocument(FALLBACK_THEME, false);
  return FALLBACK_THEME;
}

export function parseColorToHex(color: string, fallback = "#161822"): string {
  const c = color.trim();
  if (/^#[0-9a-fA-F]{6}$/.test(c)) return c;
  if (/^#[0-9a-fA-F]{3}$/.test(c)) {
    return `#${c[1]}${c[1]}${c[2]}${c[2]}${c[3]}${c[3]}`;
  }
  const m = c.match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i);
  if (m) {
    const r = Math.min(255, Number(m[1])).toString(16).padStart(2, "0");
    const g = Math.min(255, Number(m[2])).toString(16).padStart(2, "0");
    const b = Math.min(255, Number(m[3])).toString(16).padStart(2, "0");
    return `#${r}${g}${b}`;
  }
  return fallback;
}

export function replaceColorWithHex(original: string, hex: string, defaultAlpha = 0.72): string {
  const m = original.trim().match(/rgba?\([^,]+,[^,]+,[^,]+,\s*([\d.]+)\s*\)/i);
  const alpha = m ? Math.min(1, Math.max(0.02, Number(m[1]))) : defaultAlpha;
  return hexToRgba(hex, alpha) ?? hex;
}

export function replaceColorAlpha(original: string, alpha: number): string {
  const hex = parseColorToHex(original);
  return hexToRgba(hex, Math.min(1, Math.max(0.02, alpha))) ?? original;
}

export function extractAlpha(color: string, fallback = 0.72): number {
  const m = color.trim().match(/rgba?\([^,]+,[^,]+,[^,]+,\s*([\d.]+)\s*\)/i);
  return m ? Math.min(1, Math.max(0, Number(m[1]))) : fallback;
}

export const THEME_CACHE_STORAGE_KEY = THEME_CACHE_KEY;
