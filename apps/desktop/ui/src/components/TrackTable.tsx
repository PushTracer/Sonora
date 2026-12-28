import { TrackMenu, type MenuAction } from "./TrackMenu";
import { dragType } from "../lib/selection";
import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { motion } from "motion/react";
import {
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Heart,
  ListPlus,
  ListStart,
  Loader2,
  Pause,
  Pencil,
  Play,
  Replace,
  Scissors,
  Search,
  Sparkles,
  Square,
  Tag,
  Trash2,
} from "lucide-react";
import {
  sonoraCoverUrl,
  type PlayableTrack,
  type PlaybackState,
  type Track,
  type TrackPart,
} from "../lib/ipc";
import { SPRING_SNAPPY } from "../lib/motion";

export interface TrackRowMeta {
  itemId?: string;
  customTitle?: string | null;
  customArtist?: string | null;
  customAlbum?: string | null;
  customCoverHash?: string | null;
  tags?: string[];
}

const scrollPositions = new Map<string, number>();

interface TrackTableProps {
  scope: string;
  cids?: number[];
  locate: Pick<PlayableTrack, "bvid" | "cid"> | null;
  onDragRow: (index: number | null) => void;
  tracks: Track[];
  rowMeta?: Array<TrackRowMeta | undefined>;
  currentBvid: string | null;
  currentCid?: number | null;
  currentPartTitle?: string | null;
  playbackState?: PlaybackState;
  localFavoritedBvids: Set<string>;
  remoteFavoritedBvids?: Set<string>;
  syncRemoteOnHeart?: boolean;
  expandedParts: Record<string, TrackPart[]>;
  clippedBvids?: Set<string>;
  selectionMode?: boolean;
  selectedIndices?: Set<number>;
  onToggleSelect?: (index: number, shift: boolean) => void;
  onPlayTrack: (track: Track, index: number) => void;
  onPlayPart: (track: Track, part: TrackPart, index: number) => void;
  onToggleExpand: (track: Track) => void;
  onToggleFavorite: (track: Track, trackIndex?: number) => void;
  onFindAlternative: (track: Track) => void;
  onReplaceInvalid?: (track: Track, trackIndex?: number) => void;
  onAddPartToPlaylist: (track: Track, part?: TrackPart, trackIndex?: number) => void;
  onPlayNext?: (track: Track, part?: TrackPart, trackIndex?: number) => void;
  onEditMetadata?: (trackIndex: number) => void;
  onEditClip?: (track: Track, cid?: number, trackIndex?: number) => void;
  onRemoveItem?: (index: number) => void;
}

function formatDuration(sec: number): string {
  const m = Math.floor(sec / 60);
  const s = Math.max(0, Math.floor(sec % 60));
  return `${m}:${s.toString().padStart(2, "0")}`;
}

export function trackToPlayable(track: Track, part?: TrackPart): PlayableTrack {
  return {
    bvid: track.bvid,
    aid: track.aid,
    cid: part ? part.cid : 0,
    title: track.title,
    part_title: part ? part.part_title : null,
    owner_name: track.owner_name,
    cover_url: track.cover_url,
    cover_hash: track.cover_hash,
    duration_sec: part ? part.duration_sec : track.duration_sec,
  };
}

interface FlatRow {
  kind: "track" | "part";
  key: string;
  track: Track;
  trackIndex: number;
  part?: TrackPart;
}

export function locateRow(rows: FlatRow[], target: Pick<PlayableTrack, "bvid" | "cid">, cids?: number[]) {
  let parent = -1, part = -1;
  for (const [i, row] of rows.entries()) {
    if (row.track.bvid !== target.bvid) continue;
    const cid = cids?.[row.trackIndex] ?? 0;
    if (row.part) {
      if (row.part.cid === target.cid && part < 0) part = i;
    } else if (cid && cid === target.cid) return i;
    else if (!cid && parent < 0) parent = i;
  }
  return part >= 0 ? part : parent;
}

export function buildSelection(list: Track[], index: number, cids?: number[], parts: TrackPart[] = [], selected?: TrackPart) {
  const tracks: PlayableTrack[] = [];
  let start = -1;
  list.forEach((track, i) => {
    if (track.is_invalid) return;
    const cid = i === index && selected ? selected.cid : cids?.[i] ?? 0;
    if (i === index) {
      start = tracks.length;
      const matching = parts.findIndex(p => p.cid === cid);
      // An explicit playlist entry is a single part. Expand a parent or a
      // clicked child in place, without replacing a missing CID with P1.
      if (parts.length && (!cid || (selected && matching >= 0))) {
        start += Math.max(0, matching);
        for (const part of parts) tracks.push(trackToPlayable(track, part));
        return;
      }
    }
    const playable = trackToPlayable(track, i === index ? selected : undefined);
    playable.cid = cid;
    tracks.push(playable);
  });
  return { tracks, start };
}

/**
 * 120fps virtualized track list supporting 10,000+ rows, inline multi-P expansion,
 * spring heart burst sync, and invalid-track "search alternative" quick action.
 */
export function TrackTable({
  tracks, scope, cids, locate, onDragRow,
  rowMeta,
  currentBvid,
  currentCid = null,
  currentPartTitle = null,
  playbackState,
  localFavoritedBvids,
  remoteFavoritedBvids,
  syncRemoteOnHeart = false,
  expandedParts,
  clippedBvids,
  selectionMode = false,
  selectedIndices,
  onToggleSelect,
  onPlayTrack,
  onPlayPart,
  onToggleExpand,
  onToggleFavorite,
  onFindAlternative,
  onReplaceInvalid,
  onAddPartToPlaylist,
  onPlayNext,
  onEditMetadata,
  onEditClip,
  onRemoveItem,
}: TrackTableProps) {
  const parentRef = useRef<HTMLDivElement>(null);
  const [menu,setMenu] = useState<{ x:number; y:number; index:number; source:Track[] } | null>(null);
  const [burstId, setBurstId] = useState<string | null>(null);

  const rows = useMemo<FlatRow[]>(() => {
    const out: FlatRow[] = [];
    tracks.forEach((track, trackIndex) => {
      out.push({ kind: "track", key: `t:${track.bvid}:${trackIndex}`, track, trackIndex });
      const parts = expandedParts[track.bvid];
      if (parts && parts.length > 0) {
        parts.forEach((part) => {
          out.push({
            kind: "part",
            key: `p:${track.bvid}:${trackIndex}:${part.cid}`,
            track,
            trackIndex,
            part,
          });
        });
      }
    });
    return out;
  }, [tracks, expandedParts]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getItemKey: useCallback((index: number) => rows[index].key, [rows]),
    initialOffset: () => scrollPositions.get(scope) ?? 0,
    getScrollElement: () => parentRef.current,
    estimateSize: (index) => (rows[index]?.kind === "part" ? 42 : 60),
    overscan: 12,
  });

  const lastLocate = useRef(locate);
  useLayoutEffect(() => {
    if (!locate || lastLocate.current === locate) return;
    lastLocate.current = locate;
    const index = locateRow(rows, locate, cids);
    if (index >= 0) virtualizer.scrollToIndex(index, {align:"center"});
  }, [locate, rows, cids, virtualizer]);
  const actions: MenuAction[] = [];
  if (menu && menu.source === tracks) {
    const i = menu.index, t = tracks[i];
    if (!t.is_invalid) {
      actions.push({label:"立即播放",run:()=>onPlayTrack(t,i)});
      if (onPlayNext) actions.push({label:"下一首播放",run:()=>onPlayNext(t,undefined,i)});
    } else if (onReplaceInvalid) actions.push({label:"替换失效曲目",run:()=>onReplaceInvalid(t,i)});
    actions.push({label:"加入曲库…",run:()=>onAddPartToPlaylist(t,undefined,i)});
    if (onEditMetadata) actions.push({label:"编辑曲目信息",run:()=>onEditMetadata(i)});
    if (onEditClip) actions.push({label:"编辑剪辑",run:()=>onEditClip(t,undefined,i)});
    if (onRemoveItem) actions.push({label:"从曲库移除",run:()=>onRemoveItem(i),danger:true});
  }
  if (tracks.length === 0) {
    return null;
  }

  return (
    <div ref={parentRef} onScroll={e => scrollPositions.set(scope,e.currentTarget.scrollTop)} className="min-h-0 flex-1 overflow-y-auto pr-1">
      {menu && actions.length > 0 && <TrackMenu x={menu.x} y={menu.y} actions={actions} close={() => setMenu(null)}/>}
      <div
        className="relative w-full"
        style={{ height: `${virtualizer.getTotalSize()}px` }}
      >
        {virtualizer.getVirtualItems().map((vRow) => {
          const row = rows[vRow.index];
          if (!row) return null;

          if (row.kind === "part" && row.part) {
            const p = row.part;
            const isCurrentPart =
              currentBvid === row.track.bvid &&
              Boolean(currentCid && currentCid > 0 && currentCid === p.cid);
            const isPartBuffering = isCurrentPart && playbackState === "buffering";
            const isPartPaused = isCurrentPart && playbackState === "paused";
            return (
              <div
                key={row.key}
                className="absolute left-0 top-0 w-full px-1"
                style={{
                  height: `${vRow.size}px`,
                  transform: `translateY(${vRow.start}px)`,
                }}
              >
                <div
                  className={`ml-11 flex h-[36px] items-center gap-3 rounded-lg border px-3 text-xs transition ${
                    isCurrentPart
                      ? "border-indigo-400/45 bg-indigo-500/20 shadow-sm"
                      : "border-white/[0.05] bg-white/[0.03] hover:bg-white/[0.08]"
                  }`}
                  style={
                    isCurrentPart
                      ? { borderColor: "var(--accent-border)", background: "var(--accent-soft)" }
                      : undefined
                  }
                >
                  <span
                    className={`w-6 text-right text-[11px] tabular-nums ${
                      isCurrentPart ? "font-semibold text-indigo-200" : "text-white/35"
                    }`}
                  >
                    P{p.page_num}
                  </span>
                  <button
                    type="button"
                    onClick={() => onPlayPart(row.track, p, row.trackIndex)}
                    className={`flex min-w-0 flex-1 items-center gap-2 truncate text-left ${
                      isCurrentPart ? "font-medium text-white" : "text-white/80 hover:text-white"
                    }`}
                  >
                    {isPartBuffering ? (
                      <Loader2 size={12} className="shrink-0 animate-spin text-indigo-300" />
                    ) : isPartPaused ? (
                      <Pause size={11} strokeWidth={2.2} className="shrink-0 text-indigo-300" />
                    ) : isCurrentPart ? (
                      <Sparkles size={11} strokeWidth={2} className="shrink-0 text-indigo-300" />
                    ) : (
                      <Play size={11} strokeWidth={2} className="shrink-0 text-indigo-300" />
                    )}
                    <span className="truncate">{p.part_title || `分 P ${p.page_num}`}</span>
                    {isPartBuffering && (
                      <span className="shrink-0 rounded bg-indigo-500/30 px-1.5 py-0.5 text-[9.5px] font-medium text-indigo-100">
                        缓冲中
                      </span>
                    )}
                    {isCurrentPart && !isPartBuffering && !isPartPaused && (
                      <span className="shrink-0 rounded bg-indigo-500/30 px-1.5 py-0.5 text-[9.5px] font-medium text-indigo-100">
                        正在播放
                      </span>
                    )}
                    {isPartPaused && (
                      <span className="shrink-0 rounded bg-white/15 px-1.5 py-0.5 text-[9.5px] font-medium text-white/85">
                        已暂停
                      </span>
                    )}
                  </button>
                  {onPlayNext && (
                    <button
                      type="button"
                      onClick={() => onPlayNext(row.track, p)}
                      className="rounded p-1 text-white/40 transition hover:bg-white/10 hover:text-indigo-200"
                      title="下一首播放"
                    >
                      <ListStart size={13} strokeWidth={1.75} />
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => onEditClip?.(row.track, p.cid)}
                    className="rounded p-1 text-white/40 transition hover:bg-white/10 hover:text-indigo-200"
                    title="截取音频片段"
                  >
                    <Scissors size={13} strokeWidth={1.75} />
                  </button>
                  <button
                    type="button"
                    onClick={() => onAddPartToPlaylist(row.track, p)}
                    className="rounded p-1 text-white/40 transition hover:bg-white/10 hover:text-white"
                    title="加入曲库"
                  >
                    <ListPlus size={13} strokeWidth={1.75} />
                  </button>
                  <span className="w-12 text-right text-[11px] text-white/40 tabular-nums">
                    {formatDuration(p.duration_sec)}
                  </span>
                </div>
              </div>
            );
          }

          const { track, trackIndex } = row;
          const isCurrent = currentBvid === track.bvid && (!cids?.[trackIndex] || currentCid === cids[trackIndex]);
          const isBuffering = isCurrent && playbackState === "buffering";
          const isLocalFav = localFavoritedBvids.has(track.bvid);
          const isRemoteFav = Boolean(remoteFavoritedBvids?.has(track.bvid));
          const isExpanded = Boolean(expandedParts[track.bvid]);
          const isClipped = Boolean(clippedBvids?.has(track.bvid));
          const isSelected = Boolean(selectedIndices?.has(trackIndex));
          const meta = rowMeta?.[trackIndex];
          const displayTitle = meta?.customTitle?.trim() || track.title;
          const displayArtist = meta?.customArtist?.trim() || track.owner_name;
          const displayAlbum = meta?.customAlbum?.trim() || null;
          const displayTags = meta?.tags ?? [];
          const cover = sonoraCoverUrl(meta?.customCoverHash || track.cover_hash, 256);

          return (
            <div
              key={row.key}
              draggable
              onDragStart={e => {
                e.dataTransfer.setData(dragType, String(trackIndex));
                e.dataTransfer.effectAllowed = "copy";
                onDragRow(trackIndex);
              }}
              onDragEnd={() => onDragRow(null)}
              onClickCapture={e => {
                if (onToggleSelect && (e.shiftKey || e.ctrlKey || e.metaKey)) {
                  e.preventDefault(); e.stopPropagation(); onToggleSelect(trackIndex, e.shiftKey);
                }
              }}
              onContextMenu={e => {
                e.preventDefault();
                const rect = e.currentTarget.getBoundingClientRect();
                setMenu({x:e.clientX || rect.left+30,y:e.clientY || rect.top+20,index:trackIndex,source:tracks});
              }}
              className="absolute left-0 top-0 w-full pb-1.5"
              style={{
                height: `${vRow.size}px`,
                transform: `translateY(${vRow.start}px)`,
              }}
            >
              <div
                onClick={e => {
                  if ((e.target as Element).closest("button, a, input")) return;
                  if (selectionMode) onToggleSelect?.(trackIndex, false);
                  else if (!track.is_invalid) onPlayTrack(track, trackIndex);
                }}
                className={`group flex h-[54px] w-full items-center gap-3 rounded-xl border px-3 transition ${
                  isSelected
                    ? "border-sky-400/45 bg-sky-500/15"
                    : isCurrent
                      ? "border-indigo-400/35 bg-indigo-500/15"
                      : "border-white/[0.06] bg-white/[0.04] hover:bg-white/[0.08]"
                } ${track.is_invalid ? "opacity-55" : ""}`}
              >
                {selectionMode ? (
                  <button
                    type="button"
                    onClick={() => onToggleSelect?.(trackIndex, false)}
                    className="flex w-7 shrink-0 items-center justify-center text-sky-300"
                    title={isSelected ? "取消选择" : "选择"}
                  >
                    {isSelected ? <CheckSquare size={15} /> : <Square size={15} className="text-white/40" />}
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={() => !track.is_invalid && onPlayTrack(track, trackIndex)}
                    disabled={track.is_invalid}
                    className="flex w-7 shrink-0 items-center justify-center text-xs text-white/40 tabular-nums"
                  >
                    {isBuffering ? (
                      <Loader2 size={14} className="animate-spin text-indigo-300" />
                    ) : isCurrent ? (
                      <Sparkles size={13} className="text-indigo-300" />
                    ) : (
                      <>
                        <span className="group-hover:hidden">{trackIndex + 1}</span>
                        <Play size={13} strokeWidth={2} className="hidden text-white group-hover:inline" />
                      </>
                    )}
                  </button>
                )}

                <button
                  type="button"
                  onClick={() => selectionMode ? onToggleSelect?.(trackIndex, false) : !track.is_invalid && onPlayTrack(track, trackIndex)}
                  disabled={track.is_invalid}
                  className="h-10 w-14 shrink-0 overflow-hidden rounded-lg bg-white/10"
                >
                  {cover ? (
                    <img
                      src={cover}
                      draggable={false}
                      alt=""
                      loading="lazy"
                      onError={(e) => {
                        e.currentTarget.style.display = "none";
                      }}
                      className="h-full w-full object-cover"
                    />
                  ) : (
                    <div className="flex h-full w-full items-center justify-center text-[10px] text-white/30">
                      BV
                    </div>
                  )}
                </button>

                <button
                  type="button"
                  onClick={() =>
                    selectionMode
                      ? onToggleSelect?.(trackIndex, false)
                      : !track.is_invalid && onPlayTrack(track, trackIndex)
                  }
                  disabled={!selectionMode && track.is_invalid}
                  className="min-w-0 flex-1 text-left"
                >
                  <div className="truncate text-[13px] font-medium text-white/94">
                    {displayTitle}
                    {isBuffering && (
                      <span className="ml-2 inline-flex items-center gap-1 rounded bg-indigo-500/25 px-1.5 py-0.5 text-[10px] text-indigo-200">
                        <Loader2 size={9} className="animate-spin" />
                        缓冲中
                      </span>
                    )}
                    {isClipped && (
                      <span className="ml-2 inline-flex items-center gap-0.5 rounded bg-indigo-500/25 px-1.5 py-0.5 text-[10px] text-indigo-200">
                        <Scissors size={9} />
                        已截取
                      </span>
                    )}
                    {track.is_invalid && (
                      <span className="ml-2 rounded bg-white/10 px-1.5 py-0.5 text-[10px] text-white/70">
                        已失效
                      </span>
                    )}
                  </div>
                  <div className="mt-0.5 flex items-center gap-1.5 truncate text-[11px] text-white/48">
                    <span className="truncate">
                      {displayArtist}
                      {displayAlbum && ` · 《${displayAlbum}》`}
                      {track.page_count > 1 && ` · ${track.page_count}P 合集`}
                    </span>
                    {displayTags.slice(0, 3).map((tag) => (
                      <span
                        key={tag}
                        className="inline-flex shrink-0 items-center gap-0.5 rounded-full bg-white/10 px-1.5 py-0.2 text-[9.5px] text-white/75"
                      >
                        <Tag size={8} />
                        {tag}
                      </span>
                    ))}
                    {displayTags.length > 3 && (
                      <span className="shrink-0 text-[9.5px] text-white/45">
                        +{displayTags.length - 3}
                      </span>
                    )}
                    {isCurrent && track.page_count > 1 && currentPartTitle && (
                      <span className="shrink-0 rounded bg-indigo-500/20 px-1.5 py-0.5 text-[9.5px] text-indigo-200">
                        当前 · {currentPartTitle}
                      </span>
                    )}
                  </div>
                </button>

                {track.is_invalid ? (
                  <div className="flex items-center gap-1.5">
                    {onReplaceInvalid && (
                      <button
                        type="button"
                        onClick={() => onReplaceInvalid(track, trackIndex)}
                        className="inline-flex items-center gap-1 rounded-full border border-indigo-400/35 bg-indigo-500/20 px-2.5 py-1 text-[11px] text-indigo-100 transition hover:bg-indigo-500/35"
                        title="替换为新视频并保留剪辑与歌词"
                      >
                        <Replace size={11} strokeWidth={1.75} />
                        替换视频
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => onFindAlternative(track)}
                      className="inline-flex items-center gap-1 rounded-full border border-amber-400/30 bg-amber-400/10 px-2.5 py-1 text-[11px] text-amber-200 transition hover:bg-amber-400/20"
                    >
                      <Search size={11} strokeWidth={1.75} />
                      搜索替代源
                    </button>
                  </div>
                ) : (
                  <div className="flex items-center gap-1">
                    {track.page_count > 1 && (
                      <button
                        type="button"
                        onClick={() => onToggleExpand(track)}
                        className="inline-flex items-center gap-0.5 rounded-lg px-2 py-1 text-[11px] text-white/55 transition hover:bg-white/10 hover:text-white"
                        title="展开多 P 分集"
                      >
                        {isExpanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                        {track.page_count}P
                      </button>
                    )}

                    <motion.button
                      type="button"
                      whileTap={{ scale: 0.8 }}
                      animate={burstId === track.bvid ? { scale: [1, 1.32, 1] } : { scale: 1 }}
                      transition={SPRING_SNAPPY}
                      onClick={() => {
                        setBurstId(track.bvid);
                        window.setTimeout(() => setBurstId(null), 350);
                        onToggleFavorite(track, trackIndex);
                      }}
                      className={`relative rounded-lg p-1.5 transition hover:bg-white/10 ${
                        isLocalFav
                          ? "text-rose-400"
                          : isRemoteFav
                            ? "text-sky-300"
                            : "text-white/35 opacity-0 group-hover:opacity-100 hover:text-rose-300"
                      }`}
                      title={
                        isLocalFav && isRemoteFav
                          ? "已本地收藏且已同步至 B 站默认夹（点击取消）"
                          : isLocalFav
                            ? syncRemoteOnHeart
                              ? "已本地收藏（当前开启同步写入 B 站默认夹）"
                              : "已本地收藏（仅本地，未改动 B 站收藏夹）"
                            : isRemoteFav
                              ? "已在 B 站默认收藏夹中（点击加入本地收藏）"
                              : syncRemoteOnHeart
                                ? "本地收藏并写入 B 站默认收藏夹"
                                : "本地收藏（仅本地保存）"
                      }
                    >
                      <Heart size={14} strokeWidth={1.75} fill={isLocalFav ? "currentColor" : "none"} />
                      {isRemoteFav && (
                        <span className="absolute right-0.5 top-0.5 h-1.5 w-1.5 rounded-full bg-sky-400" />
                      )}
                    </motion.button>

                    {onPlayNext && (
                      <button
                        type="button"
                        onClick={() => onPlayNext(track, undefined, trackIndex)}
                        className="rounded-lg p-1.5 text-white/35 opacity-0 transition group-hover:opacity-100 hover:bg-white/10 hover:text-indigo-200"
                        title="下一首播放"
                      >
                        <ListStart size={14} strokeWidth={1.75} />
                      </button>
                    )}

                    {onEditMetadata && (
                      <button
                        type="button"
                        onClick={() => onEditMetadata(trackIndex)}
                        className="rounded-lg p-1.5 text-white/35 opacity-0 transition group-hover:opacity-100 hover:bg-white/10 hover:text-sky-200"
                        title="编辑曲名、歌手、专辑、封面与标签"
                      >
                        <Pencil size={13} strokeWidth={1.75} />
                      </button>
                    )}

                    {onEditClip && (
                      <button
                        type="button"
                        onClick={() => onEditClip(track, undefined, trackIndex)}
                        className={`rounded-lg p-1.5 transition hover:bg-white/10 ${
                          isClipped
                            ? "text-indigo-300"
                            : "text-white/35 opacity-0 group-hover:opacity-100 hover:text-indigo-200"
                        }`}
                        title="截取音频片段（时间码）"
                      >
                        <Scissors size={14} strokeWidth={1.75} />
                      </button>
                    )}

                    <button
                      type="button"
                      onClick={() => onAddPartToPlaylist(track, undefined, trackIndex)}
                      className="rounded-lg p-1.5 text-white/35 opacity-0 transition group-hover:opacity-100 hover:bg-white/10 hover:text-white"
                      title="加入曲库"
                    >
                      <ListPlus size={14} strokeWidth={1.75} />
                    </button>

                    {onRemoveItem && (
                      <button
                        type="button"
                        onClick={() => onRemoveItem(trackIndex)}
                        className="rounded-lg p-1.5 text-white/35 opacity-0 transition group-hover:opacity-100 hover:bg-rose-500/20 hover:text-rose-200"
                        title="从歌单快捷移除"
                      >
                        <Trash2 size={14} strokeWidth={1.75} />
                      </button>
                    )}
                  </div>
                )}

                <span className="w-12 shrink-0 text-right text-xs text-white/45 tabular-nums">
                  {formatDuration(track.duration_sec)}
                </span>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
