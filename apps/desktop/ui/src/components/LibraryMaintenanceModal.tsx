import {invoke} from "@tauri-apps/api/core";
import {ReplacementSearch} from "./ReplacementSearch";
import { Dialog } from "./Dialog";
import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  AlertCircle,
  AlertTriangle,
  ArrowRight,
  Check,
  CopyCheck,
  FileText,
  FolderSync,
  Loader2,
  RefreshCw,
  Replace,
  Scissors,
  ShieldAlert,
  Wrench,
  X,
} from "lucide-react";
import {
  ipcFavFetchRemoteFolders,
  ipcFavListFolders,
  ipcFavSyncApplyPreview,
  ipcFavSyncDiscardCheckpoint,
  ipcFavSyncFolderIncremental,
  ipcLibraryDetectDuplicates,
  ipcLibraryMergeDuplicates,
  ipcLibraryPreviewReplaceTrack,
  ipcLibraryReplaceTrack,
  ipcLibraryScanInvalidTracks,
  ipcPlaylistGetSyncLink,
  ipcSearchCancel,
  isCancelledError,
  type DuplicateGroup,
  type FavFolder,
  type FavSyncPreview,
  type InvalidScanReport,
  type InvalidTrackEntry,
  type LocalPlaylist,
  type PlaylistSyncLinkInfo,
  type TrackReplacementPreview,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import { useAuthStore } from "../store/authStore";

export type MaintenanceTab = "invalid" | "sync" | "duplicates";

interface LibraryMaintenanceModalProps {
  open: boolean;
  initialTab: MaintenanceTab;
  activePlaylist: LocalPlaylist | null;
  initialReplaceTarget?: { bvid: string; cid: number; title: string } | null;
  onClose: () => void;
  onLibraryChanged: () => void;
  onNotice: (msg: string) => void;
  onError: (err: unknown) => void;
}

function fmtDur(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${m}:${r.toString().padStart(2, "0")}`;
}

function fmtMs(ms: number): string {
  return fmtDur(ms / 1000);
}

export function LibraryMaintenanceModal({
  open,
  initialTab,
  activePlaylist,
  initialReplaceTarget = null,
  onClose,
  onLibraryChanged,
  onNotice,
  onError,
}: LibraryMaintenanceModalProps) {
  const session = useAuthStore((s) => s.session);
  const [tab, setTab] = useState<MaintenanceTab>(initialTab);

  // ---- Invalid scan & replacement state ----
  const [scanScopeAll, setScanScopeAll] = useState(false);
  const [checkRemote, setCheckRemote] = useState(true);
  const [scanning, setScanning] = useState(false);
  const [scanReport, setScanReport] = useState<InvalidScanReport | null>(null);
  const [replaceTarget, setReplaceTarget] = useState<{
    bvid: string;
    cid: number;
    title: string;
    owner_name?:string;
    duration_sec?:number;
  } | null>(null);
  const [replaceInput, setReplaceInput] = useState("");
  const [selectedNewCid, setSelectedNewCid] = useState<number | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [replacePreview, setReplacePreview] = useState<TrackReplacementPreview | null>(null);
  const [migrateClips, setMigrateClips] = useState(true);
  const [migrateLyrics, setMigrateLyrics] = useState(true);
  const [applyingReplace, setApplyingReplace] = useState(false);

  // ---- Incremental sync & conflict preview state ----
  const [folders, setFolders] = useState<FavFolder[]>([]);
  const [loadingFolders, setLoadingFolders] = useState(false);
  const [syncLink, setSyncLink] = useState<PlaylistSyncLinkInfo | null>(null);
  const [selectedFolderKey, setSelectedFolderKey] = useState<string>("");
  const [syncLoading, setSyncLoading] = useState(false);
  const [syncPreview, setSyncPreview] = useState<FavSyncPreview | null>(null);
  const [optAddNew, setOptAddNew] = useState(true);
  const [optPreserveCustom, setOptPreserveCustom] = useState(true);
  const [optSkipInvalid, setOptSkipInvalid] = useState(true);
  const [optRemoveMissing, setOptRemoveMissing] = useState(false);
  const [applyingSync, setApplyingSync] = useState(false);

  // ---- Duplicate detection & safe merge state (L07) ----
  const [dupScopeAll, setDupScopeAll] = useState(false);
  const [dupLoading, setDupLoading] = useState(false);
  const [dupGroups, setDupGroups] = useState<DuplicateGroup[]>([]);
  const [dupSelectedKeep, setDupSelectedKeep] = useState<Record<string, string>>({});
  const [dupMergeMeta, setDupMergeMeta] = useState(true);
  const [dupMergingKey, setDupMergingKey] = useState<string | null>(null);

  useEffect(() => {
    if (!open) {
      void ipcSearchCancel("invalid_scan");
      return;
    }
    setTab(initialTab);
    setScanReport(null);
    setReplacePreview(null);
    setReplaceInput("");
    setSelectedNewCid(null);
    setMigrateClips(true);
    setMigrateLyrics(true);
    setSyncPreview(null);
    setOptAddNew(true);
    setOptPreserveCustom(true);
    setOptSkipInvalid(true);
    setOptRemoveMissing(false);
    setReplaceTarget(initialReplaceTarget ?? null);

    if (activePlaylist) {
      void ipcPlaylistGetSyncLink(activePlaylist.id).then((link) => {
        setSyncLink(link);
        if (link) {
          setSelectedFolderKey(`${link.kind}:${link.media_id}`);
        }
      });
    } else {
      setSyncLink(null);
    }

    if (session.state !== "logged_out") {
      void ipcFavListFolders().then((list) => {
        setFolders(list);
        if (list.length > 0 && !selectedFolderKey) {
          setSelectedFolderKey(`${list[0].kind}:${list[0].media_id}`);
        }
      });
    } else {
      setFolders([]);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialTab, activePlaylist?.id, initialReplaceTarget?.bvid, initialReplaceTarget?.cid]);

  const handleRunScan = async () => {
    setScanning(true);
    setScanReport(null);
    try {
      const pid = scanScopeAll ? null : activePlaylist?.id ?? null;
      const report = await ipcLibraryScanInvalidTracks(pid, checkRemote);
      setScanReport(report);
      if (report.invalid_items.length === 0) {
        onNotice(`已扫描 ${report.scanned_count} 首曲目，未发现失效视频`);
      }
    } catch (err) {
      if (!isCancelledError(err)) onError(err);
    } finally {
      setScanning(false);
    }
  };

  const handlePreviewReplace = async (explicitCid?: number | null,input=replaceInput) => {
    if (!replaceTarget || !input.trim()) return;
    setPreviewLoading(true);
    try {
      const preview = await ipcLibraryPreviewReplaceTrack(
        replaceTarget.bvid,
        replaceTarget.cid,
        input.trim(),
        explicitCid ?? null,
      );
      setReplacePreview(preview);
      setSelectedNewCid(preview.selected_part?.cid ?? preview.new_parts[0]?.cid ?? null);
    } catch (err) {
      onError(err);
    } finally {
      setPreviewLoading(false);
    }
  };

  const handleConfirmReplace = async () => {
    if (!replaceTarget || !replacePreview || !replaceInput.trim()) return;
    setApplyingReplace(true);
    try {
      const res = await ipcLibraryReplaceTrack(
        replaceTarget.bvid,
        replaceTarget.cid,
        replacePreview.new_track.bvid,
        selectedNewCid,
        migrateClips,
        migrateLyrics,
      );
      onNotice(
        `已替换 ${res.updated_items_count} 条曲库项（迁移剪辑 ${res.migrated_clips_count}，歌词 ${res.migrated_lyrics_entries + res.migrated_lyrics_drafts}，历史修订 ${res.migrated_lyrics_revisions}）`,
      );
      setReplaceTarget(null);
      setReplacePreview(null);
      setReplaceInput("");
      setScanReport((prev) =>
        prev
          ? {
              ...prev,
              invalid_items: prev.invalid_items.filter(
                (i) => !(i.bvid === res.old_bvid && i.cid === res.old_cid),
              ),
            }
          : prev,
      );
      onLibraryChanged();
    } catch (err) {
      onError(err);
    } finally {
      setApplyingReplace(false);
    }
  };

  const handleRefreshRemoteFolders = async () => {
    setLoadingFolders(true);
    try {
      const list = await ipcFavFetchRemoteFolders();
      setFolders(list);
      if (list.length > 0 && !selectedFolderKey) {
        setSelectedFolderKey(`${list[0].kind}:${list[0].media_id}`);
      }
    } catch (err) {
      onError(err);
    } finally {
      setLoadingFolders(false);
    }
  };

  const selectedFolder: FavFolder | null =
    folders.find((f) => `${f.kind}:${f.media_id}` === selectedFolderKey) ??
    (syncLink
      ? {
          media_id: syncLink.media_id,
          owner_mid: syncLink.account_mid,
          account_mid: syncLink.account_mid,
          kind: syncLink.kind,
          title: syncLink.folder_title,
          intro: "",
          cover_url: null,
          cover_hash: null,
          media_count: 0,
          is_private: false,
          sort_order: 0,
          synced_at: syncLink.last_synced_at,
        }
      : null);

  const handleRunIncrementalSync = async (reset: boolean) => {
    if (!selectedFolder) return;
    setSyncLoading(true);
    try {
      const preview = await ipcFavSyncFolderIncremental(
        selectedFolder.media_id,
        selectedFolder.kind,
        selectedFolder.title,
        activePlaylist?.id ?? null,
        reset,
      );
      setSyncPreview(preview);
      if (!preview.complete) {
        setOptRemoveMissing(false);
      }
    } catch (err) {
      onError(err);
    } finally {
      setSyncLoading(false);
    }
  };

  const handleApplySync = async () => {
    if (!syncPreview) return;
    setApplyingSync(true);
    try {
      const res = await ipcFavSyncApplyPreview({
        media_id: syncPreview.media_id,
        target_playlist_id: syncPreview.target_playlist_id,
        add_new: optAddNew,
        remove_missing_from_playlist: syncPreview.complete && optRemoveMissing,
        preserve_local_custom_fields: optPreserveCustom,
        skip_invalid_new: optSkipInvalid,
      });
      onNotice(
        `同步完成：新增 ${res.added_count} 首，更新 ${res.updated_count} 首，移除 ${res.removed_count} 首（保留本地自定义字段 ${res.preserved_custom_count} 项）`,
      );
      setSyncPreview(null);
      onLibraryChanged();
    } catch (err) {
      onError(err);
    } finally {
      setApplyingSync(false);
    }
  };

  const openInvalidEntryForReplace = (entry: InvalidTrackEntry) => {
    setReplaceTarget(entry);
    setReplaceInput("");
    setReplacePreview(null);
    setSelectedNewCid(null);
  };

  const handleScanDuplicates = async () => {
    setDupLoading(true);
    try {
      const scopeId = dupScopeAll ? null : activePlaylist?.id ?? null;
      const groups = await ipcLibraryDetectDuplicates(scopeId);
      setDupGroups(groups);
      const initialKeep: Record<string, string> = {};
      groups.forEach((g) => {
        initialKeep[g.group_key] = g.recommended_keep_item_id;
      });
      setDupSelectedKeep(initialKeep);
      if (groups.length === 0) {
        onNotice("未发现可安全合并的重复曲目（不同分 P 与不同剪辑已自动隔离）");
      }
    } catch (err) {
      onError(err);
    } finally {
      setDupLoading(false);
    }
  };

  const handleMergeDuplicateGroup = async (group: DuplicateGroup) => {
    const keepId = dupSelectedKeep[group.group_key] ?? group.recommended_keep_item_id;
    const removeIds = group.items
      .map((i) => i.item_id)
      .filter((id): id is string => Boolean(id && id !== keepId));
    if (removeIds.length === 0) return;
    setDupMergingKey(group.group_key);
    try {
      const res = await ipcLibraryMergeDuplicates(
        group.playlist_id,
        keepId,
        removeIds,
        dupMergeMeta,
      );
      onNotice(`已安全合并 ${res.removed_items.length + 1} 条重复项为 1 条`);
      setDupGroups((prev) => prev.filter((g) => g.group_key !== group.group_key));
      onLibraryChanged();
    } catch (err) {
      onError(err);
    } finally {
      setDupMergingKey(null);
    }
  };

  const handleMergeAllDuplicates = async () => {
    if (dupGroups.length === 0) return;
    setDupMergingKey("__all__");
    let mergedGroups = 0;
    let removedTotal = 0;
    try {
      for (const group of dupGroups) {
        const keepId = dupSelectedKeep[group.group_key] ?? group.recommended_keep_item_id;
        const removeIds = group.items
          .map((i) => i.item_id)
          .filter((id): id is string => Boolean(id && id !== keepId));
        if (removeIds.length === 0) continue;
        const res = await ipcLibraryMergeDuplicates(
          group.playlist_id,
          keepId,
          removeIds,
          dupMergeMeta,
        );
        mergedGroups += 1;
        removedTotal += res.removed_items.length;
      }
      setDupGroups([]);
      onNotice(`已完成 ${mergedGroups} 组去重，共合并移除 ${removedTotal} 条重复项`);
      onLibraryChanged();
    } catch (err) {
      onError(err);
      await handleScanDuplicates();
    } finally {
      setDupMergingKey(null);
    }
  };

  return (
    <AnimatePresence>
      {open && (
        <Dialog label="曲库维护"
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
            {/* Header */}
            <div className="mb-4 flex items-center justify-between gap-4">
              <div className="flex items-center gap-2 rounded-full border border-white/10 bg-white/[0.04] p-1">
                <button
                  type="button"
                  onClick={() => setTab("invalid")}
                  className={`inline-flex items-center gap-1.5 rounded-full px-4 py-1.5 text-xs font-medium transition ${
                    tab === "invalid"
                      ? "bg-white text-neutral-950 shadow"
                      : "text-white/65 hover:text-white"
                  }`}
                >
                  <Wrench size={12} />
                  失效检测与替换
                </button>
                <button
                  type="button"
                  onClick={() => setTab("sync")}
                  className={`inline-flex items-center gap-1.5 rounded-full px-4 py-1.5 text-xs font-medium transition ${
                    tab === "sync"
                      ? "bg-white text-neutral-950 shadow"
                      : "text-white/65 hover:text-white"
                  }`}
                >
                  <FolderSync size={12} />
                  增量同步与冲突预览
                </button>
                <button
                  type="button"
                  onClick={() => setTab("duplicates")}
                  className={`inline-flex items-center gap-1.5 rounded-full px-4 py-1.5 text-xs font-medium transition ${
                    tab === "duplicates"
                      ? "bg-white text-neutral-950 shadow"
                      : "text-white/65 hover:text-white"
                  }`}
                >
                  <CopyCheck size={12} />
                  重复检测与合并
                </button>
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

            <div className="min-h-0 flex-1 overflow-y-auto pr-1">
              {tab === "invalid" ? (
                <div className="space-y-4">
                  <button className="text-xs text-indigo-200" disabled={applyingReplace} onClick={()=>void invoke<number>("undo_replacement").then(n=>{setScanReport(null);setReplaceTarget(null);onLibraryChanged();onNotice("已撤销最近的替换，共 "+n+" 项")}).catch(onError)}>撤销最近一次替换</button>
                  {/* Scan controls */}
                  <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-white/10 bg-white/[0.03] p-4">
                    <div className="flex flex-wrap items-center gap-3 text-xs text-white/75">
                      <label className="inline-flex cursor-pointer items-center gap-1.5">
                        <input
                          type="checkbox"
                          checked={scanScopeAll}
                          onChange={(e) => setScanScopeAll(e.target.checked)}
                          className="accent-indigo-400"
                        />
                        扫描全部本地曲库
                      </label>
                      <label className="inline-flex cursor-pointer items-center gap-1.5">
                        <input
                          type="checkbox"
                          checked={checkRemote}
                          onChange={(e) => setCheckRemote(e.target.checked)}
                          className="accent-indigo-400"
                        />
                        联网复检 B 站稿件状态
                      </label>
                    </div>
                    <div className="flex items-center gap-2">
                      {scanning ? (
                        <button
                          type="button"
                          onClick={() => void ipcSearchCancel("invalid_scan")}
                          className="inline-flex items-center gap-1.5 rounded-xl border border-rose-400/35 bg-rose-500/20 px-3.5 py-1.5 text-xs font-medium text-rose-100 hover:bg-rose-500/30"
                        >
                          <Loader2 size={12} className="animate-spin" />
                          取消检测
                        </button>
                      ) : (
                        <button
                          type="button"
                          onClick={() => void handleRunScan()}
                          className="inline-flex items-center gap-1.5 rounded-xl bg-indigo-500/85 px-4 py-1.5 text-xs font-medium text-white hover:bg-indigo-500"
                        >
                          <RefreshCw size={12} />
                          开始批量检测
                        </button>
                      )}
                    </div>
                  </div>

                  {/* Replacement preview workbench */}
                  {replaceTarget && (
                    <div className="space-y-3 rounded-2xl border border-indigo-400/35 bg-indigo-500/10 p-4 text-xs">
                      <div className="flex items-center justify-between gap-2">
                        <div className="font-semibold text-white">
                          替换曲目：{replaceTarget.title}{" "}
                          <span className="font-mono text-[11px] text-white/55">
                            ({replaceTarget.bvid}
                            {replaceTarget.cid > 0 ? ` · cid:${replaceTarget.cid}` : ""})
                          </span>
                        </div>
                        <button aria-label="取消替换"
                          type="button"
                          onClick={() => {
                            setReplaceTarget(null);
                            setReplacePreview(null);
                          }}
                          className="rounded p-1 text-white/50 hover:bg-white/10 hover:text-white"
                        >
                          <X size={13} />
                        </button>
                      </div>

                      <ReplacementSearch key={replaceTarget.bvid+":"+replaceTarget.cid} old={replaceTarget} report={onError} pick={s=>{setReplaceInput(s);setReplacePreview(null);void handlePreviewReplace(null,s)}}/>
                      <div className="flex gap-2">
                        <input disabled={previewLoading}
                          value={replaceInput}
                          onChange={(e) => {setReplacePreview(null);setReplaceInput(e.target.value)}}
                          placeholder="粘贴替代源 BV / av / 完整链接 / b23.tv（支持 ?p=N）…"
                          className="flex-1 rounded-xl border border-white/15 bg-black/30 px-3 py-2 text-xs text-white placeholder-white/35 outline-none focus:border-indigo-400"
                        />
                        <button
                          type="button"
                          disabled={previewLoading || !replaceInput.trim()}
                          onClick={() => void handlePreviewReplace(null)}
                          className="inline-flex items-center gap-1 rounded-xl bg-white/15 px-3.5 py-2 text-xs font-medium text-white hover:bg-white/25 disabled:opacity-40"
                        >
                          {previewLoading && <Loader2 size={12} className="animate-spin" />}
                          对比预览
                        </button>
                      </div>

                      {replacePreview && (
                        <div className="space-y-2.5 rounded-xl border border-white/10 bg-black/25 p-3.5">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="font-medium text-white">
                              {replacePreview.new_track.title}
                              <span className="ml-2 text-[11px] text-white/55">
                                {replacePreview.new_track.owner_name} · {replacePreview.new_track.bvid}
                              </span>
                            </div>
                            <span
                              className={`rounded-full px-2 py-0.5 text-[10.5px] tabular-nums ${
                                Math.abs(replacePreview.duration_diff_sec) > 5
                                  ? "bg-amber-400/20 text-amber-200"
                                  : "bg-emerald-400/20 text-emerald-200"
                              }`}
                            >
                              时长 {fmtDur(replacePreview.old_duration_sec)} →{" "}
                              {fmtDur(
                                replacePreview.selected_part?.duration_sec ??
                                  replacePreview.new_track.duration_sec,
                              )}{" "}
                              ({replacePreview.duration_diff_sec >= 0 ? "+" : ""}
                              {replacePreview.duration_diff_sec}s)
                            </span>
                          </div>

                          {Math.abs(replacePreview.duration_diff_sec)>5 && <p className="text-amber-200">时长偏差较大，建议替换后重新校准歌词和剪辑。</p>}
                          {replacePreview.page_out_of_range && replacePreview.page_warning && (
                            <div className="flex items-center gap-1.5 rounded-lg border border-amber-400/35 bg-amber-500/15 px-2.5 py-1.5 text-[11px] text-amber-100">
                              <AlertTriangle size={12} />
                              <span>{replacePreview.page_warning}</span>
                            </div>
                          )}

                          {replacePreview.new_parts.length > 1 && (
                            <div className="space-y-1">
                              <div className="text-[11px] text-white/55">选择替代分 P：</div>
                              <div className="flex flex-wrap gap-1.5">
                                {replacePreview.new_parts.map((p) => (
                                  <button
                                    key={p.cid}
                                    type="button"
                                    onClick={() => void handlePreviewReplace(p.cid)}
                                    className={`rounded-lg border px-2 py-1 text-[10.5px] transition ${
                                      selectedNewCid === p.cid
                                        ? "border-indigo-400 bg-indigo-500/30 text-white"
                                        : "border-white/10 bg-white/[0.04] text-white/70 hover:bg-white/10"
                                    }`}
                                  >
                                    P{p.page_num} {p.part_title} ({fmtDur(p.duration_sec)})
                                  </button>
                                ))}
                              </div>
                            </div>
                          )}

                          <div className="grid grid-cols-1 gap-2 text-[11px] sm:grid-cols-2">
                            <div className="rounded-lg border border-white/10 bg-white/[0.03] p-2.5">
                              <div className="flex items-center gap-1 font-medium text-indigo-200">
                                <Scissors size={11} />
                                剪辑片段映射（影响 {replacePreview.affected_playlist_items} 条曲库项）
                              </div>
                              {replacePreview.existing_clip_segments.length === 0 ? (
                                <div className="mt-1 text-white/45">原曲目无时间码剪辑</div>
                              ) : (
                                <div className="mt-1 space-y-1 text-white/75 tabular-nums">
                                  <div>
                                    原片段：
                                    {replacePreview.existing_clip_segments
                                      .map((s) => `${fmtMs(s.start_ms)}-${fmtMs(s.end_ms)}`)
                                      .join(", ")}
                                  </div>
                                  {replacePreview.clip_clamped_warning && (
                                    <div className="text-amber-200">
                                      新视频较短，已自动截齐为：
                                      {replacePreview.migrated_clip_segments
                                        .map((s) => `${fmtMs(s.start_ms)}-${fmtMs(s.end_ms)}`)
                                        .join(", ") || "（超出范围，建议替换后重新校准）"}
                                    </div>
                                  )}
                                </div>
                              )}
                            </div>

                            <div className="rounded-lg border border-white/10 bg-white/[0.03] p-2.5">
                              <div className="flex items-center gap-1 font-medium text-sky-200">
                                <FileText size={11} />
                                歌词与历史修订映射
                              </div>
                              <div className="mt-1 text-white/70">
                                {replacePreview.has_lyrics_cache ||
                                replacePreview.has_lyrics_user_draft ||
                                replacePreview.lyrics_revisions_count > 0
                                  ? `缓存: ${replacePreview.has_lyrics_cache ? "有" : "无"} · 手写稿: ${
                                      replacePreview.has_lyrics_user_draft ? "有" : "无"
                                    } · 历史修订: ${replacePreview.lyrics_revisions_count} 版`
                                  : "原曲目无本地歌词记录"}
                              </div>
                            </div>
                          </div>

                          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                            <div className="flex items-center gap-3 text-[11px] text-white/75">
                              <label className="inline-flex cursor-pointer items-center gap-1">
                                <input
                                  type="checkbox"
                                  checked={migrateClips}
                                  onChange={(e) => setMigrateClips(e.target.checked)}
                                  className="accent-indigo-400"
                                />
                                保留剪辑映射
                              </label>
                              <label className="inline-flex cursor-pointer items-center gap-1">
                                <input
                                  type="checkbox"
                                  checked={migrateLyrics}
                                  onChange={(e) => setMigrateLyrics(e.target.checked)}
                                  className="accent-indigo-400"
                                />
                                保留歌词与修订历史
                              </label>
                            </div>
                            <button
                              type="button"
                              disabled={applyingReplace}
                              onClick={() => void handleConfirmReplace()}
                              className="inline-flex items-center gap-1 rounded-xl bg-emerald-500/85 px-4 py-1.5 text-xs font-semibold text-white hover:bg-emerald-500 disabled:opacity-45"
                            >
                              {applyingReplace ? (
                                <Loader2 size={12} className="animate-spin" />
                              ) : (
                                <Check size={13} />
                              )}
                              确认替换
                            </button>
                          </div>
                        </div>
                      )}
                    </div>
                  )}

                  {/* Scan report results */}
                  {scanReport && (
                    <div className="space-y-2">
                      <div className="flex flex-wrap items-center justify-between gap-2 px-1 text-xs text-white/60 tabular-nums">
                        <span>
                          已扫描 {scanReport.scanned_count} 项 · 发现 {scanReport.invalid_items.length}{" "}
                          首失效视频
                        </span>
                        {scanReport.check_failed_bvids.length > 0 && (
                          <span className="text-amber-300">
                            {scanReport.check_failed_bvids.length} 项因网络/限流未复检（未误判失效）
                          </span>
                        )}
                      </div>

                      {scanReport.invalid_items.length === 0 ? (
                        <div className="rounded-2xl border border-dashed border-white/10 py-10 text-center text-xs text-white/45">
                          所有曲目状态正常
                        </div>
                      ) : (
                        <div className="space-y-1.5">
                          {scanReport.invalid_items.map((item) => (
                            <div
                              key={`${item.bvid}:${item.cid}`}
                              className="flex items-center justify-between gap-3 rounded-xl border border-white/10 bg-white/[0.04] px-3.5 py-2.5 text-xs"
                            >
                              <div className="min-w-0 flex-1">
                                <div className="flex items-center gap-1.5">
                                  <span className="truncate font-medium text-white/90">
                                    {item.title}
                                  </span>
                                  {item.has_clips && (
                                    <span className="shrink-0 rounded bg-indigo-500/25 px-1.5 py-0.5 text-[10px] text-indigo-200">
                                      含剪辑
                                    </span>
                                  )}
                                  {item.has_lyrics && (
                                    <span className="shrink-0 rounded bg-sky-500/25 px-1.5 py-0.5 text-[10px] text-sky-200">
                                      含歌词
                                    </span>
                                  )}
                                </div>
                                <div className="mt-0.5 truncate text-[10.5px] text-white/45">
                                  {item.bvid} · {item.owner_name || "未知 UP"} · {item.reason}
                                </div>
                              </div>
                              <button
                                type="button"
                                onClick={() => openInvalidEntryForReplace(item)}
                                className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-indigo-500/80 px-3 py-1.5 text-[11px] font-medium text-white hover:bg-indigo-500"
                              >
                                <Replace size={12} />
                                替换并迁移
                              </button>
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              ) : (
                <div className="space-y-4">
                  {/* Sync source selector */}
                  {session.state === "logged_out" || session.state === "expired" ? (
                    <div className="flex flex-col items-center justify-center rounded-2xl border border-dashed border-white/10 py-14 text-center text-xs text-white/55">
                      <ShieldAlert size={28} className="mb-2 text-amber-300" />
                      <p>需要有效的 B 站登录态才能执行收藏夹增量同步与分页续传</p>
                    </div>
                  ) : (
                    <>
                      <div className="flex flex-wrap items-center gap-2 rounded-2xl border border-white/10 bg-white/[0.03] p-4 text-xs">
                        <span className="text-white/55">远端收藏夹：</span>
                        <select
                          value={selectedFolderKey}
                          onChange={(e) => {
                            setSelectedFolderKey(e.target.value);
                            setSyncPreview(null);
                          }}
                          className="min-w-[180px] flex-1 rounded-lg border border-white/12 bg-black/40 px-2.5 py-1.5 text-xs text-white outline-none"
                        >
                          {folders.length === 0 && !syncLink && (
                            <option value="">请先点击右侧刷新远端收藏夹</option>
                          )}
                          {syncLink &&
                            !folders.some(
                              (f) => f.media_id === syncLink.media_id && f.kind === syncLink.kind,
                            ) && (
                              <option value={`${syncLink.kind}:${syncLink.media_id}`}>
                                {syncLink.folder_title}（已关联）
                              </option>
                            )}
                          {folders.map((f) => (
                            <option key={`${f.kind}:${f.media_id}`} value={`${f.kind}:${f.media_id}`}>
                              {f.title}
                              {f.is_default ? "（默认收藏夹）" : ""} · {f.media_count} 项
                            </option>
                          ))}
                        </select>
                        <button
                          type="button"
                          disabled={loadingFolders}
                          onClick={() => void handleRefreshRemoteFolders()}
                          className="inline-flex items-center gap-1 rounded-lg border border-white/12 px-2.5 py-1.5 text-xs text-white/75 hover:bg-white/10"
                        >
                          <RefreshCw size={12} className={loadingFolders ? "animate-spin" : undefined} />
                          刷新列表
                        </button>
                        <button
                          type="button"
                          disabled={syncLoading || !selectedFolder}
                          onClick={() => void handleRunIncrementalSync(false)}
                          className="inline-flex items-center gap-1 rounded-xl bg-indigo-500/85 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-500 disabled:opacity-40"
                        >
                          {syncLoading && <Loader2 size={12} className="animate-spin" />}
                          {syncPreview && !syncPreview.complete ? "续传拉取" : "增量拉取预览"}
                        </button>
                        <button
                          type="button"
                          disabled={syncLoading || !selectedFolder}
                          onClick={() => void handleRunIncrementalSync(true)}
                          className="rounded-lg border border-white/12 px-2.5 py-1.5 text-xs text-white/65 hover:bg-white/10 disabled:opacity-40"
                          title="丢弃断点并从第 1 页重新拉取"
                        >
                          重头拉取
                        </button>
                      </div>

                      {activePlaylist && (
                        <div className="px-1 text-[11px] text-white/50">
                          对比目标本地曲库：<span className="text-white/85">{activePlaylist.title}</span>
                          （同步将保留你的本地自定义标题、歌手、专辑、标签与稳定条目 ID）
                        </div>
                      )}

                      {syncPreview && (
                        <div className="space-y-3 rounded-2xl border border-white/10 bg-black/25 p-4 text-xs">
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex items-center gap-2">
                              <span className="font-semibold text-white">
                                {syncPreview.folder_title}
                              </span>
                              <span
                                className={`rounded-full px-2 py-0.5 text-[10px] ${
                                  syncPreview.complete
                                    ? "bg-emerald-500/20 text-emerald-200"
                                    : "bg-amber-500/20 text-amber-200"
                                }`}
                              >
                                {syncPreview.complete
                                  ? `完整分页完成（共 ${syncPreview.loaded_pages} 页 · ${syncPreview.total_staged} 项）`
                                  : `未完成（已拉取 ${syncPreview.loaded_pages} 页 · ${syncPreview.total_staged} 项，禁止执行删除）`}
                              </span>
                            </div>
                            <button
                              type="button"
                              onClick={() =>
                                void ipcFavSyncDiscardCheckpoint(syncPreview.media_id).then(() =>
                                  setSyncPreview(null),
                                )
                              }
                              className="text-[11px] text-white/45 hover:text-rose-300"
                            >
                              清除暂存断点
                            </button>
                          </div>

                          {syncPreview.last_error && (
                            <div className="flex items-center gap-2 rounded-xl border border-rose-400/35 bg-rose-500/15 px-3 py-2 text-rose-100">
                              <AlertCircle size={14} className="shrink-0" />
                              <span className="flex-1">{syncPreview.last_error}</span>
                              <button
                                type="button"
                                onClick={() => void handleRunIncrementalSync(false)}
                                className="rounded-lg bg-white/15 px-2.5 py-1 text-[11px] hover:bg-white/25"
                              >
                                从断点续传
                              </button>
                            </div>
                          )}

                          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-2.5">
                              <div className="text-[10px] text-white/45">新增曲目</div>
                              <div className="mt-0.5 text-base font-semibold text-emerald-300 tabular-nums">
                                +{syncPreview.to_add.length}
                              </div>
                            </div>
                            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-2.5">
                              <div className="text-[10px] text-white/45">远端已移除</div>
                              <div className="mt-0.5 text-base font-semibold text-rose-300 tabular-nums">
                                {syncPreview.complete ? syncPreview.remote_removed.length : "待完整分页"}
                              </div>
                            </div>
                            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-2.5">
                              <div className="text-[10px] text-white/45">元数据冲突</div>
                              <div className="mt-0.5 text-base font-semibold text-amber-300 tabular-nums">
                                {syncPreview.metadata_conflicts.length}
                              </div>
                            </div>
                            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-2.5">
                              <div className="text-[10px] text-white/45">远端失效</div>
                              <div className="mt-0.5 text-base font-semibold text-white/75 tabular-nums">
                                {syncPreview.invalid_remote.length}
                              </div>
                            </div>
                          </div>

                          {syncPreview.metadata_conflicts.length > 0 && (
                            <div className="max-h-36 space-y-1 overflow-y-auto rounded-xl border border-amber-400/20 bg-amber-500/5 p-2.5">
                              <div className="text-[10.5px] font-medium text-amber-200">
                                冲突预览（本地自定义字段 vs 远端更新）：
                              </div>
                              {syncPreview.metadata_conflicts.slice(0, 12).map((c) => (
                                <div
                                  key={`${c.item_id ?? c.bvid}`}
                                  className="flex items-center gap-1.5 text-[11px] text-white/75"
                                >
                                  <span className="truncate font-medium text-white">
                                    {c.local_custom_title || c.local_title}
                                  </span>
                                  <ArrowRight size={10} className="shrink-0 text-white/40" />
                                  <span className="truncate text-white/60">{c.remote_title}</span>
                                  {c.remote_is_invalid && (
                                    <span className="shrink-0 rounded bg-rose-500/20 px-1 text-[9.5px] text-rose-200">
                                      远端失效
                                    </span>
                                  )}
                                </div>
                              ))}
                            </div>
                          )}

                          <div className="flex flex-wrap items-center gap-4 pt-1 text-[11px] text-white/75">
                            <label className="inline-flex cursor-pointer items-center gap-1.5">
                              <input
                                type="checkbox"
                                checked={optAddNew}
                                onChange={(e) => setOptAddNew(e.target.checked)}
                                className="accent-indigo-400"
                              />
                              加入新增曲目
                            </label>
                            <label className="inline-flex cursor-pointer items-center gap-1.5">
                              <input
                                type="checkbox"
                                checked={optPreserveCustom}
                                onChange={(e) => setOptPreserveCustom(e.target.checked)}
                                className="accent-indigo-400"
                              />
                              保留本地自定义字段
                            </label>
                            <label className="inline-flex cursor-pointer items-center gap-1.5">
                              <input
                                type="checkbox"
                                checked={optSkipInvalid}
                                onChange={(e) => setOptSkipInvalid(e.target.checked)}
                                className="accent-indigo-400"
                              />
                              跳过远端失效视频
                            </label>
                            <label
                              className={`inline-flex items-center gap-1.5 ${
                                syncPreview.complete ? "cursor-pointer" : "cursor-not-allowed opacity-45"
                              }`}
                            >
                              <input
                                type="checkbox"
                                disabled={!syncPreview.complete}
                                checked={syncPreview.complete && optRemoveMissing}
                                onChange={(e) => setOptRemoveMissing(e.target.checked)}
                                className="accent-rose-400"
                              />
                              移出远端已删除曲目
                            </label>
                          </div>

                          <div className="flex justify-end pt-1">
                            <button
                              type="button"
                              disabled={applyingSync}
                              onClick={() => void handleApplySync()}
                              className="inline-flex items-center gap-1.5 rounded-xl bg-gradient-to-r from-indigo-500 to-sky-500 px-5 py-2 text-xs font-semibold text-white hover:brightness-110 disabled:opacity-45"
                            >
                              {applyingSync ? (
                                <Loader2 size={12} className="animate-spin" />
                              ) : (
                                <Check size={13} />
                              )}
                              确认应用同步
                            </button>
                          </div>
                        </div>
                      )}
                    </>
                  )}
                </div>
              )}

              {tab === "duplicates" && (
                <div className="space-y-4">
                  <div className="rounded-2xl border border-white/10 bg-white/[0.03] p-4">
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div className="space-y-1">
                        <div className="text-xs font-medium text-white">
                          安全重复检测与合并
                        </div>
                        <p className="text-[11px] text-white/50">
                          仅将同一歌单内相同视频、相同分 P（cid）、相同虚拟片段与相同剪辑区间的重复条目归为一组，不同分 P 和不同剪辑绝不误合并。
                        </p>
                      </div>
                      <button
                        type="button"
                        disabled={dupLoading}
                        onClick={() => void handleScanDuplicates()}
                        className="inline-flex items-center gap-1.5 rounded-xl bg-indigo-500 px-3.5 py-2 text-xs font-medium text-white hover:bg-indigo-400 disabled:opacity-50"
                      >
                        {dupLoading ? (
                          <Loader2 size={12} className="animate-spin" />
                        ) : (
                          <CopyCheck size={13} />
                        )}
                        开始检测重复
                      </button>
                    </div>

                    <div className="mt-3 flex flex-wrap items-center gap-4 text-[11px] text-white/70">
                      <label className="inline-flex cursor-pointer items-center gap-1.5">
                        <input
                          type="checkbox"
                          checked={dupScopeAll}
                          onChange={(e) => setDupScopeAll(e.target.checked)}
                          className="accent-indigo-400"
                        />
                        扫描全部本地歌单（否则仅扫描当前歌单「{activePlaylist?.title ?? "全部"}」）
                      </label>
                      <label className="inline-flex cursor-pointer items-center gap-1.5">
                        <input
                          type="checkbox"
                          checked={dupMergeMeta}
                          onChange={(e) => setDupMergeMeta(e.target.checked)}
                          className="accent-indigo-400"
                        />
                        自动补全并合并自定义标题/歌手/专辑/封面与标签
                      </label>
                    </div>
                  </div>

                  {dupGroups.length > 0 && (
                    <div className="space-y-3">
                      <div className="flex items-center justify-between">
                        <span className="text-xs font-medium text-white/85">
                          检测到 {dupGroups.length} 组可安全合并的重复项
                        </span>
                        <button
                          type="button"
                          disabled={dupMergingKey !== null}
                          onClick={() => void handleMergeAllDuplicates()}
                          className="inline-flex items-center gap-1.5 rounded-xl bg-emerald-500/80 px-3 py-1.5 text-xs font-medium text-white hover:bg-emerald-500 disabled:opacity-50"
                        >
                          {dupMergingKey === "__all__" ? (
                            <Loader2 size={12} className="animate-spin" />
                          ) : (
                            <Check size={12} />
                          )}
                          一键合并全部
                        </button>
                      </div>

                      {dupGroups.map((group) => {
                        const keepId =
                          dupSelectedKeep[group.group_key] ?? group.recommended_keep_item_id;
                        return (
                          <div
                            key={group.group_key}
                            className="rounded-2xl border border-white/10 bg-white/[0.04] p-3.5"
                          >
                            <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                              <div className="min-w-0">
                                <div className="flex items-center gap-2 text-xs font-medium text-white">
                                  <span className="truncate">
                                    {group.items[0]?.custom_title ||
                                      group.items[0]?.track.title ||
                                      group.bvid}
                                  </span>
                                  <span className="rounded bg-white/10 px-1.5 py-0.5 text-[10px] text-white/65">
                                    {group.playlist_title}
                                  </span>
                                  <span className="rounded bg-indigo-500/20 px-1.5 py-0.5 text-[10px] text-indigo-200">
                                    {group.cid > 0 ? `cid ${group.cid}` : "默认分 P"}
                                  </span>
                                  {group.clip_signature !== "none" && (
                                    <span className="inline-flex items-center gap-0.5 rounded bg-sky-500/20 px-1.5 py-0.5 text-[10px] text-sky-200">
                                      <Scissors size={9} />
                                      相同剪辑
                                    </span>
                                  )}
                                </div>
                                <div className="mt-0.5 text-[10.5px] text-white/45">
                                  {group.bvid} · 共 {group.items.length} 条重复 · 选择保留一条并合并其余
                                </div>
                              </div>
                              <button
                                type="button"
                                disabled={dupMergingKey !== null}
                                onClick={() => void handleMergeDuplicateGroup(group)}
                                className="inline-flex items-center gap-1 rounded-lg bg-indigo-500/80 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-indigo-500 disabled:opacity-50"
                              >
                                {dupMergingKey === group.group_key ? (
                                  <Loader2 size={11} className="animate-spin" />
                                ) : (
                                  <Check size={11} />
                                )}
                                合并此组
                              </button>
                            </div>

                            <div className="space-y-1">
                              {group.items.map((it) => {
                                const id = it.item_id ?? "";
                                const isKeep = id === keepId;
                                return (
                                  <label
                                    key={id || `${it.position}`}
                                    className={`flex cursor-pointer items-center justify-between gap-2 rounded-xl border px-2.5 py-1.5 text-[11px] transition ${
                                      isKeep
                                        ? "border-indigo-400/45 bg-indigo-500/15 text-white"
                                        : "border-white/[0.06] bg-white/[0.02] text-white/65"
                                    }`}
                                  >
                                    <div className="flex min-w-0 items-center gap-2">
                                      <input
                                        type="radio"
                                        name={`keep-${group.group_key}`}
                                        checked={isKeep}
                                        onChange={() =>
                                          setDupSelectedKeep((prev) => ({
                                            ...prev,
                                            [group.group_key]: id,
                                          }))
                                        }
                                        className="accent-indigo-400"
                                      />
                                      <span className="truncate font-medium">
                                        #{it.position + 1} · {it.custom_title || it.track.title}
                                      </span>
                                      {it.custom_artist && (
                                        <span className="text-white/50">
                                          歌手:{it.custom_artist}
                                        </span>
                                      )}
                                      {it.custom_album && (
                                        <span className="text-white/50">
                                          专辑:{it.custom_album}
                                        </span>
                                      )}
                                      {it.tags && it.tags.length > 0 && (
                                        <span className="text-indigo-200/80">
                                          #{it.tags.join(" #")}
                                        </span>
                                      )}
                                    </div>
                                    <span className="shrink-0 text-[10px]">
                                      {isKeep ? "保留" : "合并移除"}
                                    </span>
                                  </label>
                                );
                              })}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              )}
            </div>
          </motion.div>
        </Dialog>
      )}
    </AnimatePresence>
  );
}
