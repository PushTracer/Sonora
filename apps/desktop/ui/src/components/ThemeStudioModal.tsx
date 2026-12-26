import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  Check,
  Copy,
  Download,
  FolderOpen,
  Globe,
  Image as ImageIcon,
  Moon,
  Palette,
  Plus,
  RefreshCw,
  Sliders,
  Sparkles,
  Sun,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import {
  ipcThemeApply,
  ipcThemeCatalogFetch,
  ipcThemeDelete,
  ipcThemeExportJson,
  ipcThemeImportJson,
  ipcThemeInstallFromUrl,
  ipcThemeOpenFolder,
  ipcThemeSaveCustom,
  ipcThemeSourceAdd,
  ipcThemeSourceRemove,
  ipcThemeSourceToggle,
  ipcThemeSourcesList,
  type RemoteThemeCatalogItem,
  type ThemeAppearance,
  type ThemeManifest,
  type ThemePluginSource,
  type ThemeWallpaperKind,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import {
  applyThemeToDocument,
  extractAlpha,
  FALLBACK_THEME,
  parseColorToHex,
  replaceColorAlpha,
  replaceColorWithHex,
} from "../lib/themeRuntime";
import { useThemeStore } from "../store/themeStore";

type StudioTab = "installed" | "studio" | "plugins";

const GRADIENT_PRESETS: Array<{ label: string; css: string }> = [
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

function slugifyId(name: string): string {
  const cleaned = name
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return cleaned || `custom-${Date.now().toString(36)}`;
}

function makeBaseTokensForAppearance(base: ThemeManifest, appearance: ThemeAppearance): ThemeManifest["tokens"] {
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

function downloadJsonFile(filename: string, content: string): void {
  const blob = new Blob([content], { type: "application/json;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

interface ThemeStudioModalProps {
  onNotice: (msg: string) => void;
  onError: (err: unknown) => void;
}

export function ThemeStudioModal({ onNotice, onError }: ThemeStudioModalProps) {
  const open = useThemeStore((s) => s.themeStudioOpen);
  const setOpen = useThemeStore((s) => s.setThemeStudioOpen);
  const activeTheme = useThemeStore((s) => s.activeTheme);
  const installedThemes = useThemeStore((s) => s.installedThemes);
  const setActiveTheme = useThemeStore((s) => s.setActiveTheme);
  const refreshThemes = useThemeStore((s) => s.refreshThemes);

  const [tab, setTab] = useState<StudioTab>("installed");
  const [draft, setDraft] = useState<ThemeManifest>(activeTheme);
  const [previewingDraft, setPreviewingDraft] = useState(false);

  // Plugin market state
  const [sources, setSources] = useState<ThemePluginSource[]>([]);
  const [catalog, setCatalog] = useState<RemoteThemeCatalogItem[]>([]);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [loadingCatalog, setLoadingCatalog] = useState(false);
  const [installingUrl, setInstallingUrl] = useState<string | null>(null);
  const [marketQuery, setMarketQuery] = useState("");
  const [marketFilter, setMarketFilter] = useState<"all" | "dark" | "light">("all");
  const [newSourceName, setNewSourceName] = useState("");
  const [newSourceUrl, setNewSourceUrl] = useState("");
  const [importJsonText, setImportJsonText] = useState("");
  const [showPasteBox, setShowPasteBox] = useState(false);

  const wallpaperInputRef = useRef<HTMLInputElement>(null);
  const jsonFileInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    void refreshThemes();
    setDraft(JSON.parse(JSON.stringify(activeTheme)) as ThemeManifest);
    setPreviewingDraft(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  // Live preview when in Studio tab
  useEffect(() => {
    if (!open) return;
    if (tab === "studio" && previewingDraft) {
      applyThemeToDocument(draft, false);
    }
  }, [open, tab, previewingDraft, draft]);

  const handleClose = () => {
    // Restore active saved theme if user was live-previewing unsaved edits.
    applyThemeToDocument(activeTheme, false);
    setPreviewingDraft(false);
    setOpen(false);
  };

  const loadPluginMarket = async () => {
    setLoadingCatalog(true);
    try {
      const [srcs, cat] = await Promise.all([
        ipcThemeSourcesList(),
        ipcThemeCatalogFetch(),
      ]);
      setSources(srcs);
      setCatalog(cat.items);
      setWarnings(cat.warnings);
    } catch (err) {
      onError(err);
    } finally {
      setLoadingCatalog(false);
    }
  };

  useEffect(() => {
    if (open && tab === "plugins" && catalog.length === 0 && !loadingCatalog) {
      void loadPluginMarket();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, tab]);

  const updateDraft = (fn: (prev: ThemeManifest) => ThemeManifest) => {
    setPreviewingDraft(true);
    setDraft((prev) => fn(prev));
  };

  const handleApply = async (id: string) => {
    try {
      const applied = await ipcThemeApply(id);
      setActiveTheme(applied);
      setPreviewingDraft(false);
      onNotice(`已切换主题：${applied.name}`);
    } catch (err) {
      onError(err);
    }
  };

  const handleCloneToStudio = (theme: ThemeManifest) => {
    const cloned: ThemeManifest = JSON.parse(JSON.stringify(theme)) as ThemeManifest;
    cloned.is_builtin = false;
    cloned.id = `${slugifyId(theme.id)}-remix`;
    cloned.name = `${theme.name} · 自定义`;
    cloned.source_url = null;
    setDraft(cloned);
    setPreviewingDraft(true);
    setTab("studio");
  };

  const handleExport = async (id: string) => {
    try {
      const json = await ipcThemeExportJson(id);
      downloadJsonFile(`${id}.sonora-theme.json`, json);
      try {
        await navigator.clipboard.writeText(json);
        onNotice("已导出 .sonora-theme.json 并复制 JSON 至剪贴板");
      } catch {
        onNotice("已导出 .sonora-theme.json");
      }
    } catch (err) {
      onError(err);
    }
  };

  const handleDelete = async (theme: ThemeManifest) => {
    try {
      const nextActive = await ipcThemeDelete(theme.id);
      setActiveTheme(nextActive);
      await refreshThemes();
      onNotice(`已删除主题「${theme.name}」`);
    } catch (err) {
      onError(err);
    }
  };

  const handleSaveDraft = async () => {
    try {
      const finalManifest: ThemeManifest = {
        ...draft,
        id: draft.is_builtin ? `${slugifyId(draft.name)}-custom` : slugifyId(draft.id || draft.name),
        preview_colors: [
          parseColorToHex(draft.tokens.surface_window),
          parseColorToHex(draft.tokens.accent),
          parseColorToHex(draft.tokens.accent_secondary),
        ],
        is_builtin: false,
      };
      const saved = await ipcThemeSaveCustom(finalManifest, true);
      setActiveTheme(saved);
      setPreviewingDraft(false);
      await refreshThemes();
      setTab("installed");
      onNotice(`已保存并应用自定义主题「${saved.name}」`);
    } catch (err) {
      onError(err);
    }
  };

  const handleExportDraft = () => {
    const payload: ThemeManifest = {
      ...draft,
      id: draft.is_builtin ? `${slugifyId(draft.name)}-custom` : slugifyId(draft.id || draft.name),
      preview_colors: [
        parseColorToHex(draft.tokens.surface_window),
        parseColorToHex(draft.tokens.accent),
        parseColorToHex(draft.tokens.accent_secondary),
      ],
      is_builtin: false,
    };
    downloadJsonFile(`${payload.id}.sonora-theme.json`, JSON.stringify(payload, null, 2));
    onNotice("已导出当前自定义主题文件");
  };

  const handleWallpaperFile = (file: File) => {
    const reader = new FileReader();
    reader.onload = () => {
      const img = new Image();
      img.onload = () => {
        // Resize large wallpapers cleanly to stay well under the 3 MB cap.
        const maxDim = 1600;
        const scale = Math.min(1, maxDim / Math.max(img.width, img.height));
        const canvas = document.createElement("canvas");
        canvas.width = Math.max(1, Math.round(img.width * scale));
        canvas.height = Math.max(1, Math.round(img.height * scale));
        const ctx = canvas.getContext("2d");
        if (!ctx) return;
        ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
        const dataUrl = canvas.toDataURL("image/webp", 0.82);
        updateDraft((prev) => ({
          ...prev,
          wallpaper: {
            ...prev.wallpaper,
            kind: "image",
            value: dataUrl,
          },
        }));
      };
      img.src = String(reader.result);
    };
    reader.readAsDataURL(file);
  };

  const handleImportFile = async (file: File) => {
    try {
      const text = await file.text();
      const imported = await ipcThemeImportJson(text, true);
      setActiveTheme(imported);
      await refreshThemes();
      onNotice(`已导入并应用主题「${imported.name}」`);
    } catch (err) {
      onError(err);
    }
  };

  const handleImportPasted = async () => {
    if (!importJsonText.trim()) return;
    try {
      const imported = await ipcThemeImportJson(importJsonText, true);
      setActiveTheme(imported);
      await refreshThemes();
      setImportJsonText("");
      setShowPasteBox(false);
      onNotice(`已导入并应用主题「${imported.name}」`);
    } catch (err) {
      onError(err);
    }
  };

  const handleInstallCatalogItem = async (item: RemoteThemeCatalogItem) => {
    setInstallingUrl(item.download_url);
    try {
      const installed = await ipcThemeInstallFromUrl(item.download_url, true);
      setActiveTheme(installed);
      await refreshThemes();
      setCatalog((prev) =>
        prev.map((c) => (c.id === item.id ? { ...c, installed: true } : c)),
      );
      onNotice(`已安装并应用社区主题「${installed.name}」`);
    } catch (err) {
      onError(err);
    } finally {
      setInstallingUrl(null);
    }
  };

  const handleAddSource = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newSourceUrl.trim()) return;
    try {
      await ipcThemeSourceAdd(newSourceName.trim() || newSourceUrl.trim(), newSourceUrl.trim());
      setNewSourceName("");
      setNewSourceUrl("");
      onNotice("已添加主题插件源，正在刷新列表…");
      await loadPluginMarket();
    } catch (err) {
      onError(err);
    }
  };

  const filteredCatalog = useMemo(() => {
    const q = marketQuery.trim().toLowerCase();
    return catalog.filter((item) => {
      if (marketFilter !== "all" && item.appearance !== marketFilter) return false;
      if (!q) return true;
      return (
        item.name.toLowerCase().includes(q) ||
        item.description.toLowerCase().includes(q) ||
        item.author.toLowerCase().includes(q) ||
        item.tags.some((t) => t.toLowerCase().includes(q))
      );
    });
  }, [catalog, marketFilter, marketQuery]);

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-md"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          onClick={handleClose}
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.95, y: 14 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.96, y: 8 }}
            transition={SPRING_FLUID}
            onClick={(e) => e.stopPropagation()}
            className="glass-dock flex max-h-[88vh] w-full max-w-4xl flex-col overflow-hidden rounded-3xl"
            style={{ background: "var(--surface-modal)" }}
          >
            {/* Header */}
            <div className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-white/10 px-6 py-4">
              <div className="flex items-center gap-3">
                <div className="sonora-accent-bg flex h-9 w-9 items-center justify-center rounded-xl text-white shadow-lg">
                  <Palette size={18} strokeWidth={1.9} className="sonora-on-accent" />
                </div>
                <div>
                  <h2 className="text-base font-semibold text-white">主题工坊与插件市场</h2>
                  <p className="text-[11px] text-white/48">
                    支持暗色/亮色液态玻璃、自定义色彩与壁纸，以及 GitHub / 第三方主题插件源
                  </p>
                </div>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => void ipcThemeOpenFolder().catch(onError)}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-white/[0.05] px-2.5 py-1.5 text-[11px] text-white/75 transition hover:bg-white/12"
                >
                  <FolderOpen size={13} />
                  主题目录
                </button>
                <button
                  type="button"
                  onClick={handleClose}
                  className="rounded-full p-1.5 text-white/55 transition hover:bg-white/10 hover:text-white"
                  aria-label="关闭主题工坊"
                >
                  <X size={16} />
                </button>
              </div>
            </div>

            {/* Tabs */}
            <div className="flex shrink-0 items-center gap-2 border-b border-white/10 px-6 py-2.5">
              {(
                [
                  { id: "installed", label: "已安装主题", icon: Sparkles },
                  { id: "studio", label: "自定义工坊", icon: Sliders },
                  { id: "plugins", label: "主题插件市场", icon: Globe },
                ] as const
              ).map(({ id, label, icon: Icon }) => {
                const active = tab === id;
                return (
                  <button
                    key={id}
                    type="button"
                    onClick={() => {
                      if (tab === "studio" && id !== "studio") {
                        applyThemeToDocument(activeTheme, false);
                        setPreviewingDraft(false);
                      }
                      setTab(id);
                    }}
                    className={`inline-flex items-center gap-1.5 rounded-xl px-3.5 py-1.5 text-xs font-medium transition ${
                      active
                        ? "sonora-accent-pill"
                        : "text-white/60 hover:bg-white/[0.07] hover:text-white"
                    }`}
                  >
                    <Icon size={13} />
                    {label}
                  </button>
                );
              })}

              {tab === "studio" && previewingDraft && (
                <span className="ml-auto rounded-full border border-amber-400/35 bg-amber-500/15 px-2.5 py-0.5 text-[10px] text-amber-200">
                  正在实时预览（未保存）
                </span>
              )}
            </div>

            {/* Body */}
            <div className="min-h-0 flex-1 overflow-y-auto p-6">
              {tab === "installed" && (
                <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2 lg:grid-cols-3">
                  {installedThemes.map((theme) => {
                    const isActive = theme.id === activeTheme.id;
                    return (
                      <div
                        key={theme.id}
                        className={`glass-card flex flex-col justify-between rounded-2xl p-3.5 transition ${
                          isActive ? "ring-2" : ""
                        }`}
                        style={
                          isActive
                            ? { borderColor: "var(--accent)", boxShadow: "0 0 0 1px var(--accent)" }
                            : undefined
                        }
                      >
                        <div>
                          {/* Preview swatch */}
                          <div
                            className="relative mb-3 flex h-20 flex-col justify-between overflow-hidden rounded-xl border border-white/10 p-2.5"
                            style={{
                              background:
                                theme.wallpaper.kind === "gradient" && theme.wallpaper.value
                                  ? theme.wallpaper.value
                                  : `linear-gradient(135deg, ${theme.preview_colors[0]}, ${theme.preview_colors[1]})`,
                            }}
                          >
                            <div className="flex items-center justify-between">
                              <div className="flex items-center gap-1">
                                {theme.preview_colors.map((c, idx) => (
                                  <span
                                    key={idx}
                                    className="h-2.5 w-2.5 rounded-full border border-white/30"
                                    style={{ background: c }}
                                  />
                                ))}
                              </div>
                              <span
                                className="rounded-full px-1.5 py-0.5 text-[9px] font-medium"
                                style={{
                                  background:
                                    theme.appearance === "light"
                                      ? "rgba(255,255,255,0.8)"
                                      : "rgba(0,0,0,0.45)",
                                  color: theme.appearance === "light" ? "#0f172a" : "#f8fafc",
                                }}
                              >
                                {theme.appearance === "light" ? "亮色" : "暗色"}
                              </span>
                            </div>
                            <div
                              className="h-3.5 w-3/4 rounded-full border border-white/20"
                              style={{ background: theme.tokens.surface_dock }}
                            >
                              <div
                                className="h-full w-1/2 rounded-full"
                                style={{
                                  background: `linear-gradient(90deg, ${theme.tokens.accent}, ${theme.tokens.accent_secondary})`,
                                }}
                              />
                            </div>
                          </div>

                          <div className="flex items-start justify-between gap-2">
                            <div className="min-w-0">
                              <div className="truncate text-sm font-semibold text-white">
                                {theme.name}
                              </div>
                              <div className="mt-0.5 text-[10px] text-white/45">
                                {theme.author} · v{theme.version}
                                {theme.is_builtin ? " · 内置" : " · 插件/自定义"}
                              </div>
                            </div>
                            {isActive && (
                              <span className="inline-flex shrink-0 items-center gap-0.5 rounded-full bg-emerald-500/20 px-2 py-0.5 text-[10px] text-emerald-200">
                                <Check size={10} />
                                当前
                              </span>
                            )}
                          </div>
                          <p className="mt-1.5 line-clamp-2 text-[11px] leading-relaxed text-white/55">
                            {theme.description}
                          </p>
                        </div>

                        <div className="mt-3 flex items-center gap-1.5">
                          <button
                            type="button"
                            onClick={() => void handleApply(theme.id)}
                            disabled={isActive}
                            className="sonora-accent-bg sonora-on-accent flex-1 rounded-lg py-1.5 text-[11px] font-medium text-white transition hover:brightness-110 disabled:opacity-45"
                          >
                            {isActive ? "使用中" : "应用主题"}
                          </button>
                          <button
                            type="button"
                            onClick={() => handleCloneToStudio(theme)}
                            className="rounded-lg border border-white/12 bg-white/[0.05] px-2 py-1.5 text-[11px] text-white/75 transition hover:bg-white/12"
                            title="基于此主题继续自定义"
                          >
                            <Sliders size={12} />
                          </button>
                          <button
                            type="button"
                            onClick={() => void handleExport(theme.id)}
                            className="rounded-lg border border-white/12 bg-white/[0.05] px-2 py-1.5 text-[11px] text-white/75 transition hover:bg-white/12"
                            title="导出 .sonora-theme.json"
                          >
                            <Download size={12} />
                          </button>
                          {!theme.is_builtin && (
                            <button
                              type="button"
                              onClick={() => void handleDelete(theme)}
                              className="rounded-lg border border-rose-400/25 bg-rose-500/10 px-2 py-1.5 text-[11px] text-rose-200 transition hover:bg-rose-500/25"
                              title="删除主题"
                            >
                              <Trash2 size={12} />
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}

              {tab === "studio" && (
                <div className="space-y-5">
                  {/* Meta + appearance */}
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                    <div>
                      <label className="mb-1 block text-[11px] text-white/55">主题名称</label>
                      <input
                        value={draft.name}
                        onChange={(e) =>
                          updateDraft((prev) => ({
                            ...prev,
                            name: e.target.value,
                            id: prev.is_builtin ? slugifyId(e.target.value) : prev.id,
                          }))
                        }
                        className="w-full rounded-xl border border-white/12 bg-white/[0.05] px-3 py-2 text-xs text-white outline-none focus:border-indigo-400"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-[11px] text-white/55">作者署名</label>
                      <input
                        value={draft.author}
                        onChange={(e) => updateDraft((prev) => ({ ...prev, author: e.target.value }))}
                        className="w-full rounded-xl border border-white/12 bg-white/[0.05] px-3 py-2 text-xs text-white outline-none focus:border-indigo-400"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-[11px] text-white/55">基调模式</label>
                      <div className="grid grid-cols-2 gap-1.5">
                        {(["dark", "light"] as ThemeAppearance[]).map((mode) => (
                          <button
                            key={mode}
                            type="button"
                            onClick={() =>
                              updateDraft((prev) => ({
                                ...prev,
                                appearance: mode,
                                tokens: makeBaseTokensForAppearance(prev, mode),
                              }))
                            }
                            className={`inline-flex items-center justify-center gap-1 rounded-xl border py-2 text-xs transition ${
                              draft.appearance === mode
                                ? "sonora-accent-pill"
                                : "border-white/12 bg-white/[0.04] text-white/65 hover:bg-white/10"
                            }`}
                          >
                            {mode === "dark" ? <Moon size={12} /> : <Sun size={12} />}
                            {mode === "dark" ? "暗色玻璃" : "亮色霜雪"}
                          </button>
                        ))}
                      </div>
                    </div>
                  </div>

                  {/* Colors */}
                  <div className="rounded-2xl border border-white/10 bg-white/[0.03] p-4">
                    <h3 className="mb-3 text-xs font-semibold text-white">核心配色与玻璃材质</h3>
                    <div className="grid grid-cols-2 gap-3 sm:grid-cols-3">
                      {(
                        [
                          { label: "主强调色", key: "accent" },
                          { label: "次强调色", key: "accent_secondary" },
                          { label: "主窗底色", key: "surface_window" },
                          { label: "侧栏底色", key: "surface_sidebar" },
                          { label: "胶囊底栏", key: "surface_dock" },
                          { label: "弹窗底色", key: "surface_modal" },
                        ] as const
                      ).map(({ label, key }) => {
                        const val = draft.tokens[key];
                        const hex = parseColorToHex(val, key.startsWith("accent") ? "#6c8bff" : "#161822");
                        return (
                          <label
                            key={key}
                            className="flex items-center justify-between gap-2 rounded-xl border border-white/10 bg-white/[0.04] px-3 py-2 text-xs"
                          >
                            <span className="text-white/75">{label}</span>
                            <div className="flex items-center gap-2">
                              <span className="font-mono text-[10px] text-white/45">{hex}</span>
                              <input
                                type="color"
                                value={hex}
                                onChange={(e) => {
                                  const nextHex = e.target.value;
                                  updateDraft((prev) => ({
                                    ...prev,
                                    tokens: {
                                      ...prev.tokens,
                                      [key]: key.startsWith("accent")
                                        ? nextHex
                                        : replaceColorWithHex(prev.tokens[key], nextHex),
                                    },
                                  }));
                                }}
                                className="h-6 w-7 cursor-pointer rounded border-0 bg-transparent p-0"
                              />
                            </div>
                          </label>
                        );
                      })}
                    </div>

                    <div className="mt-4 grid grid-cols-1 gap-4 sm:grid-cols-3">
                      <div>
                        <div className="mb-1 flex justify-between text-[11px] text-white/65 tabular-nums">
                          <span>窗口不透明度</span>
                          <span>{Math.round(extractAlpha(draft.tokens.surface_window, 0.72) * 100)}%</span>
                        </div>
                        <input
                          type="range"
                          min={0.35}
                          max={0.98}
                          step={0.02}
                          value={extractAlpha(draft.tokens.surface_window, 0.72)}
                          onChange={(e) => {
                            const a = Number(e.target.value);
                            updateDraft((prev) => ({
                              ...prev,
                              tokens: {
                                ...prev.tokens,
                                surface_window: replaceColorAlpha(prev.tokens.surface_window, a),
                              },
                            }));
                          }}
                          className="h-1 w-full cursor-pointer accent-indigo-400"
                        />
                      </div>
                      <div>
                        <div className="mb-1 flex justify-between text-[11px] text-white/65 tabular-nums">
                          <span>毛玻璃模糊半径</span>
                          <span>{draft.tokens.glass_blur_px}px</span>
                        </div>
                        <input
                          type="range"
                          min={0}
                          max={48}
                          step={1}
                          value={draft.tokens.glass_blur_px}
                          onChange={(e) =>
                            updateDraft((prev) => ({
                              ...prev,
                              tokens: { ...prev.tokens, glass_blur_px: Number(e.target.value) },
                            }))
                          }
                          className="h-1 w-full cursor-pointer accent-indigo-400"
                        />
                      </div>
                      <div>
                        <div className="mb-1 flex justify-between text-[11px] text-white/65 tabular-nums">
                          <span>窗口圆角半径</span>
                          <span>{draft.tokens.border_radius_px}px</span>
                        </div>
                        <input
                          type="range"
                          min={0}
                          max={24}
                          step={1}
                          value={draft.tokens.border_radius_px}
                          onChange={(e) =>
                            updateDraft((prev) => ({
                              ...prev,
                              tokens: { ...prev.tokens, border_radius_px: Number(e.target.value) },
                            }))
                          }
                          className="h-1 w-full cursor-pointer accent-indigo-400"
                        />
                      </div>
                    </div>
                  </div>

                  {/* Wallpaper */}
                  <div className="rounded-2xl border border-white/10 bg-white/[0.03] p-4">
                    <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                      <h3 className="text-xs font-semibold text-white">背景壁纸 / 渐变天幕</h3>
                      <div className="flex items-center gap-1.5">
                        {(["none", "gradient", "image"] as ThemeWallpaperKind[]).map((k) => (
                          <button
                            key={k}
                            type="button"
                            onClick={() => {
                              if (k === "image") {
                                wallpaperInputRef.current?.click();
                                return;
                              }
                              updateDraft((prev) => ({
                                ...prev,
                                wallpaper: {
                                  ...prev.wallpaper,
                                  kind: k,
                                  value:
                                    k === "gradient"
                                      ? prev.wallpaper.value.startsWith("data:")
                                        ? GRADIENT_PRESETS[0].css
                                        : prev.wallpaper.value || GRADIENT_PRESETS[0].css
                                      : "",
                                },
                              }));
                            }}
                            className={`inline-flex items-center gap-1 rounded-lg border px-2.5 py-1 text-[11px] transition ${
                              draft.wallpaper.kind === k
                                ? "sonora-accent-pill"
                                : "border-white/12 bg-white/[0.04] text-white/65 hover:bg-white/10"
                            }`}
                          >
                            {k === "image" && <ImageIcon size={11} />}
                            {k === "none" ? "纯玻璃" : k === "gradient" ? "艺术渐变" : "上传图片"}
                          </button>
                        ))}
                        <input
                          ref={wallpaperInputRef}
                          type="file"
                          accept="image/*"
                          className="hidden"
                          onChange={(e) => {
                            const file = e.target.files?.[0];
                            if (file) handleWallpaperFile(file);
                            e.target.value = "";
                          }}
                        />
                      </div>
                    </div>

                    {draft.wallpaper.kind === "gradient" && (
                      <div className="mb-3 grid grid-cols-3 gap-2 sm:grid-cols-6">
                        {GRADIENT_PRESETS.map((g) => (
                          <button
                            key={g.label}
                            type="button"
                            onClick={() =>
                              updateDraft((prev) => ({
                                ...prev,
                                wallpaper: { ...prev.wallpaper, kind: "gradient", value: g.css },
                              }))
                            }
                            className="group relative h-12 overflow-hidden rounded-xl border border-white/15 transition hover:scale-[1.03]"
                            style={{ background: g.css }}
                          >
                            <span className="absolute inset-x-0 bottom-0 bg-black/45 py-0.5 text-[9px] text-white">
                              {g.label}
                            </span>
                          </button>
                        ))}
                      </div>
                    )}

                    {draft.wallpaper.kind !== "none" && (
                      <div className="grid grid-cols-2 gap-4">
                        <div>
                          <div className="mb-1 flex justify-between text-[11px] text-white/65 tabular-nums">
                            <span>壁纸透明度</span>
                            <span>{Math.round(draft.wallpaper.opacity * 100)}%</span>
                          </div>
                          <input
                            type="range"
                            min={0.1}
                            max={1}
                            step={0.05}
                            value={draft.wallpaper.opacity}
                            onChange={(e) =>
                              updateDraft((prev) => ({
                                ...prev,
                                wallpaper: { ...prev.wallpaper, opacity: Number(e.target.value) },
                              }))
                            }
                            className="h-1 w-full cursor-pointer accent-indigo-400"
                          />
                        </div>
                        <div>
                          <div className="mb-1 flex justify-between text-[11px] text-white/65 tabular-nums">
                            <span>壁纸景深模糊</span>
                            <span>{draft.wallpaper.blur_px}px</span>
                          </div>
                          <input
                            type="range"
                            min={0}
                            max={40}
                            step={1}
                            value={draft.wallpaper.blur_px}
                            onChange={(e) =>
                              updateDraft((prev) => ({
                                ...prev,
                                wallpaper: { ...prev.wallpaper, blur_px: Number(e.target.value) },
                              }))
                            }
                            className="h-1 w-full cursor-pointer accent-indigo-400"
                          />
                        </div>
                      </div>
                    )}
                  </div>

                  {/* Custom CSS */}
                  <div className="rounded-2xl border border-white/10 bg-white/[0.03] p-4">
                    <div className="mb-1.5 flex items-center justify-between">
                      <h3 className="text-xs font-semibold text-white">进阶自定义 CSS（可选，自动过滤外链）</h3>
                      <span className="font-mono text-[10px] text-white/40">
                        .glass-dock · .glass-sidebar · --accent
                      </span>
                    </div>
                    <textarea
                      rows={4}
                      value={draft.custom_css ?? ""}
                      onChange={(e) =>
                        updateDraft((prev) => ({ ...prev, custom_css: e.target.value }))
                      }
                      placeholder=".glass-dock { border-radius: 26px; }"
                      className="w-full rounded-xl border border-white/12 bg-black/25 px-3 py-2 font-mono text-[11px] text-white outline-none focus:border-indigo-400"
                    />
                  </div>

                  {/* Studio Actions */}
                  <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                    <button
                      type="button"
                      onClick={() => {
                        setDraft(JSON.parse(JSON.stringify(FALLBACK_THEME)) as ThemeManifest);
                        setPreviewingDraft(true);
                      }}
                      className="rounded-xl border border-white/12 px-3.5 py-2 text-xs text-white/70 hover:bg-white/10"
                    >
                      重置为默认曜石
                    </button>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        onClick={handleExportDraft}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-white/12 bg-white/[0.05] px-3.5 py-2 text-xs text-white/85 hover:bg-white/12"
                      >
                        <Download size={13} />
                        导出主题文件
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleSaveDraft()}
                        className="sonora-accent-bg sonora-on-accent inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold text-white shadow-lg transition hover:brightness-110"
                      >
                        <Check size={14} />
                        保存并应用
                      </button>
                    </div>
                  </div>
                </div>
              )}

              {tab === "plugins" && (
                <div className="space-y-5">
                  {/* Local import bar */}
                  <div className="flex flex-wrap items-center justify-between gap-2 rounded-2xl border border-white/10 bg-white/[0.03] px-4 py-3">
                    <div className="text-xs text-white/70">
                      支持一键导入社区 <code className="rounded bg-white/10 px-1 py-0.5 text-[10px]">.sonora-theme.json</code> 主题文件
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <button
                        type="button"
                        onClick={() => jsonFileInputRef.current?.click()}
                        className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-white/[0.06] px-3 py-1.5 text-[11px] text-white/85 hover:bg-white/12"
                      >
                        <Upload size={12} />
                        导入本地文件
                      </button>
                      <button
                        type="button"
                        onClick={() => setShowPasteBox((v) => !v)}
                        className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-white/[0.06] px-3 py-1.5 text-[11px] text-white/85 hover:bg-white/12"
                      >
                        <Copy size={12} />
                        粘贴 JSON
                      </button>
                      <button
                        type="button"
                        onClick={() => void loadPluginMarket()}
                        className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-white/[0.06] px-3 py-1.5 text-[11px] text-white/85 hover:bg-white/12"
                      >
                        <RefreshCw size={12} className={loadingCatalog ? "animate-spin" : ""} />
                        刷新市场
                      </button>
                      <input
                        ref={jsonFileInputRef}
                        type="file"
                        accept=".json"
                        className="hidden"
                        onChange={(e) => {
                          const file = e.target.files?.[0];
                          if (file) void handleImportFile(file);
                          e.target.value = "";
                        }}
                      />
                    </div>
                  </div>

                  {showPasteBox && (
                    <div className="rounded-2xl border border-white/12 bg-white/[0.04] p-3">
                      <textarea
                        rows={4}
                        value={importJsonText}
                        onChange={(e) => setImportJsonText(e.target.value)}
                        placeholder="在此粘贴 .sonora-theme.json 内容…"
                        className="w-full rounded-lg border border-white/10 bg-black/25 px-3 py-2 font-mono text-[11px] text-white outline-none focus:border-indigo-400"
                      />
                      <div className="mt-2 flex justify-end gap-2">
                        <button
                          type="button"
                          onClick={() => setShowPasteBox(false)}
                          className="rounded-lg px-3 py-1 text-[11px] text-white/60 hover:bg-white/10"
                        >
                          取消
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleImportPasted()}
                          className="sonora-accent-bg sonora-on-accent rounded-lg px-3 py-1 text-[11px] font-medium text-white"
                        >
                          导入并应用
                        </button>
                      </div>
                    </div>
                  )}

                  {warnings.length > 0 && (
                    <div className="rounded-xl border border-amber-400/30 bg-amber-500/10 px-3.5 py-2 text-[11px] text-amber-200">
                      {warnings.join("；")}（已显示内置社区目录预览）
                    </div>
                  )}

                  {/* Search & appearance filter */}
                  <div className="flex flex-wrap items-center gap-2">
                    <input
                      value={marketQuery}
                      onChange={(e) => setMarketQuery(e.target.value)}
                      placeholder="搜索社区主题、作者或标签…"
                      className="min-w-[200px] flex-1 rounded-xl border border-white/12 bg-white/[0.05] px-3 py-1.5 text-xs text-white placeholder-white/40 outline-none focus:border-indigo-400"
                    />
                    {(["all", "dark", "light"] as const).map((f) => (
                      <button
                        key={f}
                        type="button"
                        onClick={() => setMarketFilter(f)}
                        className={`rounded-lg border px-2.5 py-1.5 text-[11px] transition ${
                          marketFilter === f
                            ? "sonora-accent-pill"
                            : "border-white/12 bg-white/[0.04] text-white/65 hover:bg-white/10"
                        }`}
                      >
                        {f === "all" ? "全部" : f === "dark" ? "暗色" : "亮色"}
                      </button>
                    ))}
                  </div>

                  {/* Catalog cards */}
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
                    {loadingCatalog && catalog.length === 0 ? (
                      <div className="col-span-full py-10 text-center text-xs text-white/45">
                        正在从 Rust 后端拉取主题插件目录（自动尝试镜像回退）…
                      </div>
                    ) : filteredCatalog.length === 0 ? (
                      <div className="col-span-full py-8 text-center text-xs text-white/45">
                        暂无匹配的社区主题
                      </div>
                    ) : (
                      filteredCatalog.map((item) => {
                        const busy = installingUrl === item.download_url;
                        return (
                          <div
                            key={`${item.source_id}:${item.id}`}
                            className="glass-card flex flex-col justify-between rounded-2xl p-3.5"
                          >
                            <div>
                              <div
                                className="mb-2.5 flex h-16 items-end justify-between rounded-xl border border-white/10 p-2"
                                style={{
                                  background: `linear-gradient(135deg, ${item.preview_colors[0]} 0%, ${item.preview_colors[1]} 65%, ${item.preview_colors[2]} 100%)`,
                                }}
                              >
                                <div className="flex gap-1">
                                  {item.preview_colors.map((c, idx) => (
                                    <span
                                      key={idx}
                                      className="h-2.5 w-2.5 rounded-full border border-white/40"
                                      style={{ background: c }}
                                    />
                                  ))}
                                </div>
                                <span
                                  className="rounded-full px-1.5 py-0.5 text-[9px]"
                                  style={{
                                    background:
                                      item.appearance === "light"
                                        ? "rgba(255,255,255,0.85)"
                                        : "rgba(0,0,0,0.45)",
                                    color: item.appearance === "light" ? "#0f172a" : "#f8fafc",
                                  }}
                                >
                                  {item.appearance === "light" ? "亮色" : "暗色"}
                                </span>
                              </div>
                              <div className="truncate text-sm font-semibold text-white">
                                {item.name}
                              </div>
                              <div className="mt-0.5 text-[10px] text-white/45">
                                {item.author} · v{item.version}
                              </div>
                              <p className="mt-1 line-clamp-2 text-[11px] text-white/55">
                                {item.description}
                              </p>
                              <div className="mt-2 flex flex-wrap gap-1">
                                {item.tags.map((t) => (
                                  <span
                                    key={t}
                                    className="rounded-md bg-white/[0.08] px-1.5 py-0.5 text-[9px] text-white/60"
                                  >
                                    #{t}
                                  </span>
                                ))}
                              </div>
                            </div>
                            <button
                              type="button"
                              disabled={busy}
                              onClick={() => void handleInstallCatalogItem(item)}
                              className="sonora-accent-bg sonora-on-accent mt-3 w-full rounded-lg py-1.5 text-[11px] font-medium text-white transition hover:brightness-110 disabled:opacity-50"
                            >
                              {busy
                                ? "正在安装…"
                                : item.installed
                                  ? "更新并应用"
                                  : "安装并应用"}
                            </button>
                          </div>
                        );
                      })
                    )}
                  </div>

                  {/* Plugin sources manager */}
                  <div className="rounded-2xl border border-white/10 bg-white/[0.03] p-4">
                    <h3 className="mb-2 text-xs font-semibold text-white">
                      主题插件源管理（支持 GitHub 简写 `owner/repo`、registry.json 或直链）
                    </h3>
                    <div className="mb-3 space-y-1.5">
                      {sources.map((src) => (
                        <div
                          key={src.id}
                          className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-white/[0.07] bg-white/[0.04] px-3 py-2 text-xs"
                        >
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1.5 font-medium text-white/90">
                              <span className="truncate">{src.name}</span>
                              {src.is_official && (
                                <span className="rounded bg-indigo-500/20 px-1.5 py-0.5 text-[9px] text-indigo-200">
                                  官方
                                </span>
                              )}
                            </div>
                            <div className="truncate font-mono text-[10px] text-white/40">
                              {src.url}
                            </div>
                          </div>
                          <div className="flex items-center gap-2">
                            <input
                              type="checkbox"
                              checked={src.enabled}
                              onChange={(e) => {
                                const enabled = e.target.checked;
                                void ipcThemeSourceToggle(src.id, enabled)
                                  .then(() => loadPluginMarket())
                                  .catch(onError);
                              }}
                              className="accent-indigo-400"
                              title="启用/停用该主题源"
                            />
                            {!src.is_official && (
                              <button
                                type="button"
                                onClick={() =>
                                  void ipcThemeSourceRemove(src.id)
                                    .then(() => loadPluginMarket())
                                    .catch(onError)
                                }
                                className="rounded p-1 text-white/45 hover:bg-white/10 hover:text-rose-300"
                                title="移除插件源"
                              >
                                <Trash2 size={12} />
                              </button>
                            )}
                          </div>
                        </div>
                      ))}
                    </div>

                    <form onSubmit={(e) => void handleAddSource(e)} className="flex flex-wrap gap-2">
                      <input
                        value={newSourceName}
                        onChange={(e) => setNewSourceName(e.target.value)}
                        placeholder="源名称（可选）"
                        className="w-36 rounded-lg border border-white/12 bg-white/[0.05] px-2.5 py-1.5 text-xs text-white outline-none focus:border-indigo-400"
                      />
                      <input
                        value={newSourceUrl}
                        onChange={(e) => setNewSourceUrl(e.target.value)}
                        placeholder="owner/repo 或 https://.../registry.json"
                        className="min-w-[200px] flex-1 rounded-lg border border-white/12 bg-white/[0.05] px-2.5 py-1.5 text-xs text-white outline-none focus:border-indigo-400"
                      />
                      <button
                        type="submit"
                        disabled={!newSourceUrl.trim()}
                        className="sonora-accent-bg sonora-on-accent inline-flex items-center gap-1 rounded-lg px-3 py-1.5 text-xs font-medium text-white disabled:opacity-40"
                      >
                        <Plus size={12} />
                        添加源
                      </button>
                    </form>
                  </div>
                </div>
              )}
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
