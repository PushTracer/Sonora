import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  Check,
  Copy,
  Crosshair,
  Loader2,
  Pause,
  Play,
  Plus,
  RotateCcw,
  Scissors,
  SkipBack,
  Trash2,
  X,
} from "lucide-react";
import {
  ipcPlayerPlayTrack,
  ipcPlayerResume,
  ipcPlayerSeek,
  ipcPlayerSetClipBypass,
  ipcPlayerTogglePause,
  ipcTrackClipDelete,
  ipcTrackClipGet,
  ipcTrackClipSave,
  type PlayableTrack,
  type Track,
  type TrackClipSegment,
} from "../lib/ipc";
import { latestTick, publishTick, subscribeLiveTick } from "../lib/liveBus";
import { SPRING_FLUID } from "../lib/motion";
import { usePlayerStore } from "../store/playerStore";

interface ClipEditorModalProps {
  open: boolean;
  track: Track | PlayableTrack | null;
  cid: number;
  onClose: () => void;
  onSaved: (bvid: string, hasClip: boolean, segments: TrackClipSegment[]) => void;
  onError: (err: unknown) => void;
}

interface EditableSegment {
  id: number;
  startText: string;
  endText: string;
}

function formatMs(ms: number): string {
  const clamped = Math.max(0, Math.round(ms));
  const totalSec = Math.floor(clamped / 1000);
  const tenths = Math.floor((clamped % 1000) / 100);
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  const base =
    h > 0
      ? `${h}:${m.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`
      : `${m}:${s.toString().padStart(2, "0")}`;
  return tenths > 0 ? `${base}.${tenths}` : base;
}

function formatTimecodePadded(ms: number): string {
  const clamped = Math.max(0, Math.round(ms));
  const totalSec = Math.floor(clamped / 1000);
  const tenths = Math.floor((clamped % 1000) / 100);
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  const base =
    h > 0
      ? `${h}:${m.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`
      : `${m.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`;
  return tenths > 0 ? `${base}.${tenths}` : base;
}

function parseTimeMs(input: string): number | null {
  const trimmed = input.trim();
  if (!trimmed) return null;
  const parts = trimmed.split(":");
  if (parts.length > 3) return null;
  const nums = parts.map((p) => Number(p));
  if (nums.some((n) => !Number.isFinite(n) || n < 0)) return null;
  let seconds = 0;
  if (nums.length === 1) {
    seconds = nums[0];
  } else if (nums.length === 2) {
    seconds = nums[0] * 60 + nums[1];
  } else {
    seconds = nums[0] * 3600 + nums[1] * 60 + nums[2];
  }
  return Math.round(seconds * 1000);
}

function toPlayable(track: Track | PlayableTrack, cid: number): PlayableTrack {
  if ("owner_mid" in track) {
    return {
      bvid: track.bvid,
      aid: track.aid,
      cid,
      title: track.title,
      part_title: null,
      owner_name: track.owner_name,
      cover_url: track.cover_url,
      cover_hash: track.cover_hash,
      duration_sec: track.duration_sec,
      clip_segments: [],
    };
  }
  return { ...track, cid: cid || track.cid };
}

export function ClipEditorModal({
  open,
  track,
  cid,
  onClose,
  onSaved,
  onError,
}: ClipEditorModalProps) {
  const currentTrack = usePlayerStore((s) => s.currentTrack);
  const playbackState = usePlayerStore((s) => s.state);
  const activeDurationMs = usePlayerStore((s) => s.durationMs);
  const setOptimisticBuffering = usePlayerStore((s) => s.setOptimisticBuffering);

  const [scopeMode, setScopeMode] = useState<"part" | "default">(cid > 0 ? "part" : "default");
  const [inheritedFromDefault, setInheritedFromDefault] = useState(false);
  const [confirmClearAll, setConfirmClearAll] = useState(false);
  const activeCid = scopeMode === "part" && cid > 0 ? cid : 0;

  const isActiveTrack = Boolean(
    track &&
      currentTrack &&
      track.bvid === currentTrack.bvid &&
      (activeCid === 0 || currentTrack.cid === activeCid),
  );
  const isActivePlaying = isActiveTrack && playbackState === "playing";
  const totalDurationMs =
    isActiveTrack && activeDurationMs > 0
      ? activeDurationMs
      : Math.max(0, (track?.duration_sec ?? 0) * 1000);

  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [hasExistingClip, setHasExistingClip] = useState(false);
  const [segments, setSegments] = useState<EditableSegment[]>([]);
  const [editingJump, setEditingJump] = useState(false);
  const [jumpInput, setJumpInput] = useState("00:00");
  const [copiedTime, setCopiedTime] = useState(false);

  const nextIdRef = useRef(1);
  const playheadRef = useRef<HTMLDivElement>(null);
  const timelineRef = useRef<HTMLDivElement>(null);
  const liveTimeTextRef = useRef<HTMLSpanElement>(null);
  const jumpInputRef = useRef<HTMLInputElement>(null);

  const isDraggingPlayheadRef = useRef(false);
  const dragMsRef = useRef(0);
  const edgeDragRef = useRef<{ id: number; edge: "start" | "end" } | null>(null);

  const durRef = useRef(totalDurationMs);
  durRef.current = totalDurationMs;
  const isActiveRef = useRef(isActiveTrack);
  isActiveRef.current = isActiveTrack;

  useEffect(() => {
    if (open) {
      setScopeMode(cid > 0 ? "part" : "default");
      setConfirmClearAll(false);
    }
  }, [open, track?.bvid, cid]);

  useEffect(() => {
    if (!open || !track) return;
    let cancelled = false;
    setEditingJump(false);
    setConfirmClearAll(false);

    const load = async () => {
      setLoading(true);
      try {
        if (isActiveTrack) {
          void ipcPlayerSetClipBypass(true, track.bvid, activeCid);
        } else {
          void ipcPlayerSetClipBypass(false);
        }
        const exact = await ipcTrackClipGet(track.bvid, activeCid, true);
        if (cancelled) return;
        if (exact && exact.segments.length > 0) {
          setHasExistingClip(true);
          setInheritedFromDefault(false);
          setSegments(
            exact.segments.map((s) => ({
              id: nextIdRef.current++,
              startText: formatMs(s.start_ms),
              endText: formatMs(s.end_ms),
            })),
          );
        } else {
          const fallback =
            activeCid > 0 ? await ipcTrackClipGet(track.bvid, 0, true) : null;
          if (cancelled) return;
          setHasExistingClip(false);
          if (fallback && fallback.segments.length > 0) {
            setInheritedFromDefault(true);
            setSegments(
              fallback.segments.map((s) => ({
                id: nextIdRef.current++,
                startText: formatMs(s.start_ms),
                endText: formatMs(s.end_ms),
              })),
            );
          } else {
            setInheritedFromDefault(false);
            const endMs = totalDurationMs > 0 ? totalDurationMs : 60_000;
            setSegments([
              {
                id: nextIdRef.current++,
                startText: "0:00",
                endText: formatMs(endMs),
              },
            ]);
          }
        }
      } catch (err) {
        if (!cancelled) onError(err);
      } finally {
        if (!cancelled) setLoading(false);
      }
    };

    void load();

    return () => {
      cancelled = true;
      void ipcPlayerSetClipBypass(false);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, track?.bvid, activeCid]);

  // DOM-ref driven live playhead (zero React re-renders; skips while dragging).
  useEffect(() => {
    if (!open) return;
    return subscribeLiveTick((frame) => {
      if (!isActiveRef.current || isDraggingPlayheadRef.current) return;
      const dur = durRef.current;
      const pct = dur > 0 ? Math.min(100, Math.max(0, (frame.positionMs / dur) * 100)) : 0;
      if (playheadRef.current) {
        playheadRef.current.style.left = `${pct}%`;
      }
      if (liveTimeTextRef.current) {
        liveTimeTextRef.current.textContent = formatTimecodePadded(frame.positionMs);
      }
    });
  }, [open]);

  // Auto-focus and select all when entering inline timecode jump input (Bilibili-style).
  useEffect(() => {
    if (editingJump && jumpInputRef.current) {
      jumpInputRef.current.focus();
      jumpInputRef.current.select();
    }
  }, [editingJump]);

  const parsedSegments = useMemo<TrackClipSegment[]>(() => {
    const out: TrackClipSegment[] = [];
    for (const seg of segments) {
      const s = parseTimeMs(seg.startText);
      const e = parseTimeMs(seg.endText);
      if (s !== null && e !== null && e > s) {
        out.push({ start_ms: s, end_ms: e });
      }
    }
    return out.sort((a, b) => a.start_ms - b.start_ms);
  }, [segments]);

  const keptTotalMs = useMemo(
    () => parsedSegments.reduce((acc, s) => acc + Math.max(0, s.end_ms - s.start_ms), 0),
    [parsedSegments],
  );

  const calcMsFromClientX = (clientX: number): number => {
    const dur = durRef.current;
    if (!timelineRef.current || dur <= 0) return 0;
    const rect = timelineRef.current.getBoundingClientRect();
    const rawX = clientX - rect.left;
    if (rawX <= 6) return 0;
    if (rawX >= rect.width - 6) return dur;
    return Math.round((rawX / rect.width) * dur);
  };

  const applyPlayheadDom = (ms: number) => {
    const dur = durRef.current;
    const pct = dur > 0 ? Math.min(100, Math.max(0, (ms / dur) * 100)) : 0;
    if (playheadRef.current) {
      playheadRef.current.style.left = `${pct}%`;
    }
    if (liveTimeTextRef.current) {
      liveTimeTextRef.current.textContent = formatTimecodePadded(ms);
    }
  };

  const getCurrentPlayheadMs = (): number => {
    const displayed = liveTimeTextRef.current?.textContent;
    if (displayed) {
      const parsed = parseTimeMs(displayed);
      if (parsed !== null) return parsed;
    }
    return isActiveTrack ? latestTick.positionMs : dragMsRef.current;
  };

  const handleCopyPlayhead = async () => {
    const text = formatTimecodePadded(getCurrentPlayheadMs());
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      document.body.removeChild(ta);
    }
    setCopiedTime(true);
    window.setTimeout(() => setCopiedTime(false), 1500);
  };

  const ensurePlayingForLocate = async (seekMs?: number, autoPlay = true) => {
    if (!track) return;
    await ipcPlayerSetClipBypass(true, track.bvid, activeCid);
    const rawTarget = typeof seekMs === "number" ? seekMs : 0;
    const target = Math.min(
      totalDurationMs > 0 ? totalDurationMs : rawTarget,
      Math.max(0, Math.round(rawTarget)),
    );

    if (isActiveTrack && playbackState === "playing") {
      applyPlayheadDom(target);
      await ipcPlayerSeek(target);
    } else if (isActiveTrack && (playbackState === "paused" || playbackState === "buffering")) {
      applyPlayheadDom(target);
      await ipcPlayerSeek(target);
      if (autoPlay) {
        await ipcPlayerResume();
      }
    } else {
      const playable = toPlayable(track, activeCid);
      setOptimisticBuffering(playable);
      publishTick(target, 0, 1);
      applyPlayheadDom(target);
      await ipcPlayerPlayTrack(playable, target);
    }
  };

  const handleTimelinePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || totalDurationMs <= 0) return;
    e.preventDefault();
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    isDraggingPlayheadRef.current = true;
    const ms = calcMsFromClientX(e.clientX);
    dragMsRef.current = ms;
    applyPlayheadDom(ms);
  };

  const handleTimelinePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isDraggingPlayheadRef.current) return;
    e.preventDefault();
    const ms = calcMsFromClientX(e.clientX);
    dragMsRef.current = ms;
    applyPlayheadDom(ms);
  };

  const handleTimelinePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isDraggingPlayheadRef.current) return;
    e.stopPropagation();
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    isDraggingPlayheadRef.current = false;
    const targetMs = dragMsRef.current;
    void ensurePlayingForLocate(targetMs).catch(onError);
  };

  const handleEdgePointerDown =
    (segId: number, edge: "start" | "end") => (e: React.PointerEvent<HTMLDivElement>) => {
      if (e.button !== 0 || totalDurationMs <= 0) return;
      e.preventDefault();
      e.stopPropagation();
      e.currentTarget.setPointerCapture(e.pointerId);
      edgeDragRef.current = { id: segId, edge };
    };

  const handleEdgePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = edgeDragRef.current;
    if (!drag || totalDurationMs <= 0) return;
    e.preventDefault();
    e.stopPropagation();
    const ms = calcMsFromClientX(e.clientX);
    setSegments((prev) =>
      prev.map((seg) => {
        if (seg.id !== drag.id) return seg;
        const sMs = parseTimeMs(seg.startText) ?? 0;
        const eMs = parseTimeMs(seg.endText) ?? totalDurationMs;
        if (drag.edge === "start") {
          const clamped = Math.max(0, Math.min(ms, Math.max(0, eMs - 500)));
          return { ...seg, startText: formatMs(clamped) };
        }
        const clamped = Math.min(totalDurationMs, Math.max(ms, Math.min(totalDurationMs, sMs + 500)));
        return { ...seg, endText: formatMs(clamped) };
      }),
    );
  };

  const handleEdgePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!edgeDragRef.current) return;
    e.stopPropagation();
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    edgeDragRef.current = null;
  };

  const handleOpenJumpEdit = () => {
    setJumpInput(formatTimecodePadded(isActiveTrack ? latestTick.positionMs : 0));
    setEditingJump(true);
  };

  const handleCommitJump = () => {
    const ms = parseTimeMs(jumpInput);
    setEditingJump(false);
    if (ms === null) return;
    const clamped =
      totalDurationMs > 0 ? Math.min(totalDurationMs, Math.max(0, ms)) : Math.max(0, ms);
    void ensurePlayingForLocate(clamped).catch(onError);
  };

  const handleStep = (deltaMs: number) => {
    const base = isActiveTrack ? latestTick.positionMs : 0;
    const next = Math.max(0, totalDurationMs > 0 ? Math.min(totalDurationMs, base + deltaMs) : base + deltaMs);
    void ensurePlayingForLocate(next).catch(onError);
  };

  const handleSetFromLive = (id: number, field: "startText" | "endText") => {
    const formatted = formatMs(getCurrentPlayheadMs());
    setSegments((prev) =>
      prev.map((seg) => (seg.id === id ? { ...seg, [field]: formatted } : seg)),
    );
  };

  const handleAddSegment = () => {
    const last = parsedSegments[parsedSegments.length - 1];
    const startMs = last ? Math.min(last.end_ms + 5_000, Math.max(0, totalDurationMs - 10_000)) : 0;
    const endMs =
      totalDurationMs > 0
        ? Math.min(startMs + 30_000, totalDurationMs)
        : startMs + 30_000;
    setSegments((prev) => [
      ...prev,
      {
        id: nextIdRef.current++,
        startText: formatMs(startMs),
        endText: formatMs(Math.max(startMs + 5_000, endMs)),
      },
    ]);
  };

  const handleSave = async (previewAfter = false) => {
    if (!track) return;
    if (parsedSegments.length === 0) {
      onError("请至少保留一个有效片段（结束时间需大于开始时间）");
      return;
    }
    setSaving(true);
    try {
      const saved = await ipcTrackClipSave(
        track.bvid,
        activeCid,
        parsedSegments,
        totalDurationMs > 0 ? totalDurationMs : null,
      );
      await ipcPlayerSetClipBypass(false);
      onSaved(track.bvid, true, saved.segments);
      if (previewAfter) {
        const startAt = saved.segments[0].start_ms;
        if (
          isActiveTrack &&
          (playbackState === "playing" || playbackState === "paused" || playbackState === "buffering")
        ) {
          applyPlayheadDom(startAt);
          await ipcPlayerSeek(startAt);
          if (playbackState !== "playing") {
            await ipcPlayerResume();
          }
        } else {
          const playable = { ...toPlayable(track, activeCid), clip_segments: saved.segments };
          setOptimisticBuffering(playable);
          publishTick(startAt, 0, 1);
          applyPlayheadDom(startAt);
          await ipcPlayerPlayTrack(playable, startAt);
        }
      }
      onClose();
    } catch (err) {
      onError(err);
    } finally {
      setSaving(false);
    }
  };

  const handleClearScope = async (scope: "part" | "default" | "all_video") => {
    if (!track) return;
    setSaving(true);
    try {
      await ipcTrackClipDelete(track.bvid, scope === "part" ? activeCid : 0, scope);
      await ipcPlayerSetClipBypass(false);
      onSaved(track.bvid, false, []);
      onClose();
    } catch (err) {
      onError(err);
    } finally {
      setSaving(false);
    }
  };

  return (
    <AnimatePresence>
      {open && track && (
        <motion.div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-md"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          onClick={onClose}
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.94, y: 12 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.95, y: 8 }}
            transition={SPRING_FLUID}
            onClick={(e) => e.stopPropagation()}
            className="glass-dock flex w-full max-w-2xl flex-col overflow-hidden rounded-3xl p-6"
            style={{ background: "var(--surface-modal)" }}
          >
            {/* Header */}
            <div className="mb-4 flex items-start justify-between gap-4">
              <div className="min-w-0">
                <div className="flex items-center gap-2 text-sm font-semibold text-white">
                  <Scissors size={16} className="text-indigo-300" />
                  截取音频片段（时间码）
                </div>
                <p className="mt-1 truncate text-xs text-white/55">
                  {track.title} · {track.owner_name}
                </p>
                <div className="mt-2 flex flex-wrap items-center gap-1.5 text-[11px]">
                  {cid > 0 ? (
                    <>
                      <button
                        type="button"
                        onClick={() => setScopeMode("part")}
                        className={`rounded-lg border px-2 py-0.5 transition ${
                          scopeMode === "part"
                            ? "border-indigo-400/55 bg-indigo-500/25 text-indigo-100"
                            : "border-white/10 bg-white/[0.04] text-white/55 hover:text-white"
                        }`}
                      >
                        当前分 P (cid:{cid})
                      </button>
                      <button
                        type="button"
                        onClick={() => setScopeMode("default")}
                        className={`rounded-lg border px-2 py-0.5 transition ${
                          scopeMode === "default"
                            ? "border-indigo-400/55 bg-indigo-500/25 text-indigo-100"
                            : "border-white/10 bg-white/[0.04] text-white/55 hover:text-white"
                        }`}
                      >
                        默认作用域（未单独设置的分 P 继承）
                      </button>
                    </>
                  ) : (
                    <span className="rounded-lg border border-white/12 bg-white/[0.05] px-2 py-0.5 text-white/65">
                      作用域：默认（未单独剪辑的分 P 继承）
                    </span>
                  )}
                  {inheritedFromDefault && (
                    <span className="text-amber-200/85">当前分 P 暂无独立剪辑，预览继承自默认</span>
                  )}
                </div>
              </div>
              <button
                type="button"
                onClick={onClose}
                className="rounded-full p-1.5 text-white/55 hover:bg-white/10 hover:text-white"
                aria-label="关闭"
              >
                <X size={16} />
              </button>
            </div>

            {loading ? (
              <div className="flex items-center justify-center py-14 text-xs text-white/50">
                <Loader2 size={16} className="mr-2 animate-spin" />
                读取已保存的截取片段…
              </div>
            ) : (
              <div className="space-y-4">
                {/* Interactive full-video draggable timeline + Bilibili-style timecode jump */}
                <div className="rounded-2xl border border-white/10 bg-white/[0.03] p-4">
                  <div className="mb-2 flex flex-wrap items-center justify-between gap-2 text-[11px] text-white/55 tabular-nums">
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() => void ensurePlayingForLocate(0).catch(onError)}
                        className="inline-flex h-6 items-center gap-1 rounded-md border border-white/10 bg-white/[0.05] px-2 text-[10px] text-white/75 transition hover:bg-white/12 hover:text-white"
                        title="回到 0:00"
                      >
                        <SkipBack size={11} />
                        0:00
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          if (isActiveTrack && playbackState === "playing") {
                            void ipcPlayerTogglePause();
                          } else if (isActiveTrack && playbackState === "paused") {
                            void ipcPlayerResume();
                          } else {
                            void ensurePlayingForLocate(getCurrentPlayheadMs(), true).catch(onError);
                          }
                        }}
                        className="inline-flex h-6 w-6 items-center justify-center rounded-md border border-white/10 bg-white/[0.08] text-white transition hover:bg-white/16"
                        title={isActivePlaying ? "暂停" : "播放以听音定位"}
                      >
                        {isActivePlaying ? <Pause size={11} /> : <Play size={11} className="translate-x-[0.5px]" />}
                      </button>
                      <button
                        type="button"
                        onClick={() => handleStep(-5000)}
                        className="h-6 rounded-md border border-white/10 bg-white/[0.04] px-1.5 text-[10px] text-white/65 transition hover:bg-white/12 hover:text-white"
                        title="后退 5 秒"
                      >
                        -5s
                      </button>
                      <button
                        type="button"
                        onClick={() => handleStep(5000)}
                        className="h-6 rounded-md border border-white/10 bg-white/[0.04] px-1.5 text-[10px] text-white/65 transition hover:bg-white/12 hover:text-white"
                        title="前进 5 秒"
                      >
                        +5s
                      </button>

                      {/* Bilibili-style clickable inline timecode jump box */}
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
                          className="h-6 w-20 rounded-md border border-sky-400/70 bg-black/55 px-1.5 text-center font-mono text-xs font-semibold text-white outline-none selection:bg-sky-500 selection:text-white"
                          title="输入时间码（如 00:03 或 1:25.5）按回车跳转"
                        />
                      ) : (
                        <button
                          type="button"
                          onClick={handleOpenJumpEdit}
                          className="h-6 rounded-md border border-white/12 bg-white/[0.06] px-2 font-mono text-xs font-semibold text-white transition hover:border-sky-400/55 hover:bg-sky-500/15"
                          title="点击直接输入时间码跳转"
                        >
                          <span ref={liveTimeTextRef}>
                            {isActiveTrack ? formatTimecodePadded(latestTick.positionMs) : "00:00"}
                          </span>
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() => void handleCopyPlayhead()}
                        className="inline-flex h-6 items-center gap-1 rounded-md border border-white/10 bg-white/[0.05] px-2 text-[10px] text-white/75 transition hover:bg-white/12 hover:text-white"
                        title="复制当前时间码，方便粘贴到开始或结束输入框"
                      >
                        {copiedTime ? (
                          <>
                            <Check size={11} className="text-emerald-300" />
                            <span className="text-emerald-200">已复制</span>
                          </>
                        ) : (
                          <>
                            <Copy size={11} />
                            复制
                          </>
                        )}
                      </button>
                    </div>

                    <span>
                      原时长{" "}
                      <span className="font-mono text-white/80">
                        {totalDurationMs > 0 ? formatTimecodePadded(totalDurationMs) : "--:--"}
                      </span>
                    </span>
                  </div>

                  {/* Padded outer hit target so 0:00 and end edges are effortless to grab/click */}
                  <div
                    onPointerDown={handleTimelinePointerDown}
                    onPointerMove={handleTimelinePointerMove}
                    onPointerUp={handleTimelinePointerUp}
                    onPointerCancel={handleTimelinePointerUp}
                    className="-mx-2 cursor-ew-resize touch-none select-none px-2 py-2"
                    title="拖动或点击时间轴跳转到任意位置（可拖到最左端 0:00）"
                  >
                    <div
                      ref={timelineRef}
                      className="relative h-9 w-full rounded-xl bg-white/[0.08]"
                    >
                      {totalDurationMs > 0 &&
                        segments.map((seg) => {
                          const sMs = parseTimeMs(seg.startText);
                          const eMs = parseTimeMs(seg.endText);
                          if (sMs === null || eMs === null || eMs <= sMs) return null;
                          const left = Math.min(100, Math.max(0, (sMs / totalDurationMs) * 100));
                          const right = Math.min(100, Math.max(left, (eMs / totalDurationMs) * 100));
                          return (
                            <div
                              key={seg.id}
                              className="absolute inset-y-0 rounded-md bg-gradient-to-r from-indigo-400/75 to-sky-400/75"
                              style={{ left: `${left}%`, width: `${Math.max(0.8, right - left)}%` }}
                            >
                              {/* Left trim handle */}
                              <div
                                onPointerDown={handleEdgePointerDown(seg.id, "start")}
                                onPointerMove={handleEdgePointerMove}
                                onPointerUp={handleEdgePointerUp}
                                onPointerCancel={handleEdgePointerUp}
                                className="absolute -left-1 inset-y-0 z-10 w-2.5 cursor-ew-resize rounded-l-md bg-white/35 transition hover:bg-white/75"
                                title="拖动调整此段起点"
                              />
                              {/* Right trim handle */}
                              <div
                                onPointerDown={handleEdgePointerDown(seg.id, "end")}
                                onPointerMove={handleEdgePointerMove}
                                onPointerUp={handleEdgePointerUp}
                                onPointerCancel={handleEdgePointerUp}
                                className="absolute -right-1 inset-y-0 z-10 w-2.5 cursor-ew-resize rounded-r-md bg-white/35 transition hover:bg-white/75"
                                title="拖动调整此段终点"
                              />
                            </div>
                          );
                        })}

                      {/* Draggable playhead with knob */}
                      <div
                        ref={playheadRef}
                        className="pointer-events-none absolute -top-1 -bottom-1 z-20 w-0.5 -translate-x-1/2 bg-white shadow-[0_0_8px_rgba(255,255,255,0.95)]"
                        style={{
                          left:
                            isActiveTrack && totalDurationMs > 0
                              ? `${Math.min(100, Math.max(0, (latestTick.positionMs / totalDurationMs) * 100))}%`
                              : "0%",
                        }}
                      >
                        <div className="absolute -top-1 left-1/2 h-2.5 w-2.5 -translate-x-1/2 rounded-full bg-white shadow" />
                      </div>
                    </div>
                  </div>
                  <p className="mt-1 text-[10px] text-white/40">
                    可直接拖动白线或高亮片段左右边缘微调；点击上方时间数字可直接输入如 <span className="font-mono text-white/60">00:03</span> 回车跳转。
                  </p>
                </div>

                {/* Editable kept segments list */}
                <div className="space-y-2">
                  <div className="flex items-center justify-between px-1 text-[11px] text-white/55 tabular-nums">
                    <span>
                      保留 {parsedSegments.length} 段 · 有效时长 {formatMs(keptTotalMs)} /{" "}
                      {totalDurationMs > 0 ? formatMs(totalDurationMs) : "--:--"}
                    </span>
                    <button
                      type="button"
                      onClick={handleAddSegment}
                      className="inline-flex items-center gap-1 rounded-lg bg-white/[0.08] px-2.5 py-1 text-[11px] text-indigo-200 hover:bg-indigo-500/25"
                    >
                      <Plus size={12} />
                      添加保留片段
                    </button>
                  </div>

                  <div className="max-h-52 space-y-2 overflow-y-auto pr-1">
                    {segments.map((seg, idx) => {
                      const sMs = parseTimeMs(seg.startText);
                      const eMs = parseTimeMs(seg.endText);
                      const invalid = sMs === null || eMs === null || eMs <= sMs;
                      return (
                        <div
                          key={seg.id}
                          className={`flex flex-wrap items-center gap-2 rounded-xl border px-3 py-2.5 text-xs ${
                            invalid
                              ? "border-rose-400/40 bg-rose-500/10"
                              : "border-white/10 bg-white/[0.04]"
                          }`}
                        >
                          <span className="w-11 shrink-0 text-[11px] font-medium text-white/50 tabular-nums">
                            片段 {idx + 1}
                          </span>

                          <div className="flex items-center gap-1">
                            <input
                              value={seg.startText}
                              onChange={(e) =>
                                setSegments((prev) =>
                                  prev.map((x) =>
                                    x.id === seg.id ? { ...x, startText: e.target.value } : x,
                                  ),
                                )
                              }
                              placeholder="0:00"
                              className="w-20 rounded-lg border border-white/12 bg-black/30 px-2 py-1 text-center font-mono text-xs text-white tabular-nums outline-none focus:border-indigo-400 selection:bg-sky-500 selection:text-white"
                            />
                            <button
                              type="button"
                              onClick={() => handleSetFromLive(seg.id, "startText")}
                              className="rounded-md border border-white/10 bg-white/[0.05] px-1.5 py-1 text-[10px] text-indigo-200 hover:bg-indigo-500/25"
                              title="设为当前播放位置"
                            >
                              <Crosshair size={12} />
                            </button>
                          </div>

                          <span className="text-white/35">→</span>

                          <div className="flex items-center gap-1">
                            <input
                              value={seg.endText}
                              onChange={(e) =>
                                setSegments((prev) =>
                                  prev.map((x) =>
                                    x.id === seg.id ? { ...x, endText: e.target.value } : x,
                                  ),
                                )
                              }
                              placeholder="3:30"
                              className="w-20 rounded-lg border border-white/12 bg-black/30 px-2 py-1 text-center font-mono text-xs text-white tabular-nums outline-none focus:border-indigo-400 selection:bg-sky-500 selection:text-white"
                            />
                            <button
                              type="button"
                              onClick={() => handleSetFromLive(seg.id, "endText")}
                              className="rounded-md border border-white/10 bg-white/[0.05] px-1.5 py-1 text-[10px] text-indigo-200 hover:bg-indigo-500/25"
                              title="设为当前播放位置"
                            >
                              <Crosshair size={12} />
                            </button>
                          </div>

                          <div className="ml-auto flex items-center gap-1">
                            <button
                              type="button"
                              disabled={sMs === null}
                              onClick={() => sMs !== null && void ensurePlayingForLocate(sMs).catch(onError)}
                              className="inline-flex items-center gap-1 rounded-lg border border-white/10 px-2 py-1 text-[11px] text-white/75 hover:bg-white/10 disabled:opacity-40"
                              title="跳转到此段起点试听"
                            >
                              <Play size={11} />
                              试听
                            </button>
                            {segments.length > 1 && (
                              <button
                                type="button"
                                onClick={() =>
                                  setSegments((prev) => prev.filter((x) => x.id !== seg.id))
                                }
                                className="rounded-lg p-1.5 text-white/45 hover:bg-rose-500/20 hover:text-rose-200"
                                title="删除片段"
                              >
                                <Trash2 size={13} />
                              </button>
                            )}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              </div>
            )}

            {/* Footer */}
            <div className="mt-5 flex flex-wrap items-center justify-between gap-2 border-t border-white/10 pt-4">
              <div className="flex flex-wrap items-center gap-1.5">
                <button
                  type="button"
                  disabled={saving || !hasExistingClip}
                  onClick={() => void handleClearScope(activeCid > 0 ? "part" : "default")}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-white/12 px-3 py-2 text-xs text-white/75 transition hover:bg-white/10 disabled:opacity-35"
                >
                  <RotateCcw size={13} />
                  {activeCid > 0 ? "清除此分 P 剪辑" : "清除默认剪辑"}
                </button>
                {confirmClearAll ? (
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() => void handleClearScope("all_video")}
                    className="inline-flex items-center gap-1 rounded-xl border border-rose-400/50 bg-rose-500/25 px-3 py-2 text-xs font-medium text-rose-100 transition hover:bg-rose-500/35"
                  >
                    <Trash2 size={12} />
                    确认清除整视频全部剪辑
                  </button>
                ) : (
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() => setConfirmClearAll(true)}
                    className="inline-flex items-center gap-1 rounded-xl border border-white/10 px-2.5 py-2 text-[11px] text-white/50 transition hover:border-rose-400/35 hover:text-rose-200"
                    title="清除该 BV 下所有分 P 与默认剪辑"
                  >
                    <Trash2 size={12} />
                    清空整视频
                  </button>
                )}
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  disabled={saving || parsedSegments.length === 0}
                  onClick={() => void handleSave(true)}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-indigo-400/35 bg-indigo-500/15 px-3.5 py-2 text-xs font-medium text-indigo-100 transition hover:bg-indigo-500/25 disabled:opacity-40"
                >
                  <Play size={12} />
                  保存并试听
                </button>
                <button
                  type="button"
                  disabled={saving || parsedSegments.length === 0}
                  onClick={() => void handleSave(false)}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-gradient-to-r from-indigo-500 to-sky-500 px-5 py-2 text-xs font-semibold text-white shadow-lg transition hover:brightness-110 disabled:opacity-40"
                >
                  {saving && <Loader2 size={13} className="animate-spin" />}
                  保存截取
                </button>
              </div>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
