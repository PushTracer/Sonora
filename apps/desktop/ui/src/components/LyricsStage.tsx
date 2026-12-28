import { seekFromControl } from "../lib/transport";
import { LyricOptions,loadStyle } from "./LyricOptions";
import { ipcSearchCancel } from "../lib/ipc";
import { embeddedOffset, lyricIndexAt, parseLrcClient } from "../lib/lrc";
import { useEffect, useMemo, useRef, useState } from "react";
import { motion } from "motion/react";
import {
  Check,
  Clock,
  FileUp,
  History,
  Minus,
  PencilLine,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  X,
} from "lucide-react";
import {
  ipcLyricsGet,
  ipcLyricsImportLrc,
  ipcLyricsListRevisions,
  ipcLyricsPreviewRefresh,
  ipcLyricsRestoreRevision,
  ipcLyricsSearchCandidates,
  ipcLyricsSelectCandidate,
  ipcLyricsSetOffset,
  type LyricsCandidate,
  type LyricsRevision,
  type PlayableTrack,
} from "../lib/ipc";
import { latestSpectrum, latestTick, subscribeLiveSpectrum, subscribeLiveTick } from "../lib/liveBus";
import { SPRING_GENTLE } from "../lib/motion";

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

function fmtRevTime(unixSec: number): string {
  try {
    return new Date(unixSec * 1000).toLocaleString("zh-CN", {
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return String(unixSec);
  }
}

async function decodeLyricsFile(file: File): Promise<{ text: string; warning?: string }> {
  const buf = await file.arrayBuffer();
  const bytes = new Uint8Array(buf);
  // Check for NUL bytes (binary file)
  for (let i = 0; i < Math.min(bytes.length, 4096); i++) {
    if (bytes[i] === 0) {
      throw new Error("检测到二进制数据，请选择 UTF-8 或文本格式的 .lrc / .txt 歌词文件");
    }
  }
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    return { text };
  } catch {
    try {
      const text = new TextDecoder("gb18030", { fatal: false }).decode(bytes);
      return {
        text,
        warning: "原文件非 UTF-8 编码，已按 GB18030 尝试解码，如出现乱码请转为 UTF-8 后重试",
      };
    } catch {
      throw new Error("文件编码无法识别，请将歌词保存为 UTF-8 编码后重新导入");
    }
  }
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
  const [style,change]=useState(loadStyle);
  useEffect(()=>{
    if(!active){void ipcSearchCancel("lyrics"); void ipcSearchCancel("auto:main");}
    return ()=>{void ipcSearchCancel("lyrics"); void ipcSearchCancel("auto:main");};
  },[trackKey,active]);
  const [content, setContent] = useState("");
  const [source, setSource] = useState("loading");
  const [offsetMs, setOffsetMs] = useState(0);
  const [activeIdx, setActiveIdx] = useState(-1);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);
  const [manualPaused, setManualPaused] = useState(false);
  const [inlineNotice, setInlineNotice] = useState<string | null>(null);

  const [pickerOpen, setPickerOpen] = useState(false);
  const [pickerTitle, setPickerTitle] = useState("搜索并切换歌词");
  const [searchQ, setSearchQ] = useState(track.title);
  const [candidates, setCandidates] = useState<LyricsCandidate[]>([]);
  const [previewCand, setPreviewCand] = useState<LyricsCandidate | null>(null);
  const [searching, setSearching] = useState(false);
  const [rechecking, setRechecking] = useState(false);

  const [revisionsOpen, setRevisionsOpen] = useState(false);
  const [revisions, setRevisions] = useState<LyricsRevision[]>([]);
  const [loadingRevs, setLoadingRevs] = useState(false);

  const [editorOpen, setEditorOpen] = useState(false);
  const [draftText, setDraftText] = useState("");
  const [savingDraft, setSavingDraft] = useState(false);
  const editorRef = useRef<HTMLTextAreaElement>(null);

  const scrollRef = useRef<HTMLDivElement>(null);
  const lineRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const idleTimerRef = useRef<number | null>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);

  // Request sequence & track identity guards prevent stale async responses from clobbering newer edits or switched tracks.
  const activeTrackKeyRef = useRef(trackKey);
  activeTrackKeyRef.current = trackKey;
  const loadSeqRef = useRef(0);
  const searchSeqRef = useRef(0);

  const flashNotice = (msg: string) => {
    setInlineNotice(msg);
    window.setTimeout(() => {
      setInlineNotice((cur) => (cur === msg ? null : cur));
    }, 4000);
  };

  useEffect(() => {
    if (!active) return;
    const seq = ++loadSeqRef.current;
    searchSeqRef.current++;
    setSearching(false);setRechecking(false);setCandidates([]);setSearchQ(track.title);
    setSource("loading");
    setContent("");
    setOffsetMs(0);
    setManualPaused(false);
    setInlineNotice(null);
    setPickerOpen(false);
    setPreviewCand(null);
    setRevisionsOpen(false);
    setEditorOpen(false);

    ipcLyricsGet(track.bvid, track.cid, track.title, track.owner_name, false)
      .then((entry) => {
        if (loadSeqRef.current !== seq || activeTrackKeyRef.current !== trackKey) return;
        setContent(entry.content);
        setSource(entry.source);
        setOffsetMs(entry.offset_ms);
      })
      .catch(() => {
        if (loadSeqRef.current !== seq || activeTrackKeyRef.current !== trackKey) return;
        setSource("none");
      });
  }, [active, trackKey, track.bvid, track.cid, track.title, track.owner_name]);

  const lines = useMemo(() => parseLrcClient(content), [content]);
  const lastIdxRef = useRef(-1);
  useEffect(() => {
    if (!active) return;
    const update = () => {
      const target = latestTick.positionMs + offsetMs;
      const idx = lyricIndexAt(lines, target);
      if (idx !== lastIdxRef.current) {
        lineRefs.current[lastIdxRef.current]?.querySelectorAll("[data-word]").forEach(el=>el.removeAttribute("data-lit"));
        lastIdxRef.current = idx;
        setActiveIdx(idx);
      }
      if (lines[idx]?.words) {
        lineRefs.current[idx]?.querySelectorAll<HTMLElement>("[data-word]").forEach(el =>
          el.toggleAttribute("data-lit", Number(el.dataset.word) <= target));
      }
    };
    update();
    return subscribeLiveTick(update);
  }, [trackKey, active, lines, offsetMs]);

  useEffect(() => {
    if (manualPaused || lines.length === 0) return;
    const el = lineRefs.current[Math.max(0, activeIdx)];
    if (el && scrollRef.current) {
      el.scrollIntoView({ behavior: style.smooth && !matchMedia("(prefers-reduced-motion: reduce)").matches ? "smooth" : "instant", block: "center" });
    }
  }, [activeIdx, manualPaused, lines.length,style.smooth]);

  const handleUserScroll = () => {
    setManualPaused(true);
    if (idleTimerRef.current !== null) window.clearTimeout(idleTimerRef.current);
    idleTimerRef.current = window.setTimeout(() => setManualPaused(false), 3000);
  };

  // Serialize saves so rapid clicks cannot commit an older offset last.
  const pendingOffset = useRef(Promise.resolve());
  const adjustOffset = (delta: number) => {
    const key = trackKey;
    const next = offsetMs + delta;
    setOffsetMs(next);
    pendingOffset.current = pendingOffset.current.then(() => ipcLyricsSetOffset(key, next)).catch(() => {
      if (activeTrackKeyRef.current === key) {
        setOffsetMs((cur) => cur === next ? cur - delta : cur);
        flashNotice("保存歌词偏移失败");
      }
    });
  };

  // P02: Preview-only refresh — NEVER overwrites existing lyrics or offset unless user explicitly adopts a candidate.
  const handlePreviewRefresh = async () => {
    const seq = ++searchSeqRef.current;
    const key = trackKey;
    setRechecking(true);
    setInlineNotice(null);
    try {
      const list = await ipcLyricsPreviewRefresh(
        track.bvid,
        track.cid,
        track.title,
        track.owner_name,
      );
      if (searchSeqRef.current !== seq || activeTrackKeyRef.current !== key) return;
      if (list.length === 0) {
        flashNotice("未检出新字幕或在线歌词，已保留当前歌词与偏移");
        return;
      }
      setCandidates(list);
      setPreviewCand(list[0]);
      setPickerTitle("重检结果预览（采用后才替换当前歌词）");
      setSearchQ(track.title);
      setPickerOpen(true);
    } catch {
      if (searchSeqRef.current !== seq || activeTrackKeyRef.current !== key) return;
      flashNotice("网络异常或重检失败，已保留当前歌词与偏移");
    } finally {
      if (searchSeqRef.current === seq && activeTrackKeyRef.current === key) {
        setRechecking(false);
      }
    }
  };

  const handleSearchCandidates = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!searchQ.trim()) return;
    const seq = ++searchSeqRef.current;
    const key = trackKey;
    setSearching(true);
    try {
      const list = await ipcLyricsSearchCandidates(searchQ.trim(), track.owner_name);
      if (searchSeqRef.current !== seq || activeTrackKeyRef.current !== key) return;
      setCandidates(list);
      setPreviewCand(list[0] ?? null);
      if (list.length === 0) {
        flashNotice("未找到匹配歌词候选");
      }
    } catch {
      if (searchSeqRef.current === seq && activeTrackKeyRef.current === key) {
        flashNotice("搜索歌词失败，请稍后重试");
      }
    } finally {
      if (searchSeqRef.current === seq && activeTrackKeyRef.current === key) {
        setSearching(false);
      }
    }
  };

  const handleSelectCandidate = async (cand: LyricsCandidate) => {
    const key = trackKey;
    loadSeqRef.current++;
    try {
      const entry = await ipcLyricsSelectCandidate(key, cand);
      if (activeTrackKeyRef.current !== key) return;
      setContent(entry.content);
      setSource(entry.source);
      setOffsetMs(entry.offset_ms);
      setPickerOpen(false);
      setPreviewCand(null);
      flashNotice("已切换歌词，原版本已自动归档至历史记录");
    } catch (err) {
      flashNotice(err instanceof Error ? err.message : "应用候选歌词失败");
    }
  };

  const handleOpenRevisions = async () => {
    const key = trackKey;
    setRevisionsOpen(true);
    setLoadingRevs(true);
    try {
      const list = await ipcLyricsListRevisions(key);
      if (activeTrackKeyRef.current === key) {
        setRevisions(list);
      }
    } catch {
      if (activeTrackKeyRef.current === key) {
        flashNotice("读取歌词历史版本失败");
      }
    } finally {
      if (activeTrackKeyRef.current === key) {
        setLoadingRevs(false);
      }
    }
  };

  const handleRestoreRevision = async (rev: LyricsRevision) => {
    const key = trackKey;
    loadSeqRef.current++;
    try {
      const entry = await ipcLyricsRestoreRevision(key, rev.id);
      if (activeTrackKeyRef.current !== key) return;
      setContent(entry.content);
      setSource(entry.source);
      setOffsetMs(entry.offset_ms);
      setRevisionsOpen(false);
      flashNotice("已恢复所选历史版本与偏移");
    } catch {
      flashNotice("恢复历史版本失败");
    }
  };

  const handleImportFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    const key = trackKey;
    loadSeqRef.current++;
    try {
      const { text, warning } = await decodeLyricsFile(file);
      const entry = await ipcLyricsImportLrc(key, text, `导入文件: ${file.name}`);
      if (activeTrackKeyRef.current !== key) return;
      setContent(entry.content);
      setSource(entry.source);
      setOffsetMs(entry.offset_ms);
      flashNotice(warning ?? `已导入歌词文件「${file.name}」`);
    } catch (err) {
      flashNotice(err instanceof Error ? err.message : "导入歌词文件失败");
    }
  };

  const handleInsertTimestamp = () => {
    const tag = formatTs(latestTick.positionMs + offsetMs + embeddedOffset(draftText));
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
    const key = trackKey;
    loadSeqRef.current++;
    setSavingDraft(true);
    try {
      const entry = await ipcLyricsImportLrc(key, draftText, "手动编辑");
      if (activeTrackKeyRef.current !== key) return;
      setContent(entry.content);
      setSource(entry.source);
      setOffsetMs(entry.offset_ms);
      setEditorOpen(false);
      flashNotice("已保存自定义歌词并保留偏移设置");
    } catch (err) {
      flashNotice(err instanceof Error ? err.message : "保存歌词失败");
    } finally {
      if (activeTrackKeyRef.current === key) {
        setSavingDraft(false);
      }
    }
  };

  return (
    <div className="relative flex h-full min-h-0 flex-1 flex-col">
      {/* Hover-reveal toolbar overlaid at top so lyrics stay completely immersive */}
      <div className="group/toolbar absolute inset-x-0 top-0 z-10 flex min-h-[48px] flex-wrap items-center justify-between gap-2 pl-9 pr-4 pt-1 text-[11px] text-white/55">
        <div
          className={`flex w-full flex-wrap items-center justify-between gap-2 transition-opacity duration-200 ${
            editorOpen || pickerOpen || revisionsOpen || inlineNotice
              ? "opacity-100"
              : "opacity-0 has-[details[open]]:opacity-100 group-hover/toolbar:opacity-100 focus-within:opacity-100"
          }`}
        >
          <span className="tracking-wide">{sourceLabel(source)}</span>
          <div className="flex flex-wrap items-center gap-1.5">
            <LyricOptions key={trackKey} trackKey={trackKey} source={source} style={style} change={change}/>
            {lines.length > 0 && (
              <div className="flex items-center gap-1 rounded-full border border-white/10 bg-black/35 px-2 py-0.5 backdrop-blur-md tabular-nums">
                <button type="button" onClick={() => adjustOffset(-100)} className="hover:text-white" title="歌词延后 100ms">
                  <Minus size={11} />
                </button>
                <span className="px-1 text-[10px] text-white/75">{offsetMs >= 0 ? `+${offsetMs}` : offsetMs}ms</span>
                <button type="button" onClick={() => adjustOffset(100)} className="hover:text-white" title="歌词提前 100ms">
                  <Plus size={11} />
                </button>
              </div>
            )}
            <button
              type="button"
              disabled={rechecking}
              onClick={() => void handlePreviewRefresh()}
              className="inline-flex items-center gap-1 rounded-full border border-white/10 bg-black/35 px-2.5 py-1 text-white/75 backdrop-blur-md transition hover:bg-white/15 hover:text-white disabled:opacity-50"
              title="重新检查 B 站视频字幕与在线歌词（先预览，不直接覆盖）"
            >
              <RefreshCw size={11} className={rechecking ? "animate-spin" : ""} />
              {rechecking ? "重检中…" : "重检字幕"}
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
                setPickerTitle("搜索并切换歌词");
                setSearchQ(track.title);
                setPreviewCand(null);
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
            <button
              type="button"
              onClick={() => void handleOpenRevisions()}
              className="inline-flex items-center gap-1 rounded-full border border-white/10 bg-black/35 px-2.5 py-1 text-white/75 backdrop-blur-md transition hover:bg-white/15 hover:text-white"
              title="查看并恢复歌词历史版本"
            >
              <History size={11} />
              历史版本
            </button>
            <input ref={fileInputRef} type="file" accept=".lrc,.txt" className="hidden" onChange={(e) => void handleImportFile(e)} />
          </div>
        </div>
        {inlineNotice && (
          <div className="w-full rounded-xl border border-indigo-400/30 bg-black/65 px-3 py-1.5 text-[11px] text-indigo-100 backdrop-blur-md">
            {inlineNotice}
          </div>
        )}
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
            const blurPx = isActive || isHovered ? 0 : Math.min(style.blur, dist * 0.85);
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
                onClick={() => seekFromControl(Math.max(0, line.timeMs - offsetMs))}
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
                    fontFamily:style.font,fontSize:style.size,lineHeight:style.spacing,
                    textShadow: isActive ? "0 0 20px rgba(255,255,255,0.32)" : "none",
                  }}
                  className={`text-2xl font-bold leading-snug tracking-tight md:text-3xl ${
                    isActive ? "text-white" : "text-white/85"
                  }`}
                >
                  {line.words ? line.words.map((w,j)=><span key={j} data-word={w.start} className="data-[lit]:text-sky-300">{w.text}</span>):line.text}
                </div>
                {style.translation && line.translation && (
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
                支持直接粘贴纯文本歌词，或使用 [00:12.50] 时间轴格式；保存时自动保留当前偏移与历史记录
              </p>
            </div>
            <button aria-label="关闭"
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

      {/* Candidate picker & refresh preview drawer */}
      {pickerOpen && (
        <div
          className="glass-dock absolute inset-0 z-20 flex flex-col rounded-2xl p-4"
          style={{ background: "rgba(18, 20, 28, 0.94)" }}
        >
          <div className="mb-3 flex items-center justify-between">
            <span className="text-sm font-semibold text-white">{pickerTitle}</span>
            <button aria-label="关闭"
              type="button"
              onClick={() => {
                searchSeqRef.current++;void ipcSearchCancel("lyrics"); setSearching(false);
                setPickerOpen(false);
                setPreviewCand(null);
              }}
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
          <div className="grid min-h-0 flex-1 grid-cols-1 gap-3 md:grid-cols-2">
            <div className="space-y-1.5 overflow-y-auto pr-1">
              {candidates.map((c) => {
                const selected = previewCand?.id === c.id;
                return (
                  <button
                    key={c.id}
                    type="button"
                    onClick={() => setPreviewCand(c)}
                    className={`flex w-full items-center justify-between rounded-xl border px-3 py-2 text-left text-xs transition ${
                      selected
                        ? "border-indigo-400/60 bg-indigo-500/20"
                        : "border-white/10 bg-white/[0.05] hover:bg-white/12"
                    }`}
                  >
                    <div className="min-w-0">
                      <div className="truncate font-medium text-white/90">{c.title}</div>
                      <div className="truncate text-[11px] text-white/50">
                        {c.artist} · {c.source} {c.synced_lyrics ? "· 逐行同步" : "· 纯文本"}
                      </div>
                    </div>
                    <span className="ml-2 shrink-0 text-[11px] text-indigo-300">匹配 {c.confidence??0}% · 预览</span>
                  </button>
                );
              })}
            </div>
            <div className="flex min-h-0 flex-col rounded-xl border border-white/10 bg-black/30 p-3">
              {previewCand ? (
                <>
                  <div className="mb-2 flex items-center justify-between gap-2 text-[11px] text-white/60">
                    <span className="truncate">
                      预览：{previewCand.title} ({previewCand.source})
                    </span>
                    <button
                      type="button"
                      onClick={() => void handleSelectCandidate(previewCand)}
                      className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-indigo-500 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-indigo-400"
                    >
                      <Check size={11} />
                      采用此版本
                    </button>
                  </div>
                  <pre className="min-h-0 flex-1 overflow-y-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-white/75">
                    {previewCand.synced_lyrics || previewCand.plain_lyrics || "（无内容）"}
                  </pre>
                </>
              ) : (
                <div className="flex flex-1 items-center justify-center text-xs text-white/40">
                  点击左侧候选预览内容，确认后再替换
                </div>
              )}
            </div>
          </div>
          <div className="mt-3 flex justify-end">
            <button
              type="button"
              onClick={() => {
                setPickerOpen(false);
                setPreviewCand(null);
              }}
              className="rounded-xl border border-white/12 px-3 py-1.5 text-xs text-white/75 hover:bg-white/10"
            >
              保留当前歌词
            </button>
          </div>
        </div>
      )}

      {/* Revisions history drawer (P02) */}
      {revisionsOpen && (
        <div
          className="glass-dock absolute inset-0 z-25 flex flex-col rounded-2xl p-4"
          style={{ background: "rgba(18, 20, 28, 0.94)" }}
        >
          <div className="mb-3 flex items-center justify-between">
            <div>
              <h3 className="text-sm font-semibold text-white">歌词历史版本</h3>
              <p className="text-[11px] text-white/45">随时恢复之前的手写稿、导入稿或在线版本（含偏移）</p>
            </div>
            <button aria-label="关闭"
              type="button"
              onClick={() => setRevisionsOpen(false)}
              className="rounded-full p-1 text-white/60 hover:bg-white/10 hover:text-white"
            >
              <X size={15} />
            </button>
          </div>
          {loadingRevs ? (
            <div className="flex flex-1 items-center justify-center text-xs text-white/50">
              读取历史版本中…
            </div>
          ) : revisions.length === 0 ? (
            <div className="flex flex-1 items-center justify-center text-xs text-white/45">
              暂无历史版本记录
            </div>
          ) : (
            <div className="flex-1 space-y-2 overflow-y-auto pr-1">
              {revisions.map((rev) => (
                <div
                  key={rev.id}
                  className="rounded-xl border border-white/10 bg-white/[0.04] p-3 text-xs"
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="text-[11px] text-white/70 tabular-nums">
                      <span className="font-medium text-white">{sourceLabel(rev.source)}</span>
                      {" · "}
                      {rev.note || "修订"}
                      {" · 偏移 "}
                      {rev.offset_ms >= 0 ? `+${rev.offset_ms}` : rev.offset_ms}ms
                      {" · "}
                      {fmtRevTime(rev.created_at)}
                    </div>
                    <button
                      type="button"
                      onClick={() => void handleRestoreRevision(rev)}
                      className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-indigo-400/35 bg-indigo-500/25 px-2.5 py-1 text-[11px] text-indigo-100 hover:bg-indigo-500/40"
                    >
                      <RotateCcw size={11} />
                      恢复此版本
                    </button>
                  </div>
                  <p className="mt-1.5 line-clamp-2 whitespace-pre-line font-mono text-[11px] text-white/55">
                    {rev.content}
                  </p>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
