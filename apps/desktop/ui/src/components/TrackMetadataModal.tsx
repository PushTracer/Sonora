import { Dialog } from "./Dialog";
import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { ImagePlus, Loader2, Plus, RotateCcw, Save, Tag, X } from "lucide-react";
import {
  ipcLibraryBatchUpdateTags,
  ipcLibraryListTags,
  ipcLibraryUploadCustomCover,
  ipcPlaylistUpdateItemMetadata,
  sonoraCoverUrl,
  type LocalPlaylistTrackView,
  type TagSummary,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";

interface TrackMetadataModalProps {
  open: boolean;
  item: LocalPlaylistTrackView | null;
  batchItemIds?: string[] | null;
  onClose: () => void;
  onSaved: () => void;
  onNotice: (msg: string) => void;
  onError: (err: unknown) => void;
}

export function TrackMetadataModal({
  open,
  item,
  batchItemIds = null,
  onClose,
  onSaved,
  onNotice,
  onError,
}: TrackMetadataModalProps) {
  const isBatchMode = Boolean(batchItemIds && batchItemIds.length > 0 && !item);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const [customTitle, setCustomTitle] = useState("");
  const [customArtist, setCustomArtist] = useState("");
  const [customAlbum, setCustomAlbum] = useState("");
  const [customCoverHash, setCustomCoverHash] = useState<string | null>(null);
  const [tags, setTags] = useState<string[]>([]);
  const [removeTags, setRemoveTags] = useState<string[]>([]);
  const [tagInput, setTagInput] = useState("");
  const [knownTags, setKnownTags] = useState<TagSummary[]>([]);
  const [uploadingCover, setUploadingCover] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    setTagInput("");
    setRemoveTags([]);
    if (item) {
      setCustomTitle(item.custom_title ?? "");
      setCustomArtist(item.custom_artist ?? "");
      setCustomAlbum(item.custom_album ?? "");
      setCustomCoverHash(item.custom_cover_hash ?? null);
      setTags(item.tags ?? []);
    } else {
      setCustomTitle("");
      setCustomArtist("");
      setCustomAlbum("");
      setCustomCoverHash(null);
      setTags([]);
    }
    void ipcLibraryListTags(null)
      .then(setKnownTags)
      .catch(() => setKnownTags([]));
  }, [open, item]);

  const addTagChip = (raw: string) => {
    const cleaned = raw.trim();
    if (!cleaned) return;
    if (!tags.some((t) => t.toLowerCase() === cleaned.toLowerCase())) {
      setTags((prev) => [...prev, cleaned]);
    }
    setRemoveTags((prev) => prev.filter((t) => t.toLowerCase() !== cleaned.toLowerCase()));
    setTagInput("");
  };

  const handleUploadCover = async (file: File | null) => {
    if (!file) return;
    setUploadingCover(true);
    try {
      if (file.size > 12 * 1024 * 1024) throw new Error("自定义封面文件不能超过 12 MB");
      const buf = await file.arrayBuffer();
      const bytes = Array.from(new Uint8Array(buf));
      const res = await ipcLibraryUploadCustomCover(bytes);
      setCustomCoverHash(res.cover_hash);
      onNotice("已上传并生成自定义封面");
    } catch (err) {
      onError(err);
    } finally {
      setUploadingCover(false);
      if (fileInputRef.current) fileInputRef.current.value = "";
    }
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (saving || uploadingCover) return;
    setSaving(true);
    try {
      if (isBatchMode && batchItemIds) {
        const finalAdd = tagInput.trim() ? [...tags, tagInput.trim()] : tags;
        if (finalAdd.length === 0 && removeTags.length === 0) {
          onNotice("请先选择要添加或移除的标签");
          setSaving(false);
          return;
        }
        const count = await ipcLibraryBatchUpdateTags(batchItemIds, finalAdd, removeTags);
        onNotice(`已批量更新 ${count} 首曲目的标签`);
        onSaved();
        onClose();
        return;
      }

      if (!item || !item.item_id) {
        throw new Error("缺少曲库条目 ID");
      }
      const finalTags = tagInput.trim() ? [...tags, tagInput.trim()] : tags;
      await ipcPlaylistUpdateItemMetadata(item.item_id, {
        custom_title: customTitle.trim() || null,
        custom_artist: customArtist.trim() || null,
        custom_album: customAlbum.trim() || null,
        custom_cover_hash: customCoverHash,
        tags: finalTags,
      });
      onNotice("已保存自定义曲库信息");
      onSaved();
      onClose();
    } catch (err) {
      onError(err);
    } finally {
      setSaving(false);
    }
  };

  const previewHash = customCoverHash ?? item?.track.cover_hash ?? null;
  const previewUrl = sonoraCoverUrl(previewHash, 256);

  return (
    <AnimatePresence>
      {open && (
        <Dialog label="编辑曲目信息"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm"
          onClick={onClose}
        >
          <motion.form
            onSubmit={(e) => void handleSave(e)}
            initial={{ opacity: 0, scale: 0.96, y: 12 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.96, y: 12 }}
            transition={SPRING_FLUID}
            onClick={(e) => e.stopPropagation()}
            className="glass-modal flex w-full max-w-lg flex-col rounded-2xl p-5 text-white"
          >
            <div className="mb-4 flex items-center justify-between">
              <div>
                <h3 className="text-sm font-semibold">
                  {isBatchMode
                    ? `批量编辑标签（已选 ${batchItemIds?.length ?? 0} 首）`
                    : "编辑曲目信息与标签"}
                </h3>
                {item && (
                  <p className="mt-0.5 truncate text-[11px] text-white/45">
                    原视频：{item.track.title} · {item.track.bvid}
                    {item.cid > 0 ? ` · cid ${item.cid}` : ""}
                  </p>
                )}
              </div>
              <button aria-label="关闭"
                type="button"
                onClick={onClose}
                className="rounded-full p-1 text-white/55 hover:bg-white/10 hover:text-white"
              >
                <X size={16} />
              </button>
            </div>

            {!isBatchMode && item && (
              <div className="space-y-3">
                {/* Custom cover row */}
                <div className="flex items-center gap-3.5 rounded-xl border border-white/10 bg-white/[0.04] p-3">
                  <div className="h-16 w-20 shrink-0 overflow-hidden rounded-lg bg-white/10">
                    {previewUrl ? (
                      <img src={previewUrl} alt="" className="h-full w-full object-cover" />
                    ) : (
                      <div className="flex h-full w-full items-center justify-center text-[11px] text-white/35">
                        无封面
                      </div>
                    )}
                  </div>
                  <div className="min-w-0 flex-1 space-y-1.5">
                    <div className="text-xs font-medium text-white/90">
                      {customCoverHash ? "已启用自定义封面" : "当前使用 B 站原封面"}
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <input
                        ref={fileInputRef}
                        type="file"
                        accept="image/png,image/jpeg,image/webp,image/gif"
                        className="hidden"
                        onChange={(e) => void handleUploadCover(e.target.files?.[0] ?? null)}
                      />
                      <button
                        type="button"
                        disabled={uploadingCover}
                        onClick={() => fileInputRef.current?.click()}
                        className="inline-flex items-center gap-1 rounded-lg border border-indigo-400/35 bg-indigo-500/20 px-2.5 py-1 text-[11px] font-medium text-indigo-100 hover:bg-indigo-500/30 disabled:opacity-50"
                      >
                        {uploadingCover ? (
                          <Loader2 size={12} className="animate-spin" />
                        ) : (
                          <ImagePlus size={12} />
                        )}
                        上传自定义封面
                      </button>
                      {customCoverHash && (
                        <button
                          type="button"
                          onClick={() => setCustomCoverHash(null)}
                          className="inline-flex items-center gap-1 rounded-lg border border-white/15 bg-white/[0.06] px-2.5 py-1 text-[11px] text-white/75 hover:bg-white/12"
                        >
                          <RotateCcw size={11} />
                          恢复原封面
                        </button>
                      )}
                    </div>
                  </div>
                </div>

                <div>
                  <label className="mb-1 block text-[11px] text-white/60">
                    自定义曲名（留空则显示原视频标题）
                  </label>
                  <input
                    value={customTitle}
                    onChange={(e) => setCustomTitle(e.target.value)}
                    placeholder={item.track.title}
                    className="w-full rounded-xl border border-white/12 bg-white/[0.06] px-3 py-2 text-xs text-white outline-none focus:border-indigo-400/60"
                  />
                </div>

                <div className="grid grid-cols-2 gap-3">
                  <div>
                    <label className="mb-1 block text-[11px] text-white/60">
                      自定义歌手（留空则显示 UP 主）
                    </label>
                    <input
                      value={customArtist}
                      onChange={(e) => setCustomArtist(e.target.value)}
                      placeholder={item.track.owner_name}
                      className="w-full rounded-xl border border-white/12 bg-white/[0.06] px-3 py-2 text-xs text-white outline-none focus:border-indigo-400/60"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] text-white/60">自定义专辑</label>
                    <input
                      value={customAlbum}
                      onChange={(e) => setCustomAlbum(e.target.value)}
                      placeholder="例如：2025 演唱会 Live"
                      className="w-full rounded-xl border border-white/12 bg-white/[0.06] px-3 py-2 text-xs text-white outline-none focus:border-indigo-400/60"
                    />
                  </div>
                </div>
              </div>
            )}

            {/* Tags editor */}
            <div className={isBatchMode ? "" : "mt-3"}>
              <label className="mb-1 block text-[11px] text-white/60">
                {isBatchMode ? "要批量添加的标签" : "曲目标签（可用于搜索和智能歌单）"}
              </label>
              <div className="flex gap-2">
                <input
                  value={tagInput}
                  onChange={(e) => setTagInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      addTagChip(tagInput);
                    }
                  }}
                  placeholder="输入标签名回车添加，如 翻唱、纯音乐、Live…"
                  className="flex-1 rounded-xl border border-white/12 bg-white/[0.06] px-3 py-1.5 text-xs text-white outline-none focus:border-indigo-400/60"
                />
                <button
                  type="button"
                  onClick={() => addTagChip(tagInput)}
                  className="inline-flex items-center gap-1 rounded-xl border border-white/15 bg-white/[0.08] px-3 py-1.5 text-xs text-white hover:bg-white/15"
                >
                  <Plus size={12} />
                  添加
                </button>
              </div>

              {tags.length > 0 && (
                <div className="mt-2 flex flex-wrap gap-1.5">
                  {tags.map((t) => (
                    <span
                      key={t}
                      className="inline-flex items-center gap-1 rounded-full border border-indigo-400/35 bg-indigo-500/20 px-2.5 py-0.5 text-[11px] text-indigo-100"
                    >
                      <Tag size={10} />
                      {t}
                      <button aria-label="移除标签"
                        type="button"
                        onClick={() => setTags((prev) => prev.filter((x) => x !== t))}
                        className="ml-0.5 text-indigo-200/70 hover:text-white"
                      >
                        <X size={10} />
                      </button>
                    </span>
                  ))}
                </div>
              )}

              {knownTags.length > 0 && (
                <div className="mt-2.5">
                  <div className="mb-1 text-[10.5px] text-white/45">
                    {isBatchMode
                      ? "点击已有标签快速加入，右键或下方标记为批量移除："
                      : "常用标签（点击快速添加）："}
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {knownTags.slice(0, 16).map((summary) => {
                      const inAdd = tags.some(
                        (t) => t.toLowerCase() === summary.tag.toLowerCase(),
                      );
                      const inRemove = removeTags.some(
                        (t) => t.toLowerCase() === summary.tag.toLowerCase(),
                      );
                      return (
                        <div key={summary.tag} className="inline-flex items-center gap-0.5">
                          <button
                            type="button"
                            onClick={() => addTagChip(summary.tag)}
                            className={`rounded-full border px-2 py-0.5 text-[10.5px] transition ${
                              inAdd
                                ? "border-indigo-400/50 bg-indigo-500/25 text-indigo-100"
                                : "border-white/10 bg-white/[0.05] text-white/65 hover:bg-white/12 hover:text-white"
                            }`}
                          >
                            #{summary.tag} ({summary.count})
                          </button>
                          {isBatchMode && (
                            <button
                              type="button"
                              onClick={() => {
                                if (inRemove) {
                                  setRemoveTags((prev) =>
                                    prev.filter(
                                      (x) => x.toLowerCase() !== summary.tag.toLowerCase(),
                                    ),
                                  );
                                } else {
                                  setTags((prev) =>
                                    prev.filter(
                                      (x) => x.toLowerCase() !== summary.tag.toLowerCase(),
                                    ),
                                  );
                                  setRemoveTags((prev) => [...prev, summary.tag]);
                                }
                              }}
                              className={`rounded-full px-1.5 py-0.5 text-[10px] transition ${
                                inRemove
                                  ? "bg-rose-500/35 text-rose-100"
                                  : "text-white/35 hover:bg-rose-500/20 hover:text-rose-200"
                              }`}
                              title="批量移除此标签"
                            >
                              {inRemove ? "将移除" : "×"}
                            </button>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>

            <div className="mt-5 flex items-center justify-end gap-2">
              <button
                type="button"
                onClick={onClose}
                className="rounded-xl border border-white/12 px-3.5 py-1.5 text-xs text-white/70 hover:bg-white/10"
              >
                取消
              </button>
              <button
                type="submit"
                disabled={saving || uploadingCover}
                className="inline-flex items-center gap-1.5 rounded-xl bg-indigo-500 px-4 py-1.5 text-xs font-medium text-white hover:bg-indigo-400 disabled:opacity-50"
              >
                {saving ? <Loader2 size={13} className="animate-spin" /> : <Save size={13} />}
                保存
              </button>
            </div>
          </motion.form>
        </Dialog>
      )}
    </AnimatePresence>
  );
}
