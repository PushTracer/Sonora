import {invoke} from "@tauri-apps/api/core";
import {ipcPlaylistList} from "../lib/ipc";
import { Dialog } from "./Dialog";
import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { AnimatePresence, motion } from "motion/react";
import {
  AlertCircle,
  ArrowLeft,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  FolderHeart,
  Image as ImageIcon,
  Link2,
  Loader2,
  LogIn,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Search,
  Trash2,
  X,
} from "lucide-react";
import {
  extractBiliTokens,
  ipcFavFetchRemoteFolders,
  ipcFavPreviewRemoteFolderPage,
  ipcPlaylistImportItems,
  ipcPlaylistSetSyncLink,
  ipcResolveBiliVideo,
  ipcSearchBili,
  ipcSearchCancel,
  ipcVideoGetParts,
  isCancelledError,
  sonoraCoverUrl,
  type FavFolder,
  type FolderTrackItem,
  type ImportPlaylistItem,
  type LocalPlaylist,
  type Track,
  type TrackPart,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import { useAuthStore } from "../store/authStore";

export type ImportModalTab = "manual" | "favorites";

const DEFAULT_LIBRARY_ID = "default_library";

interface ImportModalProps {
  open: boolean;
  initialTab: ImportModalTab;
  playlists: LocalPlaylist[];
  onClose: () => void;
  onImported: (playlist: LocalPlaylist) => void;
  onError: (err: unknown) => void;
}

interface StagedEntry {
  key: string;
  track: Track;
  cid: number;
  customTitle: string | null;
}

import { fmtDur, errMsg } from "../lib/format";

export function ImportModal({
  open,
  initialTab,
  playlists,
  onClose,
  onImported,
  onError,
}: ImportModalProps) {
  const account = useAuthStore((s) => s.account);
  const setLoginModalOpen = useAuthStore((s) => s.setLoginModalOpen);

  const [tab, setTab] = useState<ImportModalTab>(initialTab);
  const [targetMode, setTargetMode] = useState<"default" | "existing" | "new">("default");
  const [targetPlaylistId, setTargetPlaylistId] = useState<string>("");
  const [newPlaylistTitle, setNewPlaylistTitle] = useState("");
  const [alsoAddToDefault, setAlsoAddToDefault] = useState(true);
  const [scan,setScan]=useState("");
  const [importing, setImporting] = useState(false);

  // Manual tab state
  const [pasteInput, setPasteInput] = useState("");
  const [resolving, setResolving] = useState(false);
  const [pasteWarnings, setPasteWarnings] = useState<
    Array<{ id: string; message: string; track?: Track; parts?: TrackPart[] }>
  >([]);
  const [searchKw, setSearchKw] = useState("");
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchItems, setSearchItems] = useState<Track[]>([]);
  const [searchPage, setSearchPage] = useState(1);
  const [searchHasMore, setSearchHasMore] = useState(false);
  const [searchTotal, setSearchTotal] = useState(0);
  const [staged, setStaged] = useState<StagedEntry[]>([]);
  const [expandedParts, setExpandedParts] = useState<Record<string, TrackPart[]>>({});
  const searchSeqRef = useRef(0);

  // Favorites tab state (fast title-first progressive streaming + deferred lazy covers)
  const [remoteFolders, setRemoteFolders] = useState<FavFolder[]>([]);
  const [loadingFolders, setLoadingFolders] = useState(false);
  const [foldersError, setFoldersError] = useState<string | null>(null);
  const [chosenFolder, setChosenFolder] = useState<FavFolder | null>(null);
  const [folderItems, setFolderItems] = useState<FolderTrackItem[]>([]);
  const [loadingPages, setLoadingPages] = useState(false);
  const [pausedLoading, setPausedLoading] = useState(false);
  const [loadedPages, setLoadedPages] = useState(0);
  const [hasMorePages, setHasMorePages] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [showCovers, setShowCovers] = useState(false);
  const [removedBvids, setRemovedBvids] = useState<Set<string>>(new Set());
  const [filterText, setFilterText] = useState("");

  const wasOpenRef = useRef(false);
  const loadTokenRef = useRef(0);
  const pausedRef = useRef(false);
  const seenBvidsRef = useRef<Set<string>>(new Set());
  const previewScrollRef = useRef<HTMLDivElement>(null);

  const customPlaylists = useMemo(
    () => playlists.filter((p) => !(p.is_default || p.id === DEFAULT_LIBRARY_ID)),
    [playlists],
  );

  // Reset modal ONLY on closed -> open transition so background playlist updates never wipe state.
  useEffect(() => {
    const justOpened = open && !wasOpenRef.current;
    wasOpenRef.current = open;
    if (!open) {
      loadTokenRef.current += 1;
      searchSeqRef.current += 1;
      void ipcSearchCancel("import");
      return;
    }
    if (!justOpened) return;

    loadTokenRef.current += 1;
    searchSeqRef.current += 1;
    pausedRef.current = false;
    seenBvidsRef.current = new Set();
    setTab(initialTab);
    setChosenFolder(null);
    setFolderItems([]);
    setLoadingPages(false);
    setPausedLoading(false);
    setLoadedPages(0);
    setHasMorePages(false);
    setLoadError(null);
    setFoldersError(null);
    setShowCovers(false);
    setRemovedBvids(new Set());
    setFilterText("");
    setStaged([]);
    setSearchItems([]);
    setSearchPage(1);
    setSearchHasMore(false);
    setSearchTotal(0);
    setSearchLoading(false);
    setPasteInput("");
    setPasteWarnings([]);
    setExpandedParts({});
    setTargetMode("default");
    setTargetPlaylistId(customPlaylists[0]?.id ?? "");
    setNewPlaylistTitle("");
    setAlsoAddToDefault(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialTab]);

  const loadRemoteFolders = async () => {
    if (!account) return;
    setLoadingFolders(true);
    setFoldersError(null);
    try {
      const list = await ipcFavFetchRemoteFolders();
      setRemoteFolders(list);
    } catch (err) {
      setFoldersError(errMsg(err));
      onError(err);
    } finally {
      setLoadingFolders(false);
    }
  };

  // Enforce account isolation in UI when active account changes or logs out.
  useEffect(() => {
    setRemoteFolders([]);
    setChosenFolder(null);
    setFolderItems([]);
    setFoldersError(null);
  }, [account?.mid]);

  useEffect(() => {
    if (open && tab === "favorites" && account && remoteFolders.length === 0 && !loadingFolders) {
      void loadRemoteFolders();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, tab, account?.mid]);

  const streamFolderPages = async (folder: FavFolder, startPage: number) => {
    const token = ++loadTokenRef.current;
    pausedRef.current = false;
    setPausedLoading(false);
    setLoadingPages(true);
    setLoadError(null);

    let page = startPage;
    let keepGoing = true;
    try {
      while (keepGoing && page <= 100) {
        if (loadTokenRef.current !== token || pausedRef.current) {
          break;
        }
        const res = await ipcFavPreviewRemoteFolderPage(folder.media_id, folder.kind, page);
        if (loadTokenRef.current !== token) break;

        const fresh: FolderTrackItem[] = [];
        for (const item of res.items) {
          if (!seenBvidsRef.current.has(item.track.bvid)) {
            seenBvidsRef.current.add(item.track.bvid);
            fresh.push(item);
          }
        }
        if (fresh.length > 0) {
          setFolderItems((prev) => [...prev, ...fresh]);
        }
        setLoadedPages(page);
        setHasMorePages(res.has_more);
        keepGoing = res.has_more && res.items.length > 0;
        page += 1;
      }
      if (loadTokenRef.current === token && !pausedRef.current) {
        // Streaming completed cleanly — enable lazy covers for visible rows only.
        setShowCovers(true);
      }
    } catch (err) {
      if (loadTokenRef.current === token) {
        setLoadError(`第 ${page} 页加载失败：${errMsg(err)}`);
        setHasMorePages(true);
      }
    } finally {
      if (loadTokenRef.current === token) {
        setLoadingPages(false);
      }
    }
  };

  const handleOpenFolder = (folder: FavFolder) => {
    loadTokenRef.current += 1;
    pausedRef.current = false;
    seenBvidsRef.current = new Set();
    setChosenFolder(folder);
    setFolderItems([]);
    setRemovedBvids(new Set());
    setFilterText("");
    setLoadedPages(0);
    setHasMorePages(false);
    setLoadError(null);
    setShowCovers(false);
    setNewPlaylistTitle(folder.title);
    void streamFolderPages(folder, 1);
  };

  const handlePauseLoading = () => {
    pausedRef.current = true;
    setPausedLoading(true);
    setLoadingPages(false);
    setShowCovers(true);
  };

  const handleResumeLoading = () => {
    if (!chosenFolder) return;
    setShowCovers(false);
    void streamFolderPages(chosenFolder, loadedPages + 1);
  };

  const handleBackToFolders = () => {
    loadTokenRef.current += 1;
    pausedRef.current = false;
    setChosenFolder(null);
    setFolderItems([]);
    setLoadingPages(false);
    setPausedLoading(false);
    setLoadError(null);
    setLoadedPages(0);
    setHasMorePages(false);
    setShowCovers(false);
  };

  const addStaged = (track: Track, cid: number, customTitle: string | null = null) => {
    const key = `${track.bvid}:${cid}`;
    setStaged((prev) => {
      if (prev.some((e) => e.key === key)) return prev;
      return [...prev, { key, track, cid, customTitle }];
    });
  };

  const handleParsePaste = async () => {
    const tokens = extractBiliTokens(pasteInput);
    if (tokens.length === 0) return;

    setResolving(true);
    const warnings: Array<{ id: string; message: string; track?: Track; parts?: TrackPart[] }> = [];
    let stagedAny = false;
    try {
      for (let i = 0; i < tokens.length; i += 1) {
        const token = tokens[i];
        try {
          const resolved = await ipcResolveBiliVideo(token);
          if (resolved.parts.length > 1) {
            setExpandedParts((prev) => ({ ...prev, [resolved.track.bvid]: resolved.parts }));
          }
          if (resolved.page_out_of_range) {
            warnings.push({
              id: `${resolved.track.bvid}-${i}`,
              message: `${resolved.track.title}（${resolved.track.bvid}）：${resolved.warning ?? "指定分 P 超出范围"}`,
              track: resolved.track,
              parts: resolved.parts,
            });
            continue;
          }
          if (resolved.selected_part) {
            const label =
              resolved.requested_page != null
                ? resolved.selected_part.part_title || `P${resolved.selected_part.page_num}`
                : null;
            addStaged(resolved.track, resolved.selected_part.cid, label);
          } else {
            addStaged(resolved.track, resolved.parts[0]?.cid ?? 0, null);
          }
          stagedAny = true;
        } catch (err) {
          warnings.push({
            id: `err-${i}`,
            message: `「${token}」解析失败：${errMsg(err)}`,
          });
        }
      }
      setPasteWarnings(warnings);
      if (stagedAny && warnings.length === 0) {
        setPasteInput("");
      }
    } finally {
      setResolving(false);
    }
  };

  const handleCancelSearch = () => {
    searchSeqRef.current += 1;
    setSearchLoading(false);
    void ipcSearchCancel("import");
  };

  const runImportSearch = async (keyword: string, page: number) => {
    const trimmed = keyword.trim();
    if (!trimmed) return;
    const seq = ++searchSeqRef.current;
    setSearchLoading(true);
    try {
      const res = await ipcSearchBili(trimmed, Math.max(1, page), "import");
      if (searchSeqRef.current !== seq) return;
      setSearchItems(res.items);
      setSearchPage(res.page);
      setSearchHasMore(res.has_more);
      setSearchTotal(res.total);
    } catch (err) {
      if (searchSeqRef.current !== seq || isCancelledError(err)) return;
      onError(err);
    } finally {
      if (searchSeqRef.current === seq) {
        setSearchLoading(false);
      }
    }
  };

  const handleSearch = async (e: React.FormEvent) => {
    e.preventDefault();
    await runImportSearch(searchKw, 1);
  };

  const handleToggleExpand = async (track: Track) => {
    if (expandedParts[track.bvid]) {
      setExpandedParts((prev) => {
        const next = { ...prev };
        delete next[track.bvid];
        return next;
      });
      return;
    }
    try {
      const { parts } = await ipcVideoGetParts(track.bvid);
      setExpandedParts((prev) => ({ ...prev, [track.bvid]: parts }));
    } catch (err) {
      onError(err);
    }
  };

  const visibleFolderItems = useMemo(() => {
    const kw = filterText.trim().toLowerCase();
    return folderItems.filter((item) => {
      if (removedBvids.has(item.track.bvid)) return false;
      if (!kw) return true;
      return (
        item.track.title.toLowerCase().includes(kw) ||
        item.track.owner_name.toLowerCase().includes(kw)
      );
    });
  }, [folderItems, removedBvids, filterText]);

  const previewVirtualizer = useVirtualizer({
    count: visibleFolderItems.length,
    getScrollElement: () => previewScrollRef.current,
    estimateSize: () => 52,
    overscan: 8,
  });

  const handleRemoveInvalid = () => {
    setRemovedBvids((prev) => {
      const next = new Set(prev);
      folderItems.forEach((i) => {
        if (i.track.is_invalid) next.add(i.track.bvid);
      });
      return next;
    });
  };

  const handleConfirmImport = async () => {
    const importItems: ImportPlaylistItem[] =
      tab === "manual"
        ? staged.map((e) => ({
            track: e.track,
            cid: e.cid,
            custom_title: e.customTitle,
          }))
        : visibleFolderItems.map((i) => ({
            track: i.track,
            cid: 0,
            custom_title: null,
          }));

    if (importItems.length === 0) return;

    setImporting(true);
    try {
      let pid: string | null = DEFAULT_LIBRARY_ID;
      let newTitle: string | null = null;
      if (targetMode === "existing" && targetPlaylistId) {
        pid = targetPlaylistId;
      } else if (targetMode === "new") {
        pid = null;
        newTitle = newPlaylistTitle.trim() || chosenFolder?.title || "自定义曲库";
      }
      const result = await ipcPlaylistImportItems(
        pid,
        newTitle,
        importItems,
        targetMode === "default" ? false : alsoAddToDefault,
      );
      if (tab === "favorites" && chosenFolder && result.id !== DEFAULT_LIBRARY_ID) {
        void ipcPlaylistSetSyncLink(
          result.id,
          chosenFolder.media_id,
          chosenFolder.kind,
          chosenFolder.title,
        ).catch(() => {});
      }
      onImported(result);
      onClose();
    } catch (err) {
      onError(err);
    } finally {
      setImporting(false);
    }
  };

  const readyCount = tab === "manual" ? staged.length : visibleFolderItems.length;

  return (
    <AnimatePresence>
      {open && (
        <Dialog label="导入曲目"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-md"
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
            className="glass-dock flex max-h-[88vh] w-full max-w-3xl flex-col overflow-hidden rounded-3xl p-6"
            style={{ background: "var(--surface-modal)" }}
          >
            {scan && <p role="status" className="mb-3 text-xs text-indigo-200">{scan}</p>}
            {/* Header + tabs */}
            <div className="mb-4 flex items-center justify-between gap-4">
              <div className="flex items-center gap-2 rounded-full border border-white/10 bg-white/[0.04] p-1">
                <button
                  type="button"
                  onClick={() => setTab("manual")}
                  className={`rounded-full px-4 py-1.5 text-xs font-medium transition ${
                    tab === "manual" ? "bg-white text-neutral-950 shadow" : "text-white/65 hover:text-white"
                  }`}
                >
                  手动输入 BV / 搜索
                </button>
                <button
                  type="button"
                  onClick={() => setTab("favorites")}
                  className={`rounded-full px-4 py-1.5 text-xs font-medium transition ${
                    tab === "favorites" ? "bg-white text-neutral-950 shadow" : "text-white/65 hover:text-white"
                  }`}
                >
                  从 B 站收藏夹挑选
                </button>
                <button disabled={importing} className="rounded-full px-3 py-1.5 text-xs hover:bg-white/10" onClick={async()=>{
                  setImporting(true);setScan("选择目录后将扫描音频并加入自建曲库…");
                  try{
                    const result=await invoke<number[]|null>("scan_audio");
                    if(!result){setScan("");return}
                    const [added,moved,duplicates,skipped]=result;
                    setScan(`本地音乐 · 导入 ${added} 首，更新路径 ${moved} 个，重复 ${duplicates} 首，跳过 ${skipped} 个。移动文件后可重新扫描。`);
                    const list=(await ipcPlaylistList()).find(p=>p.id==="default_library");
                    if(list)onImported(list);
                  }catch(e){onError(e);setScan("")}finally{setImporting(false)}
                }}>本地目录</button>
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

            {/* Body */}
            <div className="min-h-0 flex-1 overflow-y-auto pr-1">
              {tab === "manual" ? (
                <div className="space-y-4">
                  {/* Batch BV / Link paste */}
                  <div className="rounded-2xl border border-white/10 bg-white/[0.03] p-4">
                    <div className="mb-2 flex items-center gap-2 text-xs font-medium text-white/85">
                      <Link2 size={14} className="text-indigo-300" />
                      批量粘贴 BV 号 / av 号 / 完整链接 / b23.tv（空格或换行分隔）
                    </div>
                    <textarea
                      value={pasteInput}
                      onChange={(e) => setPasteInput(e.target.value)}
                      rows={2}
                      placeholder="例如：BV1GJ411x7h7&#10;https://www.bilibili.com/video/BV..."
                      className="w-full resize-none rounded-xl border border-white/10 bg-black/25 px-3 py-2 text-xs text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                    />
                    <div className="mt-2 flex justify-end">
                      <button
                        type="button"
                        disabled={resolving || !pasteInput.trim()}
                        onClick={() => void handleParsePaste()}
                        className="inline-flex items-center gap-1.5 rounded-xl bg-indigo-500/85 px-3.5 py-1.5 text-xs font-medium text-white transition hover:bg-indigo-500 disabled:opacity-40"
                      >
                        {resolving && <Loader2 size={12} className="animate-spin" />}
                        解析并加入待导入
                      </button>
                    </div>
                    {pasteWarnings.length > 0 && (
                      <div className="mt-2.5 space-y-2">
                        {pasteWarnings.map((w) => (
                          <div
                            key={w.id}
                            className="rounded-xl border border-amber-400/35 bg-amber-500/12 px-3 py-2 text-[11px] text-amber-100"
                          >
                            <div className="flex items-start gap-1.5">
                              <AlertCircle size={13} className="mt-0.5 shrink-0 text-amber-300" />
                              <span className="flex-1">{w.message}</span>
                            </div>
                            {w.track && w.parts && w.parts.length > 0 && (
                              <div className="mt-2 flex flex-wrap gap-1.5">
                                {w.parts.map((p) => (
                                  <button
                                    key={p.cid}
                                    type="button"
                                    onClick={() => {
                                      addStaged(w.track!, p.cid, p.part_title || `P${p.page_num}`);
                                      setPasteWarnings((prev) => prev.filter((item) => item.id !== w.id));
                                    }}
                                    className="rounded-lg border border-amber-300/30 bg-black/25 px-2 py-0.5 text-[10px] text-amber-50 hover:bg-indigo-500/45"
                                  >
                                    + P{p.page_num} {p.part_title || `分 P ${p.page_num}`}
                                  </button>
                                ))}
                              </div>
                            )}
                          </div>
                        ))}
                      </div>
                    )}
                  </div>

                  {/* Keyword search */}
                  <form onSubmit={(e) => void handleSearch(e)} className="flex gap-2">
                    <div className="relative flex-1">
                      <Search size={14} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-white/40" />
                      <input
                        value={searchKw}
                        onChange={(e) => setSearchKw(e.target.value)}
                        placeholder="或输入关键词搜索 B 站音乐…"
                        className="w-full rounded-xl border border-white/10 bg-white/[0.05] py-2 pl-9 pr-3 text-xs text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                      />
                    </div>
                    {searchLoading ? (
                      <button
                        type="button"
                        onClick={handleCancelSearch}
                        className="inline-flex items-center gap-1 rounded-xl border border-rose-400/35 bg-rose-500/20 px-4 py-2 text-xs text-rose-100 hover:bg-rose-500/30"
                      >
                        <Loader2 size={12} className="animate-spin" />
                        取消
                      </button>
                    ) : (
                      <button
                        type="submit"
                        className="rounded-xl border border-white/12 bg-white/[0.08] px-4 py-2 text-xs text-white hover:bg-white/15"
                      >
                        搜索
                      </button>
                    )}
                  </form>

                  {searchItems.length > 0 && (
                    <div className="space-y-1">
                      <div className="flex items-center justify-between px-1 text-[10px] font-medium uppercase tracking-wider text-white/40">
                        <span>
                          搜索结果 · 第 {searchPage} 页（{searchItems.length} 条{searchTotal > 0 ? ` / 共约 ${searchTotal} 条` : ""}）
                        </span>
                        {(searchPage > 1 || searchHasMore) && (
                          <div className="flex items-center gap-1 normal-case">
                            <button
                              type="button"
                              disabled={searchLoading || searchPage <= 1}
                              onClick={() => void runImportSearch(searchKw, searchPage - 1)}
                              className="inline-flex items-center gap-0.5 rounded bg-white/10 px-2 py-0.5 text-[10px] text-white/80 hover:bg-white/15 disabled:opacity-35"
                            >
                              <ChevronLeft size={11} />
                              上一页
                            </button>
                            <button
                              type="button"
                              disabled={searchLoading || !searchHasMore}
                              onClick={() => void runImportSearch(searchKw, searchPage + 1)}
                              className="inline-flex items-center gap-0.5 rounded bg-white/10 px-2 py-0.5 text-[10px] text-white/80 hover:bg-white/15 disabled:opacity-35"
                            >
                              下一页
                              <ChevronRight size={11} />
                            </button>
                          </div>
                        )}
                      </div>
                      {searchItems.map((t) => (
                        <div
                          key={`sr-${t.bvid}`}
                          className="flex items-center gap-2.5 rounded-xl border border-white/[0.06] bg-white/[0.04] px-3 py-2 text-xs"
                        >
                          <div className="min-w-0 flex-1">
                            <div className="truncate font-medium text-white/90">{t.title}</div>
                            <div className="truncate text-[10px] text-white/45">{t.owner_name} · {fmtDur(t.duration_sec)}</div>
                          </div>
                          <button
                            type="button"
                            onClick={() => addStaged(t, 0)}
                            className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-white/10 px-2.5 py-1 text-[11px] text-white/90 hover:bg-indigo-500/80"
                          >
                            <Plus size={12} />
                            加入
                          </button>
                        </div>
                      ))}
                    </div>
                  )}

                  {/* Staging list */}
                  <div className="space-y-1.5">
                    <div className="flex items-center justify-between px-1 text-[11px] text-white/55 tabular-nums">
                      <span>待导入列表（{staged.length} 首）</span>
                      {staged.length > 0 && (
                        <button type="button" onClick={() => setStaged([])} className="text-white/40 hover:text-rose-300">
                          清空
                        </button>
                      )}
                    </div>
                    {staged.length === 0 ? (
                      <div className="rounded-xl border border-dashed border-white/10 py-6 text-center text-xs text-white/35">
                        粘贴 BV 号/链接或搜索添加想收入曲库的曲目
                      </div>
                    ) : (
                      staged.map((entry) => {
                        const parts = expandedParts[entry.track.bvid];
                        return (
                          <div key={entry.key} className="rounded-xl border border-white/10 bg-white/[0.04] px-3 py-2 text-xs">
                            <div className="flex items-center gap-2.5">
                              <div className="min-w-0 flex-1">
                                <div className="truncate font-medium text-white/92">
                                  {entry.customTitle || entry.track.title}
                                </div>
                                <div className="truncate text-[10px] text-white/45">
                                  {entry.track.owner_name} · {entry.track.bvid}
                                  {entry.track.page_count > 1 && ` · ${entry.track.page_count}P`}
                                </div>
                              </div>
                              {entry.track.page_count > 1 && (
                                <button
                                  type="button"
                                  onClick={() => void handleToggleExpand(entry.track)}
                                  className="inline-flex items-center gap-0.5 rounded px-1.5 py-0.5 text-[10px] text-indigo-300 hover:bg-white/10"
                                >
                                  {parts ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                                  选分 P
                                </button>
                              )}
                              <button
                                type="button"
                                onClick={() => setStaged((prev) => prev.filter((e) => e.key !== entry.key))}
                                className="rounded p-1 text-white/45 hover:bg-white/10 hover:text-rose-300"
                                title="移除"
                              >
                                <X size={13} />
                              </button>
                            </div>
                            {parts && parts.length > 1 && (
                              <div className="mt-2 flex flex-wrap gap-1.5 border-t border-white/[0.06] pt-2">
                                {parts.map((p) => (
                                  <button
                                    key={p.cid}
                                    type="button"
                                    onClick={() => addStaged(entry.track, p.cid, p.part_title || `P${p.page_num}`)}
                                    className="rounded-lg border border-white/10 bg-white/[0.05] px-2 py-0.5 text-[10px] text-white/75 hover:bg-indigo-500/40 hover:text-white"
                                  >
                                    + P{p.page_num} {p.part_title}
                                  </button>
                                ))}
                              </div>
                            )}
                          </div>
                        );
                      })
                    )}
                  </div>
                </div>
              ) : !account ? (
                <div className="flex flex-col items-center justify-center py-16 text-center">
                  <FolderHeart size={36} className="mb-3 text-white/25" />
                  <p className="text-sm font-medium text-white/80">登录后可选择要导入的 B 站收藏夹</p>
                  <p className="mt-1 text-xs text-white/45">不会自动拉取全部收藏夹，仅按你的选择挑选引入</p>
                  <button
                    type="button"
                    onClick={() => {
                      onClose();
                      setLoginModalOpen(true);
                    }}
                    className="mt-5 inline-flex items-center gap-2 rounded-xl bg-gradient-to-r from-indigo-500 to-sky-500 px-5 py-2.5 text-xs font-semibold text-white"
                  >
                    <LogIn size={14} />
                    扫码登录 B 站
                  </button>
                </div>
              ) : !chosenFolder ? (
                <div>
                  <div className="mb-3 flex items-center justify-between text-xs text-white/55">
                    <span>先快速拉取标题与时长，后按需懒加载封面，支持大收藏夹</span>
                    <button type="button" onClick={() => void loadRemoteFolders()} className="text-indigo-300 hover:underline">
                      刷新列表
                    </button>
                  </div>
                  {foldersError && (
                    <div className="mb-3 flex items-center gap-2 rounded-xl border border-rose-400/35 bg-rose-500/15 px-3 py-2 text-xs text-rose-100">
                      <AlertCircle size={14} className="shrink-0" />
                      <span className="flex-1 truncate">{foldersError}</span>
                      <button
                        type="button"
                        onClick={() => void loadRemoteFolders()}
                        className="shrink-0 rounded-lg bg-white/10 px-2 py-0.5 text-[11px] hover:bg-white/20"
                      >
                        重试
                      </button>
                    </div>
                  )}
                  {loadingFolders ? (
                    <div className="flex items-center justify-center py-14 text-xs text-white/50">
                      <Loader2 size={16} className="mr-2 animate-spin" />
                      正在读取 B 站收藏夹…
                    </div>
                  ) : (
                    <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                      {remoteFolders.map((f) => (
                        <button
                          key={`${f.kind}-${f.media_id}`}
                          type="button"
                          onClick={() => handleOpenFolder(f)}
                          className="glass-card flex items-center justify-between rounded-xl px-4 py-3 text-left transition hover:border-indigo-400/40"
                        >
                          <div className="flex min-w-0 items-center gap-2.5">
                            <FolderHeart size={16} className="shrink-0 text-indigo-300" />
                            <div className="min-w-0">
                              <div className="truncate text-xs font-medium text-white/92">{f.title}</div>
                              <div className="text-[10px] text-white/45">
                                {f.kind === "created"
                                  ? "创建的收藏夹"
                                  : f.kind === "season"
                                    ? "收藏的合集"
                                    : "收藏的收藏夹"}
                              </div>
                            </div>
                          </div>
                          <span className="ml-2 shrink-0 text-[11px] text-white/45 tabular-nums">
                            {f.media_count}
                          </span>
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              ) : (
                <div className="space-y-3">
                  {/* Curation toolbar */}
                  <div className="flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      onClick={handleBackToFolders}
                      className="inline-flex items-center gap-1 rounded-lg border border-white/12 px-2.5 py-1.5 text-xs text-white/75 hover:bg-white/10"
                    >
                      <ArrowLeft size={13} />
                      返回
                    </button>
                    <input
                      value={filterText}
                      onChange={(e) => setFilterText(e.target.value)}
                      placeholder="筛选标题或 UP 主…"
                      className="min-w-[160px] flex-1 rounded-lg border border-white/10 bg-white/[0.05] px-3 py-1.5 text-xs text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                    />
                    <button
                      type="button"
                      onClick={() => setShowCovers((v) => !v)}
                      className={`inline-flex items-center gap-1 rounded-lg border px-2.5 py-1.5 text-xs transition ${
                        showCovers
                          ? "border-indigo-400/45 bg-indigo-500/20 text-indigo-100"
                          : "border-white/12 bg-white/[0.04] text-white/65 hover:bg-white/10"
                      }`}
                      title="先看标题更快，开启后仅加载可见区域封面"
                    >
                      <ImageIcon size={12} />
                      {showCovers ? "已开封面" : "加载封面"}
                    </button>
                    <button
                      type="button"
                      onClick={handleRemoveInvalid}
                      className="inline-flex items-center gap-1 rounded-lg border border-amber-400/30 bg-amber-400/10 px-2.5 py-1.5 text-xs text-amber-200 hover:bg-amber-400/20"
                    >
                      <Trash2 size={12} />
                      剔除失效
                    </button>
                    {removedBvids.size > 0 && (
                      <button
                        type="button"
                        onClick={() => setRemovedBvids(new Set())}
                        className="rounded-lg border border-white/12 px-2.5 py-1.5 text-xs text-white/70 hover:bg-white/10"
                      >
                        恢复 ({removedBvids.size})
                      </button>
                    )}
                  </div>

                  {/* Inline progressive status & error banner */}
                  {loadError && (
                    <div className="flex items-center gap-2 rounded-xl border border-rose-400/35 bg-rose-500/15 px-3 py-2 text-xs text-rose-100">
                      <AlertCircle size={14} className="shrink-0" />
                      <span className="flex-1 truncate">{loadError}</span>
                      <button
                        type="button"
                        onClick={handleResumeLoading}
                        className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-white/15 px-2.5 py-1 text-[11px] hover:bg-white/25"
                      >
                        <RefreshCw size={11} />
                        重试继续加载
                      </button>
                    </div>
                  )}

                  <div className="flex flex-wrap items-center justify-between gap-2 px-1 text-[11px] text-white/55 tabular-nums">
                    <div className="flex items-center gap-2">
                      {loadingPages && <Loader2 size={12} className="animate-spin text-indigo-300" />}
                      <span>
                        「{chosenFolder.title}」将导入 {visibleFolderItems.length} / {folderItems.length} 项
                        {chosenFolder.media_count > 0 && `（收藏夹共 ${chosenFolder.media_count} 项）`}
                      </span>
                    </div>
                    <div className="flex items-center gap-2">
                      {loadingPages && (
                        <button
                          type="button"
                          onClick={handlePauseLoading}
                          className="inline-flex items-center gap-1 rounded-md border border-white/12 px-2 py-0.5 text-[10px] text-white/75 hover:bg-white/10"
                        >
                          <Pause size={10} />
                          暂停加载
                        </button>
                      )}
                      {!loadingPages && (pausedLoading || (hasMorePages && !loadError)) && (
                        <button
                          type="button"
                          onClick={handleResumeLoading}
                          className="inline-flex items-center gap-1 rounded-md border border-indigo-400/35 bg-indigo-500/15 px-2 py-0.5 text-[10px] text-indigo-200 hover:bg-indigo-500/25"
                        >
                          <Play size={10} />
                          继续加载
                        </button>
                      )}
                      <span className="text-white/40">点击 × 快捷移除</span>
                    </div>
                  </div>

                  {/* Virtualized title-first preview list */}
                  {loadingPages && folderItems.length === 0 ? (
                    <div className="flex h-[320px] items-center justify-center rounded-2xl border border-white/[0.06] bg-white/[0.02] text-xs text-white/50">
                      <Loader2 size={16} className="mr-2 animate-spin text-indigo-300" />
                      正在极速读取第 1 页标题…
                    </div>
                  ) : visibleFolderItems.length === 0 ? (
                    <div className="flex h-[320px] flex-col items-center justify-center rounded-2xl border border-dashed border-white/10 text-xs text-white/45">
                      <span>{loadError ? "尚未读取到曲目，请点击上方「重试继续加载」" : "暂无匹配项"}</span>
                    </div>
                  ) : (
                    <div
                      ref={previewScrollRef}
                      className="h-[340px] overflow-y-auto rounded-2xl border border-white/[0.06] bg-black/15 p-1.5"
                    >
                      <div
                        className="relative w-full"
                        style={{ height: `${previewVirtualizer.getTotalSize()}px` }}
                      >
                        {previewVirtualizer.getVirtualItems().map((vRow) => {
                          const item = visibleFolderItems[vRow.index];
                          if (!item) return null;
                          const cover = showCovers ? sonoraCoverUrl(item.track.cover_hash, 256) : null;
                          return (
                            <div
                              key={item.track.bvid}
                              className="absolute left-0 top-0 w-full pb-1"
                              style={{
                                height: `${vRow.size}px`,
                                transform: `translateY(${vRow.start}px)`,
                              }}
                            >
                              <div
                                className={`flex h-[46px] items-center gap-3 rounded-xl border border-white/[0.06] bg-white/[0.04] px-3 text-xs transition hover:bg-white/[0.08] ${
                                  item.track.is_invalid ? "opacity-50" : ""
                                }`}
                              >
                                <div className="flex h-8 w-11 shrink-0 items-center justify-center overflow-hidden rounded-md bg-gradient-to-br from-indigo-500/20 to-sky-500/10 text-[9px] text-white/35">
                                  {cover ? (
                                    <img
                                      src={cover}
                                      alt=""
                                      loading="lazy"
                                      onError={(e) => {
                                        e.currentTarget.style.display = "none";
                                      }}
                                      className="h-full w-full object-cover"
                                    />
                                  ) : (
                                    <span>{vRow.index + 1}</span>
                                  )}
                                </div>
                                <div className="min-w-0 flex-1">
                                  <div className="truncate font-medium text-white/92">
                                    {item.track.title}
                                    {item.track.is_invalid && (
                                      <span className="ml-1.5 rounded bg-white/10 px-1 text-[10px]">已失效</span>
                                    )}
                                  </div>
                                  <div className="truncate text-[10px] text-white/45">
                                    {item.track.owner_name} · {fmtDur(item.track.duration_sec)}
                                  </div>
                                </div>
                                <button
                                  type="button"
                                  onClick={() =>
                                    setRemovedBvids((prev) => {
                                      const next = new Set(prev);
                                      next.add(item.track.bvid);
                                      return next;
                                    })
                                  }
                                  className="shrink-0 rounded-lg p-1.5 text-white/45 transition hover:bg-rose-500/20 hover:text-rose-200"
                                  title="快捷移除"
                                >
                                  <X size={14} />
                                </button>
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    </div>
                  )}
                </div>
              )}
            </div>

            {/* Footer target library selector & confirm button */}
            <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-white/10 pt-4">
              <div className="flex flex-wrap items-center gap-2 text-xs">
                <span className="text-white/50">导入至：</span>
                <select
                  value={targetMode}
                  onChange={(e) => setTargetMode(e.target.value as "default" | "existing" | "new")}
                  className="rounded-lg border border-white/12 bg-black/40 px-2.5 py-1.5 text-xs text-white outline-none"
                >
                  <option value="default">自建曲库（默认）</option>
                  {customPlaylists.length > 0 && <option value="existing">已有自定义曲库</option>}
                  <option value="new">新建自定义曲库</option>
                </select>
                {targetMode === "new" && (
                  <input
                    value={newPlaylistTitle}
                    onChange={(e) => setNewPlaylistTitle(e.target.value)}
                    placeholder={chosenFolder?.title || "输入新曲库名称"}
                    className="w-40 rounded-lg border border-white/12 bg-white/[0.06] px-2.5 py-1.5 text-xs text-white outline-none focus:border-indigo-400"
                  />
                )}
                {targetMode === "existing" && (
                  <select
                    value={targetPlaylistId}
                    onChange={(e) => setTargetPlaylistId(e.target.value)}
                    className="max-w-[160px] rounded-lg border border-white/12 bg-black/40 px-2.5 py-1.5 text-xs text-white outline-none"
                  >
                    {customPlaylists.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.title}
                      </option>
                    ))}
                  </select>
                )}
                {targetMode !== "default" && (
                  <label className="ml-1 inline-flex cursor-pointer items-center gap-1.5 text-[11px] text-white/65">
                    <input
                      type="checkbox"
                      checked={alsoAddToDefault}
                      onChange={(e) => setAlsoAddToDefault(e.target.checked)}
                      className="accent-indigo-400"
                    />
                    同时收入自建曲库
                  </label>
                )}
              </div>

              <button
                type="button"
                disabled={readyCount === 0 || importing}
                onClick={() => void handleConfirmImport()}
                className="inline-flex items-center gap-1.5 rounded-xl bg-gradient-to-r from-indigo-500 to-sky-500 px-5 py-2 text-xs font-semibold text-white shadow-lg transition hover:brightness-110 disabled:opacity-40"
              >
                {importing ? <Loader2 size={13} className="animate-spin" /> : <Check size={14} />}
                确认导入 ({readyCount} 首)
              </button>
            </div>
          </motion.div>
        </Dialog>
      )}
    </AnimatePresence>
  );
}
