import { lyricsVisible, toggleDesktopLyrics } from "../lib/desktop";
import { useEffect, useRef, useState } from "react";
import {
  Activity,
  AlertCircle,
  Disc3,
  ExternalLink,
  Loader2,
  Captions,
  Pause,
  Play,
  Power,
  RotateCcw,
  SkipBack,
  SkipForward,
} from "lucide-react";
import {
  ipcAppQuit,
  ipcPerfMonitorSetOpen,
  ipcPlayerGetDeviceStatus,
  ipcPlayerGetSnapshot,
  ipcPlayerNext,
  ipcPlayerPrev,
  ipcPlayerRetry,
  ipcPlayerTogglePause,
  ipcPerfMonitorEnabled,
  ipcThemeGetActive,
  ipcWindowHideTrayMenu,
  ipcWindowShowMain,
  sonoraCoverUrl,
  startSyncEventStream,
  type AudioDeviceStatus,
  type PlaybackSnapshot,
} from "../lib/ipc";
import {
  applyThemeToDocument,
  hydrateCachedTheme,
  THEME_CACHE_STORAGE_KEY,
} from "../lib/themeRuntime";

/**
 * Unified Apple Liquid Glass tray context popup window (`index.html#tray`).
 * Subscribes to live SyncEvents so tray, main window, and SMTC stay instantaneously synchronized (A05).
 */
export function TrayMenuApp() {
  const [snap, setSnap] = useState<PlaybackSnapshot | null>(null);
  const [deviceStatus, setDeviceStatus] = useState<AudioDeviceStatus | null>(null);
  const [perfOpen, setPerfOpen] = useState(false);

  const [lyricsOpen, setLyricsOpen] = useState(false);
  const [lyricsError, setLyricsError] = useState(false);
  const busy = useRef(false);
  const visibilityRequest = useRef(0);
  const toggleLyrics = async () => {
    if (busy.current) return;
    busy.current = true;
    visibilityRequest.current++;
    try {
      setLyricsOpen(await toggleDesktopLyrics());
      setLyricsError(false);
      await ipcWindowHideTrayMenu();
    } catch {
      setLyricsError(true);
    } finally {
      busy.current = false;
    }
  };

  const refreshState = () => {
    const request = ++visibilityRequest.current;
    void lyricsVisible().then(open => {
      if (request === visibilityRequest.current) setLyricsOpen(open);
    }).catch(() => setLyricsError(true));
    void ipcPlayerGetSnapshot().then(setSnap);
    void ipcPlayerGetDeviceStatus()
      .then(setDeviceStatus)
      .catch(() => {});
    void ipcPerfMonitorEnabled()
      .then(setPerfOpen)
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

    const stopSync = startSyncEventStream((evt) => {
      if (evt.kind === "playback_changed") {
        setSnap(evt.snapshot);
      } else if (evt.kind === "floating_changed" && evt.kind_name === "lyrics") {
        visibilityRequest.current++;
        setLyricsOpen(evt.open);
      } else if (evt.kind === "toggle_desktop_lyrics") {
        void toggleLyrics();
      } else if (evt.kind === "device_status_changed") {
        setDeviceStatus(evt.status);
      } else if (evt.kind === "theme_changed") {
        applyThemeToDocument(evt.theme, false);
      }
    });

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
      stopSync?.();
      window.removeEventListener("focus", refreshState);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("storage", onStorage);
    };
  }, []);

  const track = snap?.current_track ?? null;
  const isBuffering = snap?.state === "buffering";
  const isError = snap?.state === "error";
  const isPlaying = snap?.state === "playing";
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
              {isError ? (
                <span className="inline-flex items-center gap-1 text-rose-300">
                  <AlertCircle size={10} />
                  {snap?.error_message || "播放失败"}
                </span>
              ) : isBuffering ? (
                <span className="text-indigo-300">正在缓冲…</span>
              ) : deviceStatus && !deviceStatus.available ? (
                <span className="text-amber-300">输出设备不可用</span>
              ) : (
                <>
                  {secondaryMeta}
                  {snap?.quality ? ` · ${snap.quality.codec_label}` : ""}
                </>
              )}
            </div>
          </div>
        </div>

        {/* Transport controls */}
        <div className="flex items-center justify-center gap-4 py-1.5">
          <button
            type="button"
            onClick={() => {
              void ipcPlayerPrev();
            }}
            className="rounded-full p-2 text-white/70 transition hover:bg-white/10 hover:text-white"
            aria-label="上一首"
          >
            <SkipBack size={16} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => {
              void (isError ? ipcPlayerRetry() : ipcPlayerTogglePause());
            }}
            className="flex h-9 w-9 items-center justify-center rounded-full bg-white text-neutral-950 shadow-lg transition hover:scale-105 active:scale-95"
            aria-label={isError ? "重试播放" : isPlaying ? "暂停" : "播放"}
          >
            {isBuffering ? (
              <Loader2 size={16} strokeWidth={2.2} className="animate-spin" />
            ) : isError ? (
              <RotateCcw size={15} strokeWidth={2.2} />
            ) : isPlaying ? (
              <Pause size={16} strokeWidth={2.2} />
            ) : (
              <Play size={16} strokeWidth={2.2} className="translate-x-[1px]" />
            )}
          </button>
          <button
            type="button"
            onClick={() => {
              void ipcPlayerNext();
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
            onClick={() => void toggleLyrics()}
            className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-white/88 transition hover:bg-white/10 hover:text-white"
          >
            <Captions size={14} strokeWidth={1.75} className="text-sky-300" />
            <span>{lyricsOpen ? "隐藏桌面歌词" : "显示桌面歌词"}</span>
            {lyricsError && <span role="status" className="text-rose-200">请重试</span>}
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
