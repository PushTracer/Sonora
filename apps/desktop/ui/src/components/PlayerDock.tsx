import { seekFromControl } from "../lib/transport";
import { useEffect, useMemo, useRef, useState } from "react";
import { motion } from "motion/react";
import {
  AlertCircle,
  Disc3,
  ListMusic,
  Loader2,
  Pause,
  Play,
  Repeat,
  Repeat1,
  RotateCcw,
  Scissors,
  Shuffle,
  SkipBack,
  SkipForward,
  SlidersHorizontal,
  Volume2,
  VolumeX,
} from "lucide-react";
import {
  ipcPlayerNext,
  ipcPlayerPrev,
  ipcPlayerRetry,
  ipcPlayerSetMode,
  ipcPlayerSetMute,
  ipcPlayerSetVolume,
  ipcPlayerTogglePause,
  sonoraCoverUrl,
  type PlayMode,
  type PlaybackErrorKind,
} from "../lib/ipc";
import { latestTick, subscribeLiveTick } from "../lib/liveBus";
import { SPRING_FLUID } from "../lib/motion";
import { usePlayerStore } from "../store/playerStore";
import { QualityBadge } from "./QualityBadge";

function formatSec(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${m}:${r.toString().padStart(2, "0")}`;
}

import { timeline } from "../lib/timeline";
import { PracticeControls } from "./PracticeControls";
import { parseTimeMs } from "../lib/timecode";

const MODE_CYCLE: PlayMode[] = ["sequential", "repeat_all", "repeat_one", "shuffle"];

function errorKindLabel(kind: PlaybackErrorKind | null): string {
  switch (kind) {
    case "network_offline":
      return "网络异常";
    case "auth_expired":
      return "登录/鉴权已过期";
    case "quality_unavailable":
      return "当前音质不可用";
    case "decode_corrupted":
      return "音频流损坏";
    case "device_unavailable":
      return "音频设备不可用";
    default:
      return "播放失败";
  }
}

interface PlayerDockProps {
  onOpenClipEditor?: () => void;
}

/**
 * Detached frosted capsule PlayerDock.
 * 20Hz progress bar width and current time update strictly via DOM refs (zero React re-renders).
 */
export function PlayerDock({ onOpenClipEditor }: PlayerDockProps) {
  const state = usePlayerStore((s) => s.state);
  const currentTrack = usePlayerStore((s) => s.currentTrack);
  const quality = usePlayerStore((s) => s.quality);
  const deviceStatus = usePlayerStore((s) => s.deviceStatus);
  const errorKind = usePlayerStore((s) => s.errorKind);
  const errorMessage = usePlayerStore((s) => s.errorMessage);
  const durationMs = usePlayerStore((s) => s.durationMs);
  const volume = usePlayerStore((s) => s.volume);
  const muted = usePlayerStore((s) => s.muted);
  const mode = usePlayerStore((s) => s.mode);
  const setNowPlayingOpen = usePlayerStore((s) => s.setNowPlayingOpen);
  const setSettingsOpen = usePlayerStore((s) => s.setSettingsOpen);
  const setQueueOpen = usePlayerStore((s) => s.setQueueOpen);
  const queueOpen = usePlayerStore((s) => s.queueOpen);
  const setVolume = usePlayerStore((s) => s.setVolume);
  const setMuted = usePlayerStore((s) => s.setMuted);
  const setMode = usePlayerStore((s) => s.setMode);

  const progressFillRef = useRef<HTMLDivElement>(null);
  const bufferedFillRef = useRef<HTMLDivElement>(null);
  const timeTextRef = useRef<HTMLSpanElement>(null);
  const barRef = useRef<HTMLDivElement>(null);
  const jumpInputRef = useRef<HTMLInputElement>(null);
  const isDraggingRef = useRef(false);
  const dragMsRef = useRef(0);
  const rawDuration =
    durationMs > 0 ? durationMs : (currentTrack?.duration_sec ?? 0) * 1000;
  const [compact, setCompact] = useState(false);
  const split = !!currentTrack?.bvid.startsWith("seg_");
  const clipped = (split || compact) && !!currentTrack?.clip_segments?.length;
  const clips = JSON.stringify(currentTrack?.clip_segments ?? []);
  const clock = useMemo(() => timeline(rawDuration, JSON.parse(clips)), [rawDuration, clips]);
  const effectiveDurationMs = clipped ? clock.length : rawDuration;
  const durationRef = useRef(effectiveDurationMs);
  durationRef.current = effectiveDurationMs;

  const [hoverTime, setHoverTime] = useState<{ pct: number; label: string } | null>(null);
  const [editingJump, setEditingJump] = useState(false);
  const [jumpInput, setJumpInput] = useState("0:00");

  useEffect(() => {
    const paint = (frame: typeof latestTick) => {
      const position = clipped ? clock.elapsed(frame.positionMs) : frame.positionMs;
      const buffered = clipped ? clock.elapsed(frame.bufferedMs) : frame.bufferedMs;
      const dur = durationRef.current;
      const bufRatio = dur > 0 ? Math.min(1, Math.max(0, buffered / dur)) : 0;
      if (bufferedFillRef.current) {
        bufferedFillRef.current.style.transform = `scaleX(${bufRatio})`;
      }
      if (isDraggingRef.current) return;
      const posRatio = dur > 0 ? Math.min(1, Math.max(0, position / dur)) : 0;
      if (progressFillRef.current) {
        progressFillRef.current.style.transform = `scaleX(${posRatio})`;
      }
      if (timeTextRef.current) {
        timeTextRef.current.textContent = formatSec(position / 1000);
      }
    };
    paint(latestTick);
    return subscribeLiveTick(paint);
  }, [clock, clipped, editingJump]);

  useEffect(() => {
    if (editingJump && jumpInputRef.current) {
      jumpInputRef.current.focus();
      jumpInputRef.current.select();
    }
  }, [editingJump]);

  const coverSrc = currentTrack ? sonoraCoverUrl(currentTrack.cover_hash, 256) : null;
  const isBuffering = state === "buffering";
  const isError = state === "error";
  const isPlaying = state === "playing" || isBuffering;

  const handleCycleMode = () => {
    const idx = MODE_CYCLE.indexOf(mode);
    const next = MODE_CYCLE[(idx + 1) % MODE_CYCLE.length];
    setMode(next);
    void ipcPlayerSetMode(next);
  };

  const calcMsFromClientX = (clientX: number): number => {
    const dur = durationRef.current;
    if (!barRef.current || dur <= 0) return 0;
    const rect = barRef.current.getBoundingClientRect();
    const rawX = clientX - rect.left;
    if (rawX <= 5) return 0;
    if (rawX >= rect.width - 5) return dur;
    return Math.round((rawX / rect.width) * dur);
  };

  const applyProgressDom = (ms: number) => {
    const dur = durationRef.current;
    const ratio = dur > 0 ? Math.min(1, Math.max(0, ms / dur)) : 0;
    if (progressFillRef.current) {
      progressFillRef.current.style.transform = `scaleX(${ratio})`;
    }
    if (timeTextRef.current) {
      timeTextRef.current.textContent = formatSec(ms / 1000);
    }
  };

  const interactionKey = JSON.stringify([currentTrack?.bvid, currentTrack?.cid, clipped]);
  const interaction = useRef("");
  const cancelDrag = () => {
    isDraggingRef.current = false;
    applyProgressDom(clipped ? clock.elapsed(latestTick.positionMs) : latestTick.positionMs);
    setHoverTime(null);
  };
  const handleBarPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || effectiveDurationMs <= 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    interaction.current = interactionKey;
    isDraggingRef.current = true;
    const ms = calcMsFromClientX(e.clientX);
    dragMsRef.current = ms;
    applyProgressDom(ms);
    setHoverTime({ pct: (ms / effectiveDurationMs) * 100, label: formatSec(ms / 1000) });
  };

  const handleBarPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (effectiveDurationMs <= 0) return;
    const ms = calcMsFromClientX(e.clientX);
    const pct = (ms / effectiveDurationMs) * 100;
    setHoverTime({ pct, label: formatSec(ms / 1000) });
    if (isDraggingRef.current) {
      dragMsRef.current = ms;
      applyProgressDom(ms);
    }
  };

  const handleBarPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isDraggingRef.current) return;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    if (interaction.current !== interactionKey) return cancelDrag();
    dragMsRef.current = calcMsFromClientX(e.clientX);
    isDraggingRef.current = false;
    seekFromControl(clipped ? clock.original(dragMsRef.current) : dragMsRef.current);
  };

  const handleCommitJump = () => {
    const ms = parseTimeMs(jumpInput);
    setEditingJump(false);
    if (interaction.current !== interactionKey || ms === null || effectiveDurationMs <= 0) return;
    const clamped = Math.min(effectiveDurationMs, Math.max(0, ms));
    applyProgressDom(clamped);
    seekFromControl(clipped ? clock.original(clamped) : clamped);
  };

  const ModeIcon = mode === "repeat_one" ? Repeat1 : mode === "shuffle" ? Shuffle : Repeat;

  return (
    <footer className="glass-dock relative mx-auto mb-3 flex h-[76px] w-full max-w-[1040px] shrink-0 items-center gap-4 rounded-full px-5">
      {/* Shared-element Hero flight cover -> opens fullscreen NowPlaying stage */}
      <div className="flex min-w-0 flex-1 items-center gap-3">
        <button
          type="button"
          onClick={() => currentTrack && setNowPlayingOpen(true)}
          disabled={!currentTrack}
          className="relative h-12 w-12 shrink-0 overflow-hidden rounded-xl bg-white/10 shadow-md transition hover:scale-105 disabled:opacity-70"
          title={currentTrack ? "展开沉浸舞台" : undefined}
        >
          {coverSrc ? (
            <motion.img
              layoutId="active-artwork"
              transition={SPRING_FLUID}
              src={coverSrc}
              alt={currentTrack?.title}
              className="h-full w-full object-cover"
            />
          ) : (
            <div className="flex h-full w-full items-center justify-center bg-gradient-to-br from-indigo-500/35 to-sky-500/20 text-white/55">
              <Disc3 size={20} strokeWidth={1.75} />
            </div>
          )}
        </button>

        <div className="min-w-0">
          <button
            type="button"
            onClick={() => currentTrack && setNowPlayingOpen(true)}
            className="block max-w-full truncate text-left text-sm font-medium text-white/95 hover:underline"
          >
            {currentTrack
              ? currentTrack.part_title || currentTrack.title
              : "等待选择曲目"}
          </button>
          <div className="mt-0.5 flex items-center gap-2 text-xs text-white/50">
            <span className="truncate">
              {currentTrack
                ? currentTrack.part_title && currentTrack.part_title !== currentTrack.title
                  ? `${currentTrack.owner_name} · ${currentTrack.title}`
                  : currentTrack.owner_name
                : "Sonora Rust Audio Engine"}
            </span>
            {isError ? (
              <span
                className="inline-flex shrink-0 items-center gap-1 rounded-full border border-rose-400/40 bg-rose-500/20 px-2 py-0.5 text-[10px] font-medium text-rose-100"
                title={errorMessage ?? undefined}
              >
                <AlertCircle size={10} />
                <span>{errorKindLabel(errorKind)}</span>
                <button
                  type="button"
                  onClick={() => void ipcPlayerRetry()}
                  className="ml-0.5 inline-flex items-center gap-0.5 rounded-full bg-rose-400/25 px-1.5 py-0.5 text-[10px] text-white transition hover:bg-rose-400/45"
                  title="重新加载当前曲目"
                >
                  <RotateCcw size={9} />
                  重试
                </button>
              </span>
            ) : isBuffering && !quality ? (
              <span className="inline-flex shrink-0 items-center gap-1 rounded-full border border-indigo-400/35 bg-indigo-500/20 px-2 py-0.5 text-[10px] font-medium text-indigo-200">
                <Loader2 size={10} className="animate-spin" />
                正在缓冲…
              </span>
            ) : (
              <QualityBadge quality={quality} />
            )}
          </div>
        </div>
      </div>

      {/* Transport + slim hover-expandable progress bar */}
      <div className="flex flex-col items-center gap-1.5">
        <div className="flex items-center gap-2.5">
          <PracticeControls clock={clock} clipped={clipped} toggle={() => setCompact(v => !v)} />
          <button
            type="button"
            onClick={handleCycleMode}
            className={`rounded-full p-1.5 transition hover:bg-white/10 ${
              mode === "sequential" ? "text-white/45" : "text-indigo-300"
            }`}
            title={`播放模式: ${mode}`}
          >
            <ModeIcon size={14} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => void ipcPlayerPrev()}
            className="rounded-full p-1.5 text-white/65 transition hover:bg-white/10 hover:text-white"
            aria-label="上一首"
          >
            <SkipBack size={16} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => void (isError ? ipcPlayerRetry() : ipcPlayerTogglePause())}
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
            onClick={() => void ipcPlayerNext()}
            className="rounded-full p-1.5 text-white/65 transition hover:bg-white/10 hover:text-white"
            aria-label="下一首"
          >
            <SkipForward size={16} strokeWidth={1.75} />
          </button>
        </div>

        <div className="flex w-76 items-center gap-2 text-[10px] text-white/48 tabular-nums">
          {editingJump ? (
            <input
              ref={jumpInputRef}
              value={jumpInput}
              onChange={(e) => setJumpInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  handleCommitJump();
                } else if (e.key === "Escape") {
                  e.preventDefault();
                  e.stopPropagation();
                  setEditingJump(false);
                }
              }}
              onBlur={handleCommitJump}
              className="h-4 w-11 rounded bg-black/60 px-1 text-right font-mono text-[10px] text-white outline-none ring-1 ring-sky-400/70 selection:bg-sky-500 selection:text-white"
              title="输入时间码（如 00:03）回车跳转"
            />
          ) : (
            <button
              type="button"
              disabled={!currentTrack || effectiveDurationMs <= 0}
              onClick={() => {
                setJumpInput(formatSec((clipped ? clock.elapsed(latestTick.positionMs) : latestTick.positionMs) / 1000));
                interaction.current = interactionKey;
                setEditingJump(true);
              }}
              className="w-11 rounded px-1 text-right transition hover:bg-white/10 hover:text-white disabled:hover:bg-transparent"
              title={currentTrack ? "点击直接输入时间码跳转" : undefined}
            >
              <span ref={timeTextRef}>0:00</span>
            </button>
          )}
          <div
            onPointerDown={handleBarPointerDown}
            onPointerMove={handleBarPointerMove}
            onPointerUp={handleBarPointerUp}
            onPointerCancel={cancelDrag}
            onMouseLeave={() => !isDraggingRef.current && setHoverTime(null)}
            className="group relative -mx-1.5 flex h-5 flex-1 cursor-pointer touch-none select-none items-center px-1.5"
          >
            {hoverTime && (
              <div
                className="pointer-events-none absolute -top-6 -translate-x-1/2 rounded-md bg-black/80 px-1.5 py-0.5 text-[10px] text-white shadow tabular-nums"
                style={{ left: `${hoverTime.pct}%` }}
              >
                {hoverTime.label}
              </div>
            )}
            <div
              ref={barRef}
              className="relative h-1 w-full overflow-hidden rounded-full bg-white/15 transition-all group-hover:h-1.5"
            >
              {isBuffering && (
                <div className="pointer-events-none absolute inset-0 animate-pulse bg-indigo-400/35" />
              )}
              {!clipped && currentTrack?.clip_segments &&
                currentTrack.clip_segments.length > 0 &&
                effectiveDurationMs > 0 &&
                currentTrack.clip_segments.map((seg, idx) => {
                  const left = Math.min(100, Math.max(0, (seg.start_ms / effectiveDurationMs) * 100));
                  const right = Math.min(100, Math.max(left, (seg.end_ms / effectiveDurationMs) * 100));
                  return (
                    <div
                      key={idx}
                      className="pointer-events-none absolute inset-y-0 bg-gradient-to-r from-indigo-400/55 to-sky-400/55"
                      style={{ left: `${left}%`, width: `${Math.max(0.8, right - left)}%` }}
                    />
                  );
                })}
              <div
                ref={bufferedFillRef}
                className="absolute inset-0 origin-left bg-white/25"
                style={{ transform: "scaleX(0)" }}
              />
              <div
                ref={progressFillRef}
                className="absolute inset-0 origin-left rounded-full bg-white/95"
                style={{ transform: "scaleX(0)" }}
              />
            </div>
          </div>
          <span className="w-8">{effectiveDurationMs > 0 ? formatSec(effectiveDurationMs / 1000) : "0:00"}</span>
        </div>
      </div>

      {/* Volume, Clip, EQ settings, Queue */}
      <div className="hidden w-56 items-center justify-end gap-1.5 sm:flex">
        <button
          type="button"
          onClick={() => {
            const next = !muted;
            setMuted(next);
            void ipcPlayerSetMute(next);
          }}
          className="rounded-full p-1.5 text-white/55 transition hover:bg-white/10 hover:text-white"
          title="静音"
        >
          {muted || volume <= 0.01 ? <VolumeX size={15} strokeWidth={1.75} /> : <Volume2 size={15} strokeWidth={1.75} />}
        </button>
        <input
          type="range"
          min={0}
          max={1}
          step={0.01}
          value={muted ? 0 : volume}
          onChange={(e) => {
            const v = Number(e.target.value);
            setVolume(v);
            if (muted && v > 0) {
              setMuted(false);
              void ipcPlayerSetMute(false);
            }
            void ipcPlayerSetVolume(v);
          }}
          className="h-1 w-18 cursor-pointer accent-white"
          onWheel={(e) => {
            if (!e.deltaY) return;
            const next = Math.max(0, Math.min(1, (muted ? 0 : volume) - Math.sign(e.deltaY)*0.03));
            setVolume(next);
            if (muted && next) { setMuted(false); void ipcPlayerSetMute(false); }
            void ipcPlayerSetVolume(next);
          }}
          aria-label="音量"
        />
        {onOpenClipEditor && (
          <button
            type="button"
            disabled={!currentTrack}
            onClick={onOpenClipEditor}
            className={`rounded-full p-1.5 transition hover:bg-white/10 disabled:opacity-35 ${
              (currentTrack?.clip_segments?.length ?? 0) > 0
                ? "text-indigo-300"
                : "text-white/55 hover:text-white"
            }`}
            title="截取音频片段（时间码）"
          >
            <Scissors size={14} strokeWidth={1.75} />
          </button>
        )}
        <button
          type="button"
          onClick={() => setSettingsOpen(true)}
          className={`relative rounded-full p-1.5 transition hover:bg-white/10 ${
            deviceStatus && !deviceStatus.available
              ? "text-amber-300"
              : "text-white/55 hover:text-white"
          }`}
          title={
            deviceStatus && !deviceStatus.available
              ? `输出设备不可用：${deviceStatus.error_message ?? "请检查音频设备"}`
              : deviceStatus?.active_device_name
                ? `输出设备：${deviceStatus.active_device_name} (${deviceStatus.sample_rate ?? "?"} Hz)`
                : "均衡器、输出设备与音质设置"
          }
        >
          <SlidersHorizontal size={15} strokeWidth={1.75} />
          {deviceStatus && !deviceStatus.available && (
            <span className="absolute right-1 top-1 h-1.5 w-1.5 rounded-full bg-amber-400" />
          )}
        </button>
        <button
          type="button"
          onClick={() => setQueueOpen(!queueOpen)}
          className={`rounded-full p-1.5 transition hover:bg-white/10 ${
            queueOpen ? "bg-white/12 text-white" : "text-white/55 hover:text-white"
          }`}
          title="播放队列"
        >
          <ListMusic size={15} strokeWidth={1.75} />
        </button>
      </div>
    </footer>
  );
}
