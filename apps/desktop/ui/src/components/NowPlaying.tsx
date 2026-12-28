import { seekFromControl } from "../lib/transport";
import { timeline } from "../lib/timeline";
import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { ChevronDown, Loader2, Pause, Play, SkipBack, SkipForward } from "lucide-react";
import {
  ipcPlayerNext,
  ipcPlayerPrev,
  ipcPlayerRetry,
  ipcPlayerTogglePause,
  ipcUiSetVisibility,
  sonoraCoverUrl,
} from "../lib/ipc";
import { latestTick, subscribeLiveTick } from "../lib/liveBus";
import { SPRING_FLUID } from "../lib/motion";
import { usePlayerStore } from "../store/playerStore";
import { LyricsStage, SpectrumCanvas } from "./LyricsStage";
import { MeshBackdrop } from "./MeshBackdrop";
import { QualityBadge } from "./QualityBadge";

import { fmtDur as fmtSec } from "../lib/format";
import { parseTimeMs } from "../lib/timecode";

/**
 * Fullscreen Apple Music-style Now Playing Stage with WebGL2 MeshBackdrop,
 * shared-element Hero artwork flight, Living Cover Art breathing scale,
 * Luminous Silk interactive timeline, and Depth-of-Field lyrics.
 */
export function NowPlaying() {
  const open = usePlayerStore((s) => s.nowPlayingOpen);
  const setOpen = usePlayerStore((s) => s.setNowPlayingOpen);
  const track = usePlayerStore((s) => s.currentTrack);
  const quality = usePlayerStore((s) => s.quality);
  const palette = usePlayerStore((s) => s.palette);
  const state = usePlayerStore((s) => s.state);
  const durationMs = usePlayerStore((s) => s.durationMs);

  const isBuffering = state === "buffering";
  const isPlaying = state === "playing" || isBuffering;
  const coverSrc = track ? sonoraCoverUrl(track.cover_hash, 800) : null;
  const glowColor = palette?.primary ?? "#6378ff";
  const secondaryColor = palette?.secondary ?? "#7dd3fc";
  const rawDuration =
    durationMs > 0 ? durationMs : (track?.duration_sec ?? 0) * 1000;

  const clipped = !!track?.bvid.startsWith("seg_") && !!track.clip_segments?.length;
  const clock = useMemo(() => timeline(rawDuration, track?.clip_segments), [rawDuration, track?.clip_segments]);
  const effectiveDurationMs = clipped ? clock.length : rawDuration;
  const barRef = useRef<HTMLDivElement>(null);
  const progressFillRef = useRef<HTMLDivElement>(null);
  const bufferedFillRef = useRef<HTMLDivElement>(null);
  const orbRef = useRef<HTMLDivElement>(null);
  const currentTimeRef = useRef<HTMLSpanElement>(null);
  const rightTimeRef = useRef<HTMLSpanElement>(null);
  const jumpInputRef = useRef<HTMLInputElement>(null);

  const isDraggingRef = useRef(false);
  const dragMsRef = useRef(0);
  const durationRef = useRef(effectiveDurationMs);
  durationRef.current = effectiveDurationMs;
  const showRemainingRef = useRef(false);

  const [showRemaining, setShowRemaining] = useState(false);
  showRemainingRef.current = showRemaining;
  const [hoverInfo, setHoverInfo] = useState<{ pct: number; label: string } | null>(null);
  const [editingJump, setEditingJump] = useState(false);
  const [jumpInput, setJumpInput] = useState("0:00");
  const [docHidden, setDocHidden] = useState<boolean>(() => document.hidden);

  useEffect(() => {
    const onVis = () => setDocHidden(document.hidden);
    document.addEventListener("visibilitychange", onVis);
    return () => document.removeEventListener("visibilitychange", onVis);
  }, []);

  // Ensure spectrum telemetry is active whenever NowPlaying stage is open and visible.
  useEffect(() => {
    if (open && !docHidden) {
      void ipcUiSetVisibility(true);
    }
  }, [open, docHidden]);

  // DOM-ref driven 20Hz Luminous Silk timeline (zero React re-renders).
  useEffect(() => {
    if (!open) return;

    const applyDom = (posMs: number, bufMs: number) => {
      if (clipped) {
        posMs = clock.elapsed(posMs);
        bufMs = clock.elapsed(bufMs);
      }
      const dur = durationRef.current;
      const bufPct = dur > 0 ? Math.min(100, Math.max(0, (bufMs / dur) * 100)) : 0;
      if (bufferedFillRef.current) {
        bufferedFillRef.current.style.width = `${bufPct}%`;
      }
      if (isDraggingRef.current) return;
      const posPct = dur > 0 ? Math.min(100, Math.max(0, (posMs / dur) * 100)) : 0;
      if (progressFillRef.current) {
        progressFillRef.current.style.width = `${posPct}%`;
      }
      if (orbRef.current) {
        orbRef.current.style.left = `${posPct}%`;
      }
      if (currentTimeRef.current) {
        currentTimeRef.current.textContent = fmtSec(posMs / 1000);
      }
      if (rightTimeRef.current) {
        rightTimeRef.current.textContent = showRemainingRef.current
          ? `-${fmtSec(Math.max(0, dur - posMs) / 1000)}`
          : fmtSec(dur / 1000);
      }
    };

    applyDom(latestTick.positionMs, latestTick.bufferedMs);
    return subscribeLiveTick((frame) => applyDom(frame.positionMs, frame.bufferedMs));
  }, [open, effectiveDurationMs, showRemaining, clipped, clock, editingJump]);

  useEffect(() => {
    if (editingJump && jumpInputRef.current) {
      jumpInputRef.current.focus();
      jumpInputRef.current.select();
    }
  }, [editingJump]);

  const calcMsFromClientX = (clientX: number): number => {
    const dur = durationRef.current;
    if (!barRef.current || dur <= 0) return 0;
    const rect = barRef.current.getBoundingClientRect();
    const rawX = clientX - rect.left;
    if (rawX <= 6) return 0;
    if (rawX >= rect.width - 6) return dur;
    return Math.round((rawX / rect.width) * dur);
  };

  const applyDragDom = (ms: number) => {
    const dur = durationRef.current;
    const pct = dur > 0 ? Math.min(100, Math.max(0, (ms / dur) * 100)) : 0;
    if (progressFillRef.current) {
      progressFillRef.current.style.width = `${pct}%`;
    }
    if (orbRef.current) {
      orbRef.current.style.left = `${pct}%`;
    }
    if (currentTimeRef.current) {
      currentTimeRef.current.textContent = fmtSec(ms / 1000);
    }
    if (rightTimeRef.current && showRemainingRef.current) {
      rightTimeRef.current.textContent = `-${fmtSec(Math.max(0, dur - ms) / 1000)}`;
    }
  };

  const interactionKey = JSON.stringify([track?.bvid, track?.cid, clipped]);
  const interaction = useRef("");
  const cancelDrag = () => {
    isDraggingRef.current = false;
    applyDragDom(clipped ? clock.elapsed(latestTick.positionMs) : latestTick.positionMs);
    setHoverInfo(null);
  };
  const handleBarPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || effectiveDurationMs <= 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    interaction.current = interactionKey;
    isDraggingRef.current = true;
    const ms = calcMsFromClientX(e.clientX);
    dragMsRef.current = ms;
    applyDragDom(ms);
    setHoverInfo({ pct: (ms / effectiveDurationMs) * 100, label: fmtSec(ms / 1000) });
  };

  const handleBarPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (effectiveDurationMs <= 0) return;
    const ms = calcMsFromClientX(e.clientX);
    setHoverInfo({ pct: (ms / effectiveDurationMs) * 100, label: fmtSec(ms / 1000) });
    if (isDraggingRef.current) {
      dragMsRef.current = ms;
      applyDragDom(ms);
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
    applyDragDom(clamped);
    seekFromControl(clipped ? clock.original(clamped) : clamped);
  };

  return (
    <AnimatePresence>
      {open && track && (
        <motion.div
          className="sonora-stage-dark fixed inset-0 z-40 flex flex-col overflow-hidden bg-[#0c0e14]/95"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.28 }}
        >
          {open && !docHidden && (
            <MeshBackdrop colors={palette?.mesh ?? null} active={open && !docHidden} />
          )}

          {/* Top dismiss bar */}
          <div
            data-tauri-drag-region
            className="flex h-12 shrink-0 items-center justify-between px-6"
          >
            <button
              type="button"
              onClick={() => setOpen(false)}
              className="inline-flex items-center gap-1.5 rounded-full border border-white/12 bg-white/[0.06] px-3 py-1.5 text-xs text-white/80 backdrop-blur-md transition hover:bg-white/14 hover:text-white"
            >
              <ChevronDown size={15} strokeWidth={1.75} />
              收起舞台 (Esc)
            </button>
            <QualityBadge quality={quality} />
          </div>

          {/* Two-column stage */}
          <div className="mx-auto flex min-h-0 w-full max-w-6xl flex-1 flex-col items-center gap-10 px-8 pb-10 pt-2 md:flex-row md:items-stretch">
            {/* Left: Living Cover Art + Luminous Silk Timeline */}
            <div className="flex w-full shrink-0 flex-col items-center justify-center md:w-[400px]">
              <div className="relative flex items-center justify-center">
                <motion.div
                  aria-hidden="true"
                  animate={{
                    opacity: isPlaying ? 0.55 : 0.18,
                    scale: isPlaying ? 1.12 : 0.85,
                  }}
                  transition={SPRING_FLUID}
                  className="pointer-events-none absolute inset-4 rounded-[36px] blur-3xl"
                  style={{ background: glowColor }}
                />
                <motion.div
                  animate={{ scale: isPlaying ? 1 : 0.88 }}
                  transition={SPRING_FLUID}
                  className="relative h-[280px] w-[280px] overflow-hidden rounded-[24px] border border-white/15 bg-black/40 shadow-[0_32px_80px_rgba(0,0,0,0.6)] md:h-[328px] md:w-[328px]"
                >
                  {coverSrc ? (
                    <motion.img
                      layoutId="active-artwork"
                      transition={SPRING_FLUID}
                      src={coverSrc}
                      alt={track.title}
                      className="h-full w-full object-cover"
                    />
                  ) : (
                    <div className="flex h-full w-full items-center justify-center bg-gradient-to-br from-indigo-500/40 to-sky-500/20 text-xl font-bold text-white/60">
                      SONORA
                    </div>
                  )}
                </motion.div>
              </div>

              <div className="mt-7 w-full text-center">
                <h2 className="truncate text-2xl font-bold tracking-tight text-white">
                  {track.part_title || track.title}
                </h2>
                <p className="mt-1 truncate text-sm text-white/60">
                  {track.part_title && track.part_title !== track.title
                    ? `${track.owner_name} · ${track.title}`
                    : track.owner_name}
                </p>
              </div>

              {/* Luminous Silk artistic interactive timeline */}
              <div className="mt-6 w-full max-w-[348px]">
                <div
                  onPointerDown={handleBarPointerDown}
                  onPointerMove={handleBarPointerMove}
                  onPointerUp={handleBarPointerUp}
                  onPointerCancel={cancelDrag}
                  onMouseLeave={() => !isDraggingRef.current && setHoverInfo(null)}
                  className="group relative -mx-2 cursor-pointer touch-none select-none px-2 py-3"
                >
                  {/* Floating glass time capsule on hover/drag */}
                  {hoverInfo && (
                    <div
                      className="pointer-events-none absolute -top-5 -translate-x-1/2 rounded-full border border-white/20 bg-black/65 px-2 py-0.5 font-mono text-[10px] font-medium text-white shadow-lg backdrop-blur-md tabular-nums"
                      style={{ left: `${hoverInfo.pct}%` }}
                    >
                      {hoverInfo.label}
                    </div>
                  )}

                  {/* Frosted glass rail */}
                  <div
                    ref={barRef}
                    className="relative h-[5px] w-full rounded-full bg-white/[0.14] shadow-inner transition-all duration-200 group-hover:h-[8px]"
                  >
                    {/* Soft mist buffered layer */}
                    <div
                      ref={bufferedFillRef}
                      className="absolute inset-y-0 left-0 rounded-full bg-white/[0.22]"
                      style={{ width: "0%" }}
                    />

                    {/* Subtle clip region highlight */}
                    {!clipped && track.clip_segments &&
                      track.clip_segments.length > 0 &&
                      effectiveDurationMs > 0 &&
                      track.clip_segments.map((seg, idx) => {
                        const left = Math.min(100, Math.max(0, (seg.start_ms / effectiveDurationMs) * 100));
                        const right = Math.min(100, Math.max(left, (seg.end_ms / effectiveDurationMs) * 100));
                        return (
                          <div
                            key={idx}
                            className="pointer-events-none absolute inset-y-0 rounded-full bg-white/30"
                            style={{ left: `${left}%`, width: `${Math.max(1, right - left)}%` }}
                          />
                        );
                      })}

                    {/* Buffering shimmer */}
                    {isBuffering && (
                      <div
                        className="pointer-events-none absolute inset-0 animate-pulse rounded-full opacity-55"
                        style={{
                          background: `linear-gradient(90deg, transparent, ${glowColor}, transparent)`,
                        }}
                      />
                    )}

                    {/* Luminous silk active beam */}
                    <div
                      ref={progressFillRef}
                      className="absolute inset-y-0 left-0 rounded-full"
                      style={{
                        width: "0%",
                        background: `linear-gradient(90deg, ${glowColor}, ${secondaryColor}, rgba(255,255,255,0.96))`,
                        boxShadow: `0 0 14px ${glowColor}99`,
                      }}
                    />

                    {/* Glowing comet playhead orb */}
                    <div
                      ref={orbRef}
                      className="pointer-events-none absolute top-1/2 h-3.5 w-3.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white opacity-85 transition-transform duration-150 group-hover:scale-125 group-hover:opacity-100"
                      style={{
                        left: "0%",
                        boxShadow: `0 0 16px 3px ${glowColor}, 0 0 6px 1px rgba(255,255,255,0.95)`,
                      }}
                    />
                  </div>
                </div>

                {/* Timecode controls row */}
                <div className="mt-0.5 flex items-center justify-between text-[11px] text-white/60 tabular-nums">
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
                      className="h-5 w-14 rounded-md border border-sky-400/70 bg-black/55 px-1.5 text-center font-mono text-[11px] text-white outline-none selection:bg-sky-500 selection:text-white"
                      title="输入时间码按回车跳转"
                    />
                  ) : (
                    <button
                      type="button"
                      onClick={() => {
                        setJumpInput(fmtSec((clipped ? clock.elapsed(latestTick.positionMs) : latestTick.positionMs) / 1000));
                        interaction.current = interactionKey;
                        setEditingJump(true);
                      }}
                      className="rounded-md px-1.5 py-0.5 font-mono transition hover:bg-white/10 hover:text-white"
                      title="点击输入时间码跳转"
                    >
                      <span ref={currentTimeRef}>0:00</span>
                    </button>
                  )}

                  {isBuffering && (
                    <span className="inline-flex items-center gap-1 rounded-full bg-white/[0.08] px-2 py-0.5 text-[10px] text-white/80 backdrop-blur-sm">
                      <Loader2 size={10} className="animate-spin" />
                      正在缓冲…
                    </span>
                  )}

                  <button
                    type="button"
                    onClick={() => setShowRemaining((v) => !v)}
                    className="rounded-md px-1.5 py-0.5 font-mono transition hover:bg-white/10 hover:text-white"
                    title="点击切换总时长 / 剩余时间"
                  >
                    <span ref={rightTimeRef}>
                      {effectiveDurationMs > 0 ? fmtSec(effectiveDurationMs / 1000) : "0:00"}
                    </span>
                  </button>
                </div>
              </div>

              {state === "error" && (
                <button className="mt-2 text-xs text-rose-200 underline" onClick={() => void ipcPlayerRetry()}>
                  播放失败，点击重试
                </button>
              )}
              <div className="mt-5 flex items-center gap-5">
                <button aria-label="上一首"
                  type="button"
                  onClick={() => void ipcPlayerPrev()}
                  className="rounded-full p-2.5 text-white/75 transition hover:bg-white/10 hover:text-white"
                >
                  <SkipBack size={22} strokeWidth={1.75} />
                </button>
                <button
                  type="button"
                  aria-label={state === "error" ? "重试播放" : isPlaying ? "暂停" : "播放"}
                  onClick={() => void (state === "error" ? ipcPlayerRetry() : ipcPlayerTogglePause())}
                  className="flex h-14 w-14 items-center justify-center rounded-full bg-white text-neutral-950 shadow-2xl transition hover:scale-105 active:scale-95"
                >
                  {isBuffering ? (
                    <Loader2 size={24} strokeWidth={2.2} className="animate-spin" />
                  ) : isPlaying ? (
                    <Pause size={24} strokeWidth={2.2} />
                  ) : (
                    <Play size={24} strokeWidth={2.2} className="translate-x-[1px]" />
                  )}
                </button>
                <button aria-label="下一首"
                  type="button"
                  onClick={() => void ipcPlayerNext()}
                  className="rounded-full p-2.5 text-white/75 transition hover:bg-white/10 hover:text-white"
                >
                  <SkipForward size={22} strokeWidth={1.75} />
                </button>
              </div>

              <div className="mt-5 opacity-90">
                <SpectrumCanvas active={open && !docHidden} accentColor={glowColor} />
              </div>
            </div>

            {/* Right: Depth-of-Field Lyrics */}
            <div className="flex min-h-0 flex-1 flex-col">
              <LyricsStage track={track} active={open && !docHidden} />
            </div>
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
