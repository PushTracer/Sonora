import { Dialog } from "./Dialog";
import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  AlertCircle,
  ChevronLeft,
  ChevronRight,
  Disc3,
  Link2,
  Loader2,
  Play,
  Search,
  SlidersHorizontal,
  Tag,
  X,
} from "lucide-react";
import {
  ipcLibrarySearchLocal,
  ipcResolveBiliVideo,
  ipcSearchBili,
  ipcSearchCancel,
  isBiliLinkOrId,
  isCancelledError,
  type LocalLibrarySearchHit,
  type LocalLibrarySortBy,
  type ResolvedBiliVideo,
  type Track,
  type TrackPart,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import { useLibraryStore } from "../store/libraryStore";
import { usePlayerStore } from "../store/playerStore";

interface CommandPaletteProps {
  onPlayTrack: (track: Track, part?: TrackPart, explicitCid?: number) => void;
}

const SORT_OPTIONS: Array<{ value: LocalLibrarySortBy; label: string }> = [
  { value: "added_at_desc", label: "最近添加" },
  { value: "added_at_asc", label: "最早添加" },
  { value: "play_count_desc", label: "播放最多" },
  { value: "play_count_asc", label: "播放最少" },
  { value: "owner_name_asc", label: "UP 主 A→Z" },
  { value: "owner_name_desc", label: "UP 主 Z→A" },
];

/**
 * Spotlight Command Palette (`⌘K` / `Ctrl+K`):
 * - Real SQLite local library search across title, artist, UP, part, tags, album & combined filters (L03)
 * - Unified BV / AV / full URL / `b23.tv` resolution preserving 1-based `?p=N` with out-of-range warnings (L02)
 * - Paginated & cancellable Bilibili remote search (L02)
 */
export function CommandPalette({ onPlayTrack }: CommandPaletteProps) {
  const open = usePlayerStore((s) => s.commandPaletteOpen);
  const setOpen = usePlayerStore((s) => s.setCommandPaletteOpen);
  const playlists = useLibraryStore((s) => s.playlists);

  const [query, setQuery] = useState("");
  const [showFilters, setShowFilters] = useState(false);
  const [playlistScope, setPlaylistScope] = useState<string>("");
  const [sortBy, setSortBy] = useState<LocalLibrarySortBy>("added_at_desc");
  const [artistFilter, setArtistFilter] = useState("");
  const [ownerFilter, setOwnerFilter] = useState("");
  const [partFilter, setPartFilter] = useState("");
  const [tagFilter, setTagFilter] = useState("");
  const [albumFilter, setAlbumFilter] = useState("");

  // Local library query state (L03)
  const [localHits, setLocalHits] = useState<LocalLibrarySearchHit[]>([]);
  const [localTotal, setLocalTotal] = useState(0);
  const [localPage, setLocalPage] = useState(1);
  const [localHasMore, setLocalHasMore] = useState(false);
  const [localElapsedMs, setLocalElapsedMs] = useState<number | null>(null);
  const [localLoading, setLocalLoading] = useState(false);

  // Remote search / link resolve state (L02)
  const [remoteResults, setRemoteResults] = useState<Track[]>([]);
  const [remotePage, setRemotePage] = useState(1);
  const [remoteHasMore, setRemoteHasMore] = useState(false);
  const [remoteTotal, setRemoteTotal] = useState(0);
  const [remoteQuery, setRemoteQuery] = useState("");
  const [remoteLoading, setRemoteLoading] = useState(false);
  const [remoteError, setRemoteError] = useState<string | null>(null);
  const [resolvedWarningVideo, setResolvedWarningVideo] = useState<ResolvedBiliVideo | null>(null);

  const inputRef = useRef<HTMLInputElement>(null);
  const localSeqRef = useRef(0);
  const remoteSeqRef = useRef(0);

  const isLink = isBiliLinkOrId(query);
  const hasActiveStructuredFilter = Boolean(
    playlistScope ||
      artistFilter.trim() ||
      ownerFilter.trim() ||
      partFilter.trim() ||
      tagFilter.trim() ||
      albumFilter.trim(),
  );

  useEffect(() => {
    if (open) {
      setQuery("");
      setRemoteResults([]);
      setRemotePage(1);
      setRemoteHasMore(false);
      setRemoteTotal(0);
      setRemoteQuery("");
      setRemoteError(null);
      setResolvedWarningVideo(null);
      window.setTimeout(() => inputRef.current?.focus(), 40);
    } else {
      localSeqRef.current += 1;
      remoteSeqRef.current += 1;
      setRemoteLoading(false);
      void ipcSearchCancel("palette");
    }
  }, [open]);

  const fetchLocalPage = async (page: number, append: boolean) => {
    const seq = ++localSeqRef.current;
    setLocalLoading(true);
    try {
      const res = await ipcLibrarySearchLocal({
        query: query.trim(),
        playlist_id: playlistScope || null,
        artist: artistFilter.trim() || null,
        owner_name: ownerFilter.trim() || null,
        part: partFilter.trim() || null,
        tag: tagFilter.trim() || null,
        album: albumFilter.trim() || null,
        sort_by: sortBy,
        page,
        page_size: 16,
      });
      if (localSeqRef.current !== seq) return;
      setLocalHits((prev) => (append ? [...prev, ...res.items] : res.items));
      setLocalTotal(res.total);
      setLocalPage(res.page);
      setLocalHasMore(res.has_more);
      setLocalElapsedMs(res.elapsed_ms);
    } finally {
      if (localSeqRef.current === seq) {
        setLocalLoading(false);
      }
    }
  };

  useEffect(() => {
    if (!open) return;
    const timer = window.setTimeout(() => {
      void fetchLocalPage(1, false);
    }, 90);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, query, playlistScope, sortBy, artistFilter, ownerFilter, partFilter, tagFilter, albumFilter]);

  const handleCancelRemote = () => {
    remoteSeqRef.current += 1;
    setRemoteLoading(false);
    void ipcSearchCancel("palette");
  };

  const runRemoteSearch = async (kw: string, page: number) => {
    const trimmed = kw.trim();
    if (!trimmed) return;
    const seq = ++remoteSeqRef.current;
    setRemoteLoading(true);
    setRemoteError(null);
    setResolvedWarningVideo(null);
    try {
      const res = await ipcSearchBili(trimmed, Math.max(1, page), "palette");
      if (remoteSeqRef.current !== seq) return;
      setRemoteResults(res.items);
      setRemotePage(res.page);
      setRemoteHasMore(res.has_more);
      setRemoteTotal(res.total);
      setRemoteQuery(trimmed);
    } catch (err) {
      if (remoteSeqRef.current !== seq || isCancelledError(err)) return;
      const msg =
        typeof err === "object" && err !== null && "message" in err
          ? String((err as { message: string }).message)
          : String(err);
      setRemoteError(msg);
    } finally {
      if (remoteSeqRef.current === seq) {
        setRemoteLoading(false);
      }
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = query.trim();
    if (!trimmed) return;

    if (isLink) {
      const seq = ++remoteSeqRef.current;
      setRemoteLoading(true);
      setRemoteError(null);
      setResolvedWarningVideo(null);
      try {
        const resolved = await ipcResolveBiliVideo(trimmed);
        if (remoteSeqRef.current !== seq) return;
        if (resolved.page_out_of_range) {
          setResolvedWarningVideo(resolved);
          return;
        }
        onPlayTrack(resolved.track, resolved.selected_part ?? undefined);
        setOpen(false);
      } catch (err) {
        if (remoteSeqRef.current !== seq || isCancelledError(err)) return;
        const msg =
          typeof err === "object" && err !== null && "message" in err
            ? String((err as { message: string }).message)
            : String(err);
        setRemoteError(msg);
      } finally {
        if (remoteSeqRef.current === seq) {
          setRemoteLoading(false);
        }
      }
      return;
    }

    await runRemoteSearch(trimmed, 1);
  };

  const clearStructuredFilters = () => {
    setPlaylistScope("");
    setArtistFilter("");
    setOwnerFilter("");
    setPartFilter("");
    setTagFilter("");
    setAlbumFilter("");
  };

  const playLocalHit = (hit: LocalLibrarySearchHit) => {
    const part: TrackPart | undefined =
      hit.cid > 0
        ? {
            bvid: hit.track.bvid,
            cid: hit.cid,
            page_num: hit.part_num ?? 1,
            part_title: hit.part_title ?? hit.custom_title ?? hit.track.title,
            duration_sec: hit.track.duration_sec,
          }
        : undefined;
    onPlayTrack(hit.track, part, hit.cid > 0 ? hit.cid : undefined);
    setOpen(false);
  };

  return (
    <AnimatePresence>
      {open && (
        <Dialog label="搜索曲库"
          className="fixed inset-0 z-50 flex items-start justify-center bg-black/55 pt-[10vh] backdrop-blur-md"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          onClick={() => setOpen(false)}
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.94, y: -12 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.95, y: -8 }}
            transition={SPRING_FLUID}
            onClick={(e) => e.stopPropagation()}
            className="glass-dock flex max-h-[78vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl"
            style={{ background: "rgba(22, 24, 34, 0.94)" }}
          >
            {/* Main input row */}
            <form
              onSubmit={(e) => void handleSubmit(e)}
              className="flex items-center gap-2.5 border-b border-white/10 px-4 py-3"
            >
              {isLink ? (
                <Link2 size={17} className="shrink-0 text-indigo-300" />
              ) : (
                <Search size={17} className="shrink-0 text-white/45" />
              )}
              <input
                ref={inputRef}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.stopPropagation();
                    setOpen(false);
                  }
                }}
                placeholder="检索本地曲库（支持 up: artist: tag: album: part:），或回车搜 B 站 / 直达 BV·av·b23.tv…"
                className="flex-1 bg-transparent text-sm text-white placeholder-white/40 outline-none"
              />
              {remoteLoading ? (
                <button
                  type="button"
                  onClick={handleCancelRemote}
                  className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-rose-400/35 bg-rose-500/20 px-2.5 py-1 text-[11px] text-rose-100 hover:bg-rose-500/30"
                >
                  <Loader2 size={11} className="animate-spin" />
                  取消
                </button>
              ) : (
                query.trim() && (
                  <button
                    type="submit"
                    className="shrink-0 rounded-lg bg-indigo-500/80 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-indigo-500"
                  >
                    {isLink ? "解析直达" : "搜 B 站"}
                  </button>
                )
              )}
              <button
                type="button"
                onClick={() => setShowFilters((v) => !v)}
                className={`inline-flex shrink-0 items-center gap-1 rounded-lg border px-2 py-1 text-[11px] transition ${
                  showFilters || hasActiveStructuredFilter
                    ? "border-indigo-400/45 bg-indigo-500/20 text-indigo-100"
                    : "border-white/10 bg-white/[0.04] text-white/60 hover:bg-white/10 hover:text-white"
                }`}
                title="组合筛选与排序"
              >
                <SlidersHorizontal size={12} />
                筛选
              </button>
              <kbd className="rounded bg-white/10 px-1.5 py-0.5 text-[10px] text-white/50">Esc</kbd>
            </form>

            {/* Quick scope + sort bar */}
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-white/[0.06] bg-white/[0.02] px-4 py-2 text-[11px]">
              <div className="flex flex-wrap items-center gap-2">
                <select
                  value={playlistScope}
                  onChange={(e) => setPlaylistScope(e.target.value)}
                  className="rounded-lg border border-white/10 bg-black/35 px-2 py-1 text-[11px] text-white/85 outline-none"
                  aria-label="曲库范围"
                >
                  <option value="">全部本地曲库</option>
                  {playlists.map((pl) => (
                    <option key={pl.id} value={pl.id}>
                      {pl.title} ({pl.item_count})
                    </option>
                  ))}
                </select>
                <select
                  value={sortBy}
                  onChange={(e) => setSortBy(e.target.value as LocalLibrarySortBy)}
                  className="rounded-lg border border-white/10 bg-black/35 px-2 py-1 text-[11px] text-white/85 outline-none"
                  aria-label="排序方式"
                >
                  {SORT_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      排序：{opt.label}
                    </option>
                  ))}
                </select>
                {hasActiveStructuredFilter && (
                  <button
                    type="button"
                    onClick={clearStructuredFilters}
                    className="inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-[10px] text-white/55 hover:bg-white/10 hover:text-white"
                  >
                    <X size={10} />
                    重置筛选
                  </button>
                )}
              </div>
              <span className="tabular-nums text-[10px] text-white/40">
                本地命中 {localTotal} 条
                {localElapsedMs !== null ? ` · ${localElapsedMs}ms` : ""}
              </span>
            </div>

            {/* Expandable combined filters */}
            {showFilters && (
              <div className="grid grid-cols-2 gap-2 border-b border-white/[0.06] bg-black/20 px-4 py-2.5 text-xs sm:grid-cols-5">
                <input
                  value={artistFilter}
                  onChange={(e) => setArtistFilter(e.target.value)}
                  placeholder="歌手 (artist:)"
                  className="rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1 text-[11px] text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                />
                <input
                  value={ownerFilter}
                  onChange={(e) => setOwnerFilter(e.target.value)}
                  placeholder="UP 主 (up:)"
                  className="rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1 text-[11px] text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                />
                <input
                  value={partFilter}
                  onChange={(e) => setPartFilter(e.target.value)}
                  placeholder="分 P (如 P2)"
                  className="rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1 text-[11px] text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                />
                <input
                  value={tagFilter}
                  onChange={(e) => setTagFilter(e.target.value)}
                  placeholder="标签 (tag:)"
                  className="rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1 text-[11px] text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                />
                <input
                  value={albumFilter}
                  onChange={(e) => setAlbumFilter(e.target.value)}
                  placeholder="专辑 (album:)"
                  className="rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1 text-[11px] text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                />
              </div>
            )}

            {/* Results body */}
            <div className="min-h-0 flex-1 overflow-y-auto p-2">
              {remoteError && (
                <div className="mb-2 flex items-center gap-2 rounded-xl border border-rose-400/35 bg-rose-500/15 px-3 py-2 text-xs text-rose-100">
                  <AlertCircle size={14} className="shrink-0" />
                  <span className="flex-1">{remoteError}</span>
                </div>
              )}

              {resolvedWarningVideo && (
                <div className="mb-2 rounded-xl border border-amber-400/35 bg-amber-500/12 p-3 text-xs text-amber-100">
                  <div className="flex items-start gap-2">
                    <AlertCircle size={14} className="mt-0.5 shrink-0 text-amber-300" />
                    <div className="flex-1">
                      <div className="font-medium text-amber-50">
                        {resolvedWarningVideo.warning ?? "指定分 P 超出范围"}
                      </div>
                      <div className="mt-0.5 text-[11px] text-amber-200/80">
                        {resolvedWarningVideo.track.title}（{resolvedWarningVideo.track.bvid}）· 请选择有效分 P 播放：
                      </div>
                    </div>
                  </div>
                  {resolvedWarningVideo.parts.length > 0 && (
                    <div className="mt-2.5 flex flex-wrap gap-1.5">
                      {resolvedWarningVideo.parts.map((part) => (
                        <button
                          key={part.cid}
                          type="button"
                          onClick={() => {
                            onPlayTrack(resolvedWarningVideo.track, part);
                            setOpen(false);
                          }}
                          className="inline-flex items-center gap-1 rounded-lg border border-amber-300/30 bg-black/30 px-2.5 py-1 text-[11px] text-white hover:bg-indigo-500/45"
                        >
                          <Play size={10} className="text-indigo-300" />
                          P{part.page_num} {part.part_title || `分 P ${part.page_num}`}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {/* Local library results (L03) */}
              <div className="mb-3">
                <div className="flex items-center justify-between px-2.5 py-1 text-[10px] font-medium uppercase tracking-wider text-white/40">
                  <span>真实本地曲库</span>
                  {localLoading && <Loader2 size={11} className="animate-spin text-indigo-300" />}
                </div>
                {localHits.length === 0 ? (
                  <div className="px-3 py-4 text-center text-xs text-white/35">
                    {localLoading
                      ? "正在检索本地曲库…"
                      : "本地曲库暂无匹配项，按回车可搜索 B 站或粘贴 BV / av / b23.tv 直达"}
                  </div>
                ) : (
                  <div className="space-y-0.5">
                    {localHits.map((hit) => {
                      const displayTitle = hit.custom_title || hit.track.title;
                      const displayArtist = hit.custom_artist || hit.track.owner_name;
                      return (
                        <button
                          key={hit.item_id}
                          type="button"
                          onClick={() => playLocalHit(hit)}
                          className="flex w-full items-center gap-2.5 rounded-xl px-3 py-2 text-left text-xs transition hover:bg-white/10"
                        >
                          <Play size={12} className="shrink-0 text-indigo-300" />
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1.5">
                              <span className="truncate font-medium text-white/92">
                                {displayTitle}
                              </span>
                              {hit.part_num && (
                                <span className="shrink-0 rounded bg-indigo-500/20 px-1.5 py-0.5 text-[10px] text-indigo-200">
                                  P{hit.part_num}
                                  {hit.part_title ? ` · ${hit.part_title}` : ""}
                                </span>
                              )}
                            </div>
                            <div className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[10px] text-white/45">
                              <span className="truncate">{displayArtist}</span>
                              {hit.custom_artist &&
                                hit.track.owner_name &&
                                hit.custom_artist !== hit.track.owner_name && (
                                  <span className="truncate text-white/35">
                                    UP: {hit.track.owner_name}
                                  </span>
                                )}
                              {hit.custom_album && (
                                <span className="inline-flex items-center gap-0.5 text-sky-200/75">
                                  <Disc3 size={9} />
                                  {hit.custom_album}
                                </span>
                              )}
                              {hit.tags.slice(0, 3).map((tag) => (
                                <span
                                  key={tag}
                                  className="inline-flex items-center gap-0.5 rounded bg-white/[0.07] px-1 py-0.2 text-[9px] text-white/60"
                                >
                                  <Tag size={8} />
                                  {tag}
                                </span>
                              ))}
                            </div>
                          </div>
                          <div className="flex shrink-0 flex-col items-end gap-0.5 text-[10px] text-white/40 tabular-nums">
                            <span className="rounded bg-white/[0.06] px-1.5 py-0.5 text-white/55">
                              {hit.playlist_title}
                            </span>
                            {hit.play_count > 0 && <span>播放 {hit.play_count} 次</span>}
                          </div>
                        </button>
                      );
                    })}
                    {localHasMore && (
                      <div className="pt-1 text-center">
                        <button
                          type="button"
                          disabled={localLoading}
                          onClick={() => void fetchLocalPage(localPage + 1, true)}
                          className="rounded-lg border border-white/10 bg-white/[0.05] px-3 py-1 text-[11px] text-white/75 hover:bg-white/10 disabled:opacity-40"
                        >
                          加载更多本地结果（已显示 {localHits.length} / {localTotal}）
                        </button>
                      </div>
                    )}
                  </div>
                )}
              </div>

              {/* Remote Bilibili search results (L02) */}
              {remoteResults.length > 0 && (
                <div>
                  <div className="flex items-center justify-between px-2.5 py-1 text-[10px] font-medium uppercase tracking-wider text-white/40">
                    <span>
                      B 站全站搜索 · 第 {remotePage} 页
                      {remoteTotal > 0 ? `（共约 ${remoteTotal} 条）` : ""}
                    </span>
                    {(remotePage > 1 || remoteHasMore) && (
                      <div className="flex items-center gap-1 normal-case">
                        <button
                          type="button"
                          disabled={remoteLoading || remotePage <= 1}
                          onClick={() => void runRemoteSearch(remoteQuery, remotePage - 1)}
                          className="inline-flex items-center gap-0.5 rounded bg-white/10 px-2 py-0.5 text-[10px] text-white/80 hover:bg-white/15 disabled:opacity-35"
                        >
                          <ChevronLeft size={11} />
                          上一页
                        </button>
                        <button
                          type="button"
                          disabled={remoteLoading || !remoteHasMore}
                          onClick={() => void runRemoteSearch(remoteQuery, remotePage + 1)}
                          className="inline-flex items-center gap-0.5 rounded bg-white/10 px-2 py-0.5 text-[10px] text-white/80 hover:bg-white/15 disabled:opacity-35"
                        >
                          下一页
                          <ChevronRight size={11} />
                        </button>
                      </div>
                    )}
                  </div>
                  {remoteResults.map((t) => (
                    <button
                      key={`rem-${t.bvid}`}
                      type="button"
                      onClick={() => {
                        onPlayTrack(t);
                        setOpen(false);
                      }}
                      className="flex w-full items-center gap-3 rounded-xl px-3 py-2 text-left text-xs transition hover:bg-white/10"
                    >
                      <Play size={12} className="shrink-0 text-sky-300" />
                      <span className="flex-1 truncate text-white/90">{t.title}</span>
                      <span className="truncate text-[11px] text-white/45">{t.owner_name}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          </motion.div>
        </Dialog>
      )}
    </AnimatePresence>
  );
}
