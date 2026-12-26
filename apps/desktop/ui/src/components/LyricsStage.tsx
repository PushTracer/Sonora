import { useEffect, useMemo, useRef, useState } from "react";
import { motion } from "motion/react";
import { Clock, FileUp, Minus, PencilLine, Plus, RefreshCw, Search, X } from "lucide-react";
import {
  ipcLyricsGet,
  ipcLyricsImportLrc,
  ipcLyricsSearchCandidates,
  ipcLyricsSelectCandidate,
  ipcLyricsSetOffset,
  ipcPlayerSeek,
  type LyricsCandidate,
  type PlayableTrack,
} from "../lib/ipc";
import { latestSpectrum, latestTick, subscribeLiveSpectrum, subscribeLiveTick } from "../lib/liveBus";
import { SPRING_GENTLE } from "../lib/motion";

export interface ParsedLyricLine {
  timeMs: number;
  text: string;
  translation?: string;
}

const TIME_TAG_RE = /\[(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?\]/g;

function formatTs(ms: number): string {
  const safe = Math.max(0, Math.round(ms));
  const mins = Math.floor(safe / 60_000);
  const secs = Math.floor((safe % 60_000) / 1000);
  const cs = Math.floor((safe % 1000) / 10);
  return `[${mins.toString().padStart(2, "0")}:${secs.toString().padStart(2, "0")}.${cs.toString().padStart(2, "0")}]`;
}

function sourceLabel(src: string): string {
  switch (src) {
    case "loading":
      return "正在匹配字幕 / 歌词…";
    case "bili_cc":
      return "来源: B 站视频字幕";
    case "local":
      return "来源: 自定义歌词";
    case "lrclib":
      return "来源: LRCLIB";
    case "netease":
      return "来源: 网易云歌词";
    default:
      return "暂无歌词（可手动输入）";
  }
}

function parseLrcClient(raw: string): ParsedLyricLine[] {
  const map = new Map<number, ParsedLyricLine>();
  for (const rawLine of raw.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    TIME_TAG_RE.lastIndex = 0;
    const times: number[] = [];
    let lastEnd = 0;
    let match: RegExpExecArray | null;
    while ((match = TIME_TAG_RE.exec(line)) !== null) {
      if (match.index !== lastEnd) break;
      lastEnd = match.index + match[0].length;
      const mins = Number(match[1]);
      const secs = Number(match[2]);
      const fracStr = match[3] ?? "";
      const fracMs =
        fracStr.length === 1
          ? Number(fracStr) * 100
          : fracStr.length === 2
            ? Number(fracStr) * 10
            : fracStr.length >= 3
              ? Number(fracStr.slice(0, 3))
              : 0;
      times.push(mins * 60_000 + secs * 1000 + fracMs);
    }
    if (times.length === 0) continue;
    const text = line.slice(lastEnd).trim();
    if (!text) continue;
    for (const ts of times) {
      const existing = map.get(ts);
      if (existing) {
        if (!existing.translation && existing.text !== text) {
          existing.translation = text;
        }
      } else {
        map.set(ts, { timeMs: ts, text });
      }
    }
  }
  return Array.from(map.values()).sort((a, b) => a.timeMs - b.timeMs);
}

export function SpectrumCanvas({ active, accentColor }: { active: boolean; accentColor?: string }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !active) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const topColor = "rgba(255,255,255,0.92)";
    const midColor = accentColor || "rgba(165,180,252,0.75)";
    const botColor = "rgba(255,255,255,0.12)";

    const draw = (bands: Float32Array) => {
      const w = canvas.width;
      const h = canvas.height;
      ctx.clearRect(0, 0, w, h);
      const barCount = 32;
      const gap = 4;
      const barW = Math.max(2, (w - gap * (barCount - 1)) / barCount);
      for (let i = 0; i < barCount; i++) {
        const val = Math.min(1, Math.max(0.03, bands[i] ?? latestSpectrum[i] ?? 0));
        const barH = val * (h - 6);
        const x = i * (barW + gap);
        const y = h - barH;
        const grad = ctx.createLinearGradient(0, y, 0, h);
        grad.addColorStop(0, topColor);
        grad.addColorStop(0.55, midColor);
        grad.addColorStop(1, botColor);
        ctx.fillStyle = grad;
        ctx.beginPath();
        ctx.roundRect(x, y, barW, barH, 3);
        ctx.fill();
      }
    };

    draw(latestSpectrum);
    return subscribeLiveSpectrum(draw);
  }, [active, accentColor]);

  return <canvas ref={canvasRef} width={320} height={56} className="h-14 w-80 max-w-full" />;
}

interface LyricsStageProps {
  track: PlayableTrack;
  active: boolean;
}

export function LyricsStage({ track, active }: LyricsStageProps) {
  const trackKey = `${track.bvid}:${track.cid}`;
  const [content, setContent] = useState("");
  const [source, setSource] = useState("loading");
  const [offsetMs, setOffsetMs] = useState(0);
  const [activeIdx, setActiveIdx] = useState(0);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);
  const [manualPaused, setManualPaused] = useState(false);

  const [pickerOpen, setPickerOpen] = useState(false);
  const [searchQ, setSearchQ] = useState(track.title);
  const [candidates, setCandidates] = useState<LyricsCandidate[]>([]);
  const [searching, setSearching] = useState(false);

  const [editorOpen, setEditorOpen] = useState(false);
  const [draftText, setDraftText] = useState("");
  const [savingDraft, setSavingDraft] = useState(false);
  const editorRef = useRef<HTMLTextAreaElement>(null);

  const scrollRef = useRef<HTMLDivElement>(null);
  const lineRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const idleTimerRef = useRef<number | null>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const fetchLyrics = (forceRefresh = false) => {
    setSource("loading");
    setActiveIdx(0);
    return ipcLyricsGet(track.bvid, track.cid, track.title, track.owner_name, forceRefresh)
      .then((entry) => {
        setContent(entry.content);
        setSource(entry.source);
        setOffsetMs(entry.offset_ms);
      })
      .catch(() => {
        setSource("none");
      });
  };

  useEffect(() => {
    let cancelled = false;
    setSource("loading");
    setContent("");
    setActiveIdx(0);
    ipcLyricsGet(track.bvid, track.cid, track.title, track.owner_name, false)
      .then((entry) => {
        if (cancelled) return;
        setContent(entry.content);
        setSource(entry.source);
        setOffsetMs(entry.offset_ms);
      })
      .catch(() => {
        if (!cancelled) setSource("none");
      });
    return () => {
      cancelled = true;
    };
  }, [track.bvid, track.cid, track.title, track.owner_name]);

  const lines = useMemo(() => parseLrcClient(content), [content]);
  const linesRef = useRef(lines);
  linesRef.current = lines;
  const offsetRef = useRef(offsetMs);
  offsetRef.current = offsetMs;
  const lastIdxRef = useRef(-1);

  useEffect(() => {
    if (!active) return;
    lastIdxRef.current = -1;
    return subscribeLiveTick((frame) => {
      const list = linesRef.current;
      if (list.length === 0) return;
      const target = frame.positionMs + offsetRef.current;
      let idx = 0;
      for (let i = 0; i < list.length; i++) {
        if (list[i].timeMs <= target) idx = i;
        else break;
      }
      if (idx !== lastIdxRef.current) {
        lastIdxRef.current = idx;
        setActiveIdx(idx);
      }
    });
  }, [trackKey, active]);

  useEffect(() => {
    if (manualPaused || lines.length === 0) return;
    const el = lineRefs.current[activeIdx];
    if (el && scrollRef.current) {
      el.scrollIntoView({ behavior: "smooth", block: "center" });
    }
  }, [activeIdx, manualPaused, lines.length]);

  const handleUserScroll = () => {
    setManualPaused(true);
    if (idleTimerRef.current !== null) window.clearTimeout(idleTimerRef.current);
    idleTimerRef.current = window.setTimeout(() => setManualPaused(false), 3000);
  };

  const adjustOffset = (delta: number) => {
    const next = offsetMs + delta;
    setOffsetMs(next);
    void ipcLyricsSetOffset(trackKey, next);
  };

  const handleSearchCandidates = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!searchQ.trim()) return;
    setSearching(true);
    try {
      const list = await ipcLyricsSearchCandidates(searchQ.trim(), track.owner_name);
      setCandidates(list);
    } finally {
      setSearching(false);
    }
  };

  const handleSelectCandidate = async (cand: LyricsCandidate) => {
    const entry = await ipcLyricsSelectCandidate(trackKey, cand);
    setContent(entry.content);
    setSource(entry.source);
    setOffsetMs(entry.offset_ms);
    setPickerOpen(false);
  };

  const handleImportFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const text = await file.text();
    const entry = await ipcLyricsImportLrc(trackKey, text);
    setContent(entry.content);
    setSource(entry.source);
    setOffsetMs(0);
  };

  const handleInsertTimestamp = () => {
    const tag = formatTs(latestTick.positionMs);
    const el = editorRef.current;
    if (!el) {
      setDraftText((prev) => (prev ? `${prev}\n${tag}` : tag));
      return;
    }
    const start = el.selectionStart ?? draftText.length;
    const end = el.selectionEnd ?? draftText.length;
    const next = `${draftText.slice(0, start)}${tag}${draftText.slice(end)}`;
    setDraftText(next);
    window.requestAnimationFrame(() => {
      el.focus();
      const pos = start + tag.length;
      el.setSelectionRange(pos, pos);
    });
  };

  const handleSaveEditor = async () => {
    setSavingDraft(true);
    try {
      const entry = await ipcLyricsImportLrc(trackKey, draftText);
      setContent(entry.content);
      setSource(entry.source);
      setOffsetMs(0);
      setEditorOpen(false);
    } finally {
      setSavingDraft(false);
    }
  };

  return (
    <div className="relative flex h-full min-h-0 flex-1 flex-col">
      {/* Hover-reveal toolbar overlaid at top so lyrics stay completely immersive */}
      <div className="group/toolbar absolute inset-x-0 top-0 z-10 flex min-h-[48px] flex-wrap items-center justify-between gap-2 pl-9 pr-4 pt-1 text-[11px] text-white/55">
        <div
          className={`flex w-full flex-wrap items-center justify-between gap-2 transition-opacity duration-200 ${
            editorOpen || pickerOpen
              ? "opacity-100"
              : "opacity-0 group-hover/toolbar:opacity-100 focus-within:opacity-100"
          }`}
        >
          <span className="tracking-wide">{sourceLabel(source)}</span>
          <div className="flex flex-wrap items-center gap-1.5">
            {lines.length > 0 && (
              <div className="flex items-center gap-1 rounded-full border border-white/10 bg-black/35 px-2 py-0.5 backdrop-blur-md tabular-nums">
                <button type="button" onClick={() => adjustOffset(-100)} className="hover:text-white" title="提前 100ms">
                  <Minus size={11} />
                </button>
                <span className="px-1 text-[10px] text-white/75">{offsetMs >= 0 ? `+${offsetMs}` : offsetMs}ms</span>
                <button type="button" onClick={() => adjustOffset(100)} className="hover:text-white" title="延后 100ms">
                  <Plus size={11} />
                </button>
              </div>
            )}
            <button
              type="button"
              onClick={() => void fetchLyrics(true)}
              className="inline-flex items-center gap-1 rounded-full border border-white/10 bg-black/35 px-2.5 py-1 text-white/75 backdrop-blur-md transition hover:bg-white/15 hover:text-white"
              title="重新检查 B 站视频字幕与在线歌词"
            >
              <RefreshCw size={11} />
              重检字幕
            </button>
            <button
              type="button"
              onClick={() => {
                setDraftText(content);
                setEditorOpen(true);
              }}
              className="inline-flex items-center gap-1 rounded-full border border-indigo-400/35 bg-indigo-500/25 px-2.5 py-1 text-indigo-100 backdrop-blur-md transition hover:bg-indigo-500/40"
            >
              <PencilLine size={11} />
              编辑 / 输入歌词
            </button>
            <button
              type="button"
              onClick={() => {
                setSearchQ(track.title);
                setPickerOpen(true);
              }}
              className="inline-flex items-center gap-1 rounded-full border border-white/10 bg-black/35 px-2.5 py-1 text-white/75 backdrop-blur-md transition hover:bg-white/15 hover:text-white"
            >
              <Search size={11} />
              搜索歌词
            </button>
            <button
              type="button"
              onClick={() => fileInputRef.current?.click()}
              className="inline-flex items-center gap-1 rounded-full border border-white/10 bg-black/35 px-2.5 py-1 text-white/75 backdrop-blur-md transition hover:bg-white/15 hover:text-white"
            >
              <FileUp size={11} />
              导入 LRC
            </button>
            <input ref={fileInputRef} type="file" accept=".lrc,.txt" className="hidden" onChange={(e) => void handleImportFile(e)} />
          </div>
        </div>
      </div>

      {/* Synced lyrics / Plain lyrics / Minimal spectrum fallback */}
      {lines.length > 0 ? (
        <div
          ref={scrollRef}
          onWheel={handleUserScroll}
          onTouchMove={handleUserScroll}
          className="no-scrollbar flex-1 space-y-5 overflow-y-auto overflow-x-hidden py-[30vh] pl-9 pr-12 [mask-image:linear-gradient(to_bottom,transparent,black_16%,black_84%,transparent)]"
        >
          {lines.map((line, i) => {
            const dist = Math.abs(i - activeIdx);
            const isActive = i === activeIdx;
            const isHovered = hoveredIdx === i;
            const blurPx = isActive || isHovered ? 0 : Math.min(3, dist * 0.85);
            const opacity = isActive || isHovered ? 1 : Math.max(0.24, 0.78 - dist * 0.14);

            return (
              <motion.button
                key={`${line.timeMs}-${i}`}
                ref={(el) => {
                  lineRefs.current[i] = el;
                }}
                type="button"
                onMouseEnter={() => setHoveredIdx(i)}
                onMouseLeave={() => setHoveredIdx(null)}
                onClick={() => void ipcPlayerSeek(Math.max(0, line.timeMs - offsetMs))}
                animate={{
                  scale: isActive ? 1.04 : 1,
                  opacity,
                }}
                transition={SPRING_GENTLE}
                style={{
                  filter: blurPx > 0 ? `blur(${blurPx.toFixed(2)}px)` : "none",
                  transformOrigin: "left center",
                }}
                className="block w-[94%] max-w-[94%] cursor-pointer whitespace-normal break-words text-left will-change-transform"
              >
                <div
                  style={{
                    textShadow: isActive ? "0 0 20px rgba(255,255,255,0.32)" : "none",
                  }}
                  className={`text-2xl font-bold leading-snug tracking-tight md:text-3xl ${
                    isActive ? "text-white" : "text-white/85"
                  }`}
                >
                  {line.text}
                </div>
                {line.translation && (
                  <div className="mt-1 text-base font-medium text-white/65">{line.translation}</div>
                )}
              </motion.button>
            );
          })}
        </div>
      ) : content.trim().length > 0 ? (
        <div className="flex-1 overflow-y-auto px-4 py-10">
          <div className="mx-auto max-w-xl space-y-4 text-center text-xl font-medium leading-relaxed text-white/82">
            {content.split(/\r?\n/).map((line, i) => (
              <p key={i} className={line.trim() ? "" : "h-3"}>
                {line}
              </p>
            ))}
          </div>
        </div>
      ) : (
        <div className="flex flex-1 flex-col items-center justify-center gap-5 text-center">
          <div className="text-sm font-medium text-white/55">
            {source === "loading" ? "正在读取 B 站视频字幕与在线歌词…" : "静享纯音乐律动"}
          </div>
          <SpectrumCanvas active={active} />
          {source !== "loading" && (
            <button
              type="button"
              onClick={() => {
                setDraftText("");
                setEditorOpen(true);
              }}
              className="mt-1 inline-flex items-center gap-1.5 rounded-full border border-white/15 bg-white/[0.07] px-4 py-1.5 text-xs text-white/85 transition hover:bg-white/14"
            >
              <PencilLine size={12} />
              手动输入歌词
            </button>
          )}
        </div>
      )}

      {/* Direct manual lyrics editor */}
      {editorOpen && (
        <div
          className="glass-dock absolute inset-0 z-30 flex flex-col rounded-2xl p-5"
          style={{ background: "rgba(18, 20, 28, 0.94)" }}
        >
          <div className="mb-3 flex items-center justify-between">
            <div>
              <h3 className="text-sm font-semibold text-white">编辑 / 输入歌词</h3>
              <p className="text-[11px] text-white/45">
                支持直接粘贴纯文本歌词，或使用 [00:12.50] 时间轴格式实现滚动同步
              </p>
            </div>
            <button
              type="button"
              onClick={() => setEditorOpen(false)}
              className="rounded-full p-1 text-white/60 hover:bg-white/10 hover:text-white"
            >
              <X size={15} />
            </button>
          </div>

          <textarea
            ref={editorRef}
            value={draftText}
            onChange={(e) => setDraftText(e.target.value)}
            placeholder={"在这里输入或粘贴歌词…\n例如：\n[00:12.50]第一句歌词\n[00:16.80]第二句歌词"}
            className="min-h-0 flex-1 resize-none rounded-xl border border-white/12 bg-black/30 p-3.5 font-mono text-xs leading-relaxed text-white placeholder-white/30 outline-none focus:border-indigo-400"
          />

          <div className="mt-3 flex items-center justify-between gap-2">
            <button
              type="button"
              onClick={handleInsertTimestamp}
              className="inline-flex items-center gap-1.5 rounded-xl border border-white/15 bg-white/[0.07] px-3 py-1.5 text-xs text-white/85 hover:bg-white/14"
            >
              <Clock size={12} />
              插入当前播放时间
            </button>
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => setEditorOpen(false)}
                className="rounded-xl border border-white/12 px-3.5 py-1.5 text-xs text-white/70 hover:bg-white/10"
              >
                取消
              </button>
              <button
                type="button"
                disabled={savingDraft}
                onClick={() => void handleSaveEditor()}
                className="rounded-xl bg-indigo-500 px-4 py-1.5 text-xs font-semibold text-white hover:bg-indigo-400 disabled:opacity-50"
              >
                {savingDraft ? "保存中…" : "保存歌词"}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Candidate picker drawer */}
      {pickerOpen && (
        <div
          className="glass-dock absolute inset-0 z-20 flex flex-col rounded-2xl p-4"
          style={{ background: "rgba(18, 20, 28, 0.94)" }}
        >
          <div className="mb-3 flex items-center justify-between">
            <span className="text-sm font-semibold text-white">搜索并切换歌词</span>
            <button
              type="button"
              onClick={() => setPickerOpen(false)}
              className="rounded-full p-1 text-white/60 hover:bg-white/10 hover:text-white"
            >
              <X size={15} />
            </button>
          </div>
          <form onSubmit={(e) => void handleSearchCandidates(e)} className="mb-3 flex gap-2">
            <input
              value={searchQ}
              onChange={(e) => setSearchQ(e.target.value)}
              className="flex-1 rounded-xl border border-white/12 bg-white/[0.06] px-3 py-1.5 text-xs text-white outline-none focus:border-indigo-400"
              placeholder="输入歌名…"
            />
            <button
              type="submit"
              disabled={searching}
              className="rounded-xl bg-indigo-500/80 px-3 py-1.5 text-xs font-medium text-white"
            >
              {searching ? "搜索中…" : "搜索"}
            </button>
          </form>
          <div className="flex-1 space-y-1.5 overflow-y-auto">
            {candidates.map((c) => (
              <button
                key={c.id}
                type="button"
                onClick={() => void handleSelectCandidate(c)}
                className="flex w-full items-center justify-between rounded-xl border border-white/10 bg-white/[0.05] px-3 py-2 text-left text-xs transition hover:bg-white/12"
              >
                <div className="min-w-0">
                  <div className="truncate font-medium text-white/90">{c.title}</div>
                  <div className="truncate text-[11px] text-white/50">
                    {c.artist} · {c.source} {c.synced_lyrics ? "· 逐行同步" : "· 纯文本"}
                  </div>
                </div>
                <span className="ml-2 shrink-0 text-indigo-300">使用</span>
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
