import { useEffect, useState } from "react";
import {
  Activity,
  Disc3,
  ExternalLink,
  Pause,
  Play,
  Power,
  SkipBack,
  SkipForward,
} from "lucide-react";
import {
  ipcAppQuit,
  ipcPerfMonitorSetOpen,
  ipcPlayerGetSnapshot,
  ipcPlayerNext,
  ipcPlayerPrev,
  ipcPlayerTogglePause,
  ipcSettingsGetAll,
  ipcThemeGetActive,
  ipcWindowHideTrayMenu,
  ipcWindowShowMain,
  sonoraCoverUrl,
  type PlaybackSnapshot,
} from "../lib/ipc";
import {
  applyThemeToDocument,
  hydrateCachedTheme,
  THEME_CACHE_STORAGE_KEY,
} from "../lib/themeRuntime";

/**
 * Unified Apple Liquid Glass tray context popup window (`index.html#tray`).
 */
export function TrayMenuApp() {
  const [snap, setSnap] = useState<PlaybackSnapshot | null>(null);
  const [perfOpen, setPerfOpen] = useState(false);

  const refreshState = () => {
    void ipcPlayerGetSnapshot().then(setSnap);
    void ipcSettingsGetAll()
      .then((s) => setPerfOpen(Boolean(s.perf_monitor_enabled)))
      .catch(() => {});
    void ipcThemeGetActive()
      .then((t) => {
        if (t) applyThemeToDocument(t, false);
      })
      .catch(() => {});
  };

  useEffect(() => {
    hydrateCachedTheme();
    refreshState();

    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void ipcWindowHideTrayMenu();
    };
    const onStorage = (e: StorageEvent) => {
      if (e.key === THEME_CACHE_STORAGE_KEY) hydrateCachedTheme();
    };
    window.addEventListener("focus", refreshState);
    window.addEventListener("keydown", onKey);
    window.addEventListener("storage", onStorage);
    return () => {
      window.removeEventListener("focus", refreshState);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("storage", onStorage);
    };
  }, []);

  const track = snap?.current_track ?? null;
  const isPlaying = snap?.state === "playing" || snap?.state === "buffering";
  const cover = track ? sonoraCoverUrl(track.cover_hash, 256) : null;

  const handleTogglePerf = async () => {
    const next = !perfOpen;
    setPerfOpen(next);
    await ipcPerfMonitorSetOpen(next);
    await ipcWindowHideTrayMenu();
  };

  const primaryTitle = track ? track.part_title || track.title : "Sonora · 未在播放";
  const secondaryMeta = track
    ? track.part_title && track.part_title !== track.title
      ? `${track.owner_name} · ${track.title}`
      : track.owner_name
    : "等待播放";

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-transparent p-0">
      <div
        className="flex h-full w-full flex-col justify-between overflow-hidden rounded-2xl border p-3"
        style={{
          background: "var(--surface-modal)",
          borderColor: "var(--rim-inner)",
          boxShadow: "inset 0 1px 0 rgba(255, 255, 255, 0.08)",
        }}
      >
        {/* Active track card */}
        <div className="flex items-center gap-2.5 rounded-xl border border-white/[0.08] bg-white/[0.05] p-2">
          <div className="flex h-10 w-10 shrink-0 items-center justify-center overflow-hidden rounded-lg bg-gradient-to-br from-indigo-500/35 to-sky-500/20">
            {cover ? (
              <img src={cover} alt="" className="h-full w-full object-cover" />
            ) : (
              <Disc3 size={18} className="text-white/60" />
            )}
          </div>
          <div className="min-w-0 flex-1">
            <div className="truncate text-xs font-semibold text-white/95">
              {primaryTitle}
            </div>
            <div className="mt-0.5 truncate text-[10px] text-white/50">
              {secondaryMeta}
              {snap?.quality ? ` · ${snap.quality.codec_label}` : ""}
            </div>
          </div>
        </div>

        {/* Transport controls */}
        <div className="flex items-center justify-center gap-4 py-1.5">
          <button
            type="button"
            onClick={() => {
              void ipcPlayerPrev();
              window.setTimeout(refreshState, 220);
            }}
            className="rounded-full p-2 text-white/70 transition hover:bg-white/10 hover:text-white"
            aria-label="上一首"
          >
            <SkipBack size={16} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => {
              void ipcPlayerTogglePause();
              window.setTimeout(refreshState, 160);
            }}
            className="flex h-9 w-9 items-center justify-center rounded-full bg-white text-neutral-950 shadow-lg transition hover:scale-105 active:scale-95"
            aria-label={isPlaying ? "暂停" : "播放"}
          >
            {isPlaying ? (
              <Pause size={16} strokeWidth={2.2} />
            ) : (
              <Play size={16} strokeWidth={2.2} className="translate-x-[1px]" />
            )}
          </button>
          <button
            type="button"
            onClick={() => {
              void ipcPlayerNext();
              window.setTimeout(refreshState, 220);
            }}
            className="rounded-full p-2 text-white/70 transition hover:bg-white/10 hover:text-white"
            aria-label="下一首"
          >
            <SkipForward size={16} strokeWidth={1.75} />
          </button>
        </div>

        {/* Menu actions */}
        <div className="space-y-0.5 border-t border-white/10 pt-2 text-xs">
          <button
            type="button"
            onClick={() => void ipcWindowShowMain()}
            className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-white/88 transition hover:bg-white/10 hover:text-white"
          >
            <ExternalLink size={14} strokeWidth={1.75} className="text-indigo-300" />
            <span>打开 Sonora</span>
          </button>
          <button
            type="button"
            onClick={() => void handleTogglePerf()}
            className="flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-left text-white/82 transition hover:bg-white/10 hover:text-white"
          >
            <span className="flex items-center gap-2.5">
              <Activity size={14} strokeWidth={1.75} className="text-emerald-300" />
              <span>性能监控浮窗</span>
            </span>
            <span className="text-[10px] text-white/45">{perfOpen ? "已开启" : "已关闭"}</span>
          </button>
          <button
            type="button"
            onClick={() => void ipcAppQuit()}
            className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-rose-200/90 transition hover:bg-rose-500/20 hover:text-rose-100"
          >
            <Power size={14} strokeWidth={1.75} />
            <span>彻底退出</span>
          </button>
        </div>
      </div>
    </div>
  );
}
