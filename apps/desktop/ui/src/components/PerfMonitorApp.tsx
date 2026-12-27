import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Activity, Cpu, HardDrive, MemoryStick, Wifi, X } from "lucide-react";
import {
  ipcPerfGetMetrics,
  ipcPerfMonitorSetOpen,
  ipcThemeGetActive,
  isTauriEnv,
  type PerfMetrics,
} from "../lib/ipc";
import {
  applyThemeToDocument,
  hydrateCachedTheme,
  THEME_CACHE_STORAGE_KEY,
} from "../lib/themeRuntime";

type ResizeDir =
  | "North"
  | "South"
  | "East"
  | "West"
  | "NorthWest"
  | "NorthEast"
  | "SouthWest"
  | "SouthEast";

function fmtBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function fmtSpeed(bps: number): string {
  if (bps < 1024) return `${bps} B/s`;
  if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(1)} KB/s`;
  return `${(bps / (1024 * 1024)).toFixed(2)} MB/s`;
}

function SparkBars({ values, color }: { values: number[]; color: string }) {
  const max = Math.max(1, ...values);
  return (
    <div className="mt-auto flex h-5 min-h-[16px] items-end gap-[2px] pt-1">
      {values.map((v, i) => (
        <div
          key={i}
          className="flex-1 rounded-[2px] opacity-80 transition-all"
          style={{
            height: `${Math.max(10, Math.min(100, (v / max) * 100))}%`,
            background: color,
          }}
        />
      ))}
    </div>
  );
}

/**
 * Floating full-surface draggable & 8-direction resizable Liquid Glass
 * real-time performance monitor (`index.html#perf`).
 */
export function PerfMonitorApp() {
  const [metrics, setMetrics] = useState<PerfMetrics | null>(null);
  const [cpuHist, setCpuHist] = useState<number[]>(() => Array(18).fill(0));
  const [netHist, setNetHist] = useState<number[]>(() => Array(18).fill(0));

  useEffect(() => {
    hydrateCachedTheme();
    void ipcThemeGetActive()
      .then((t) => {
        if (t) applyThemeToDocument(t, false);
      })
      .catch(() => {});

    let active = true;
    let timer: number | undefined;
    let pending = false;
    const poll = async () => {
      window.clearTimeout(timer);
      if (document.hidden || pending || !active) return;
      pending = true;
      try {
        const m = await ipcPerfGetMetrics();
        if (!active || document.hidden) return;
        setMetrics(m);
        setCpuHist((prev) => [...prev.slice(1), m.cpu_total_percent]);
        setNetHist((prev) => [...prev.slice(1), m.net_rx_bytes_per_sec]);
      } catch {
        // ignore transient error
      } finally {
        pending = false;
        if (active && !document.hidden) timer = window.setTimeout(poll, 1000);
      }
    };
    const onStorage = (e: StorageEvent) => {
      if (e.key === THEME_CACHE_STORAGE_KEY) hydrateCachedTheme();
    };
    window.addEventListener("storage", onStorage);
    void poll();
    document.addEventListener("visibilitychange", poll);
    return () => {
      active = false;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", poll);
      window.removeEventListener("storage", onStorage);
    };
  }, []);

  const totalCache = (metrics?.audio_cache_bytes ?? 0) + (metrics?.cover_cache_bytes ?? 0);

  const handleDragStart = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !isTauriEnv()) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("button, [data-resize-handle]")) return;
    void getCurrentWindow().startDragging();
  };

  const handleResizeStart = (dir: ResizeDir) => (e: React.MouseEvent<Element>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    if (isTauriEnv()) {
      void getCurrentWindow().startResizeDragging(dir);
    }
  };

  return (
    <div
      onMouseDown={handleDragStart}
      className="relative flex h-screen w-screen cursor-grab select-none overflow-hidden bg-transparent p-0 active:cursor-grabbing"
    >
      {/* 8-direction frameless resize hit zones */}
      <div
        data-resize-handle="true"
        onMouseDown={handleResizeStart("North")}
        className="absolute left-3 right-3 top-0 z-20 h-[6px] cursor-ns-resize"
      />
      <div
        data-resize-handle="true"
        onMouseDown={handleResizeStart("South")}
        className="absolute bottom-0 left-3 right-3 z-20 h-[6px] cursor-ns-resize"
      />
      <div
        data-resize-handle="true"
        onMouseDown={handleResizeStart("West")}
        className="absolute bottom-3 left-0 top-3 z-20 w-[6px] cursor-ew-resize"
      />
      <div
        data-resize-handle="true"
        onMouseDown={handleResizeStart("East")}
        className="absolute bottom-3 right-0 top-3 z-20 w-[6px] cursor-ew-resize"
      />
      <div
        data-resize-handle="true"
        onMouseDown={handleResizeStart("NorthWest")}
        className="absolute left-0 top-0 z-30 h-3 w-3 cursor-nwse-resize"
      />
      <div
        data-resize-handle="true"
        onMouseDown={handleResizeStart("NorthEast")}
        className="absolute right-0 top-0 z-30 h-2.5 w-2.5 cursor-nesw-resize"
      />
      <div
        data-resize-handle="true"
        onMouseDown={handleResizeStart("SouthWest")}
        className="absolute bottom-0 left-0 z-30 h-3 w-3 cursor-nesw-resize"
      />
      <div
        data-resize-handle="true"
        onMouseDown={handleResizeStart("SouthEast")}
        className="absolute bottom-0 right-0 z-30 h-3.5 w-3.5 cursor-nwse-resize"
      />

      <div
        className="relative flex h-full w-full flex-col overflow-hidden rounded-2xl border p-3"
        style={{
          background: "var(--surface-modal)",
          borderColor: "var(--rim-inner)",
          boxShadow: "inset 0 1px 0 rgba(255, 255, 255, 0.08)",
        }}
      >
        {/* Header */}
        <header className="mb-2.5 flex shrink-0 items-center justify-between">
          <div className="flex items-center gap-1.5 text-[11px] font-semibold text-white/90">
            <Activity size={13} className="text-emerald-400" />
            <span>Sonora 性能监控</span>
          </div>
          <button
            type="button"
            onClick={() => void ipcPerfMonitorSetOpen(false)}
            className="cursor-pointer rounded-md p-1 text-white/50 transition hover:bg-white/10 hover:text-white"
            aria-label="关闭性能监控"
          >
            <X size={13} />
          </button>
        </header>

        {/* Responsive 2x2 metrics grid */}
        <div className="grid min-h-0 flex-1 grid-cols-2 grid-rows-2 gap-2">
          <div className="flex min-h-0 flex-col overflow-hidden rounded-xl border border-white/[0.08] bg-white/[0.05] p-2.5">
            <div className="flex shrink-0 items-center gap-1 text-[10px] text-white/50">
              <Cpu size={11} className="text-indigo-300" />
              CPU 占用
            </div>
            <div className="mt-1 truncate text-base font-semibold text-white tabular-nums">
              {metrics ? `${metrics.cpu_total_percent.toFixed(1)}%` : "--"}
            </div>
            <div className="truncate text-[9px] text-white/40 tabular-nums">
              核心 {metrics ? `${metrics.cpu_core_percent.toFixed(1)}%` : "--"}
            </div>
            <SparkBars values={cpuHist} color="rgba(129, 140, 248, 0.9)" />
          </div>

          <div className="flex min-h-0 flex-col overflow-hidden rounded-xl border border-white/[0.08] bg-white/[0.05] p-2.5">
            <div className="flex shrink-0 items-center gap-1 text-[10px] text-white/50">
              <MemoryStick size={11} className="text-sky-300" />
              内存占用
            </div>
            <div className="mt-1 truncate text-base font-semibold text-white tabular-nums">
              {metrics ? fmtBytes(metrics.mem_total_bytes) : "--"}
            </div>
            <div className="truncate text-[9px] text-white/40 tabular-nums">
              核心 {metrics ? fmtBytes(metrics.mem_core_bytes) : "--"}
            </div>
          </div>

          <div className="flex min-h-0 flex-col overflow-hidden rounded-xl border border-white/[0.08] bg-white/[0.05] p-2.5">
            <div className="flex shrink-0 items-center gap-1 text-[10px] text-white/50">
              <Wifi size={11} className="text-emerald-300" />
              实时网速
            </div>
            <div className="mt-1 truncate text-base font-semibold text-white tabular-nums">
              {metrics ? fmtSpeed(metrics.net_rx_bytes_per_sec) : "--"}
            </div>
            <SparkBars values={netHist} color="rgba(52, 211, 153, 0.9)" />
          </div>

          <div className="flex min-h-0 flex-col overflow-hidden rounded-xl border border-white/[0.08] bg-white/[0.05] p-2.5">
            <div className="flex shrink-0 items-center gap-1 text-[10px] text-white/50">
              <HardDrive size={11} className="text-amber-300" />
              本地缓存
            </div>
            <div className="mt-1 truncate text-base font-semibold text-white tabular-nums">
              {metrics ? fmtBytes(totalCache) : "--"}
            </div>
            <div className="truncate text-[9px] text-white/40 tabular-nums">
              音 {metrics ? fmtBytes(metrics.audio_cache_bytes) : "--"} · 图{" "}
              {metrics ? fmtBytes(metrics.cover_cache_bytes) : "--"}
            </div>
          </div>
        </div>

        {/* Footer status + visual bottom-right resize grip */}
        <div className="mt-2 flex shrink-0 items-center justify-between pr-2 text-[9px] text-white/40 tabular-nums">
          <span className="truncate">
            {metrics?.codec_label ?? "空闲"}
            {metrics?.sample_rate ? ` · ${(metrics.sample_rate / 1000).toFixed(1)}kHz` : ""}
          </span>
          <span className="shrink-0">欠载 {metrics?.underrun_count ?? 0} / {metrics?.underrun_ms ?? 0} ms</span>
        </div>

        <svg
          data-resize-handle="true"
          onMouseDown={handleResizeStart("SouthEast")}
          className="absolute bottom-1 right-1 h-3 w-3 cursor-nwse-resize text-white/30 transition hover:text-white/60"
          viewBox="0 0 12 12"
          fill="none"
          aria-hidden="true"
        >
          <path d="M10.5 4.5L4.5 10.5M10.5 8L8 10.5" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
        </svg>
      </div>
    </div>
  );
}
