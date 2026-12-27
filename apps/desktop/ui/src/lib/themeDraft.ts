import type { ThemeAppearance, ThemeManifest } from "./ipc";

export const GRADIENT_PRESETS: Array<{ label: string; css: string }> = [
  {
    label: "极光靛蓝",
    css: "radial-gradient(circle at 18% 12%, rgba(108, 139, 255, 0.25), transparent 46%), radial-gradient(circle at 86% 88%, rgba(56, 189, 248, 0.18), transparent 48%), linear-gradient(135deg, #0b0d14 0%, #111524 100%)",
  },
  {
    label: "樱暮微紫",
    css: "radial-gradient(circle at 20% 18%, rgba(244, 114, 182, 0.26), transparent 46%), radial-gradient(circle at 82% 82%, rgba(192, 132, 252, 0.22), transparent 50%), linear-gradient(140deg, #160e1c 0%, #24162c 100%)",
  },
  {
    label: "晨光霜白",
    css: "radial-gradient(circle at 12% 18%, rgba(79, 70, 229, 0.14), transparent 46%), radial-gradient(circle at 88% 82%, rgba(14, 165, 233, 0.15), transparent 48%), linear-gradient(145deg, #f8fafc 0%, #e7eef8 100%)",
  },
  {
    label: "黑胶琥珀",
    css: "radial-gradient(circle at 22% 16%, rgba(245, 158, 11, 0.22), transparent 44%), radial-gradient(circle at 80% 85%, rgba(251, 146, 60, 0.16), transparent 50%), linear-gradient(150deg, #140f0c 0%, #221811 100%)",
  },
  {
    label: "赛博霓虹",
    css: "radial-gradient(circle at 15% 15%, rgba(244, 63, 94, 0.26), transparent 42%), radial-gradient(circle at 85% 85%, rgba(34, 211, 238, 0.22), transparent 44%), linear-gradient(135deg, #0d0718 0%, #170c29 100%)",
  },
  {
    label: "京都米纸",
    css: "radial-gradient(circle at 16% 18%, rgba(217, 72, 59, 0.12), transparent 45%), radial-gradient(circle at 84% 82%, rgba(59, 91, 219, 0.1), transparent 48%), linear-gradient(145deg, #faf7f2 0%, #eee6d8 100%)",
  },
];

export function slugifyId(name: string): string {
  const cleaned = name
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return cleaned || `custom-${Date.now().toString(36)}`;
}

export function makeBaseTokensForAppearance(base: ThemeManifest, appearance: ThemeAppearance): ThemeManifest["tokens"] {
  if (appearance === "light") {
    return {
      ...base.tokens,
      surface_window: "rgba(244, 247, 252, 0.88)",
      surface_sidebar: "rgba(255, 255, 255, 0.72)",
      surface_card: "rgba(15, 23, 42, 0.045)",
      surface_card_hover: "rgba(15, 23, 42, 0.085)",
      surface_dock: "rgba(255, 255, 255, 0.82)",
      surface_modal: "rgba(248, 250, 252, 0.96)",
      text_primary: "rgba(15, 23, 42, 0.92)",
      text_secondary: "rgba(30, 41, 59, 0.68)",
      text_muted: "rgba(71, 85, 105, 0.56)",
      rim_inner: "rgba(15, 23, 42, 0.11)",
      rim_subtle: "rgba(15, 23, 42, 0.07)",
    };
  }
  return {
    ...base.tokens,
    surface_window: "rgba(14, 15, 22, 0.68)",
    surface_sidebar: "rgba(24, 26, 36, 0.50)",
    surface_card: "rgba(255, 255, 255, 0.055)",
    surface_card_hover: "rgba(255, 255, 255, 0.095)",
    surface_dock: "rgba(22, 24, 34, 0.74)",
    surface_modal: "rgba(20, 22, 32, 0.92)",
    text_primary: "rgba(255, 255, 255, 0.94)",
    text_secondary: "rgba(255, 255, 255, 0.64)",
    text_muted: "rgba(255, 255, 255, 0.42)",
    rim_inner: "rgba(255, 255, 255, 0.12)",
    rim_subtle: "rgba(255, 255, 255, 0.07)",
  };
}

export function downloadJsonFile(filename: string, content: string): void {
  const blob = new Blob([content], { type: "application/json;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}
