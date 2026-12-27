import { Dialog } from "./Dialog";
import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Loader2, Plus, Save, Sparkles, Trash2, X } from "lucide-react";
import {
  ipcSmartPlaylistCreate,
  ipcSmartPlaylistPreview,
  ipcSmartPlaylistUpdate,
  type LocalLibrarySortBy,
  type LocalPlaylistTrackView,
  type SmartPlaylist,
  type SmartPlaylistMatchMode,
  type SmartPlaylistRule,
  type SmartRuleField,
  type SmartRuleOp,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";

interface SmartPlaylistModalProps {
  open: boolean;
  editing: SmartPlaylist | null;
  onClose: () => void;
  onSaved: (saved: SmartPlaylist) => void;
  onError: (err: unknown) => void;
}

const FIELD_OPTIONS: Array<{ value: SmartRuleField; label: string; kind: "text" | "number" | "bool" }> = [
  { value: "tag", label: "标签", kind: "text" },
  { value: "title", label: "曲名 / 标题", kind: "text" },
  { value: "artist", label: "歌手 / UP 主", kind: "text" },
  { value: "album", label: "专辑", kind: "text" },
  { value: "owner_name", label: "原 UP 主", kind: "text" },
  { value: "play_count", label: "播放次数", kind: "number" },
  { value: "duration_sec", label: "时长（秒）", kind: "number" },
  { value: "added_within_days", label: "最近 N 天加入", kind: "number" },
  { value: "has_clip", label: "已截取片段", kind: "bool" },
  { value: "is_favorited", label: "本地红心收藏", kind: "bool" },
  { value: "is_multi_part", label: "多 P 视频", kind: "bool" },
];

const TEXT_OPS: Array<{ value: SmartRuleOp; label: string }> = [
  { value: "contains", label: "包含" },
  { value: "not_contains", label: "不包含" },
  { value: "equals", label: "等于" },
  { value: "not_equals", label: "不等于" },
];

const NUM_OPS: Array<{ value: SmartRuleOp; label: string }> = [
  { value: "gte", label: "大于等于 (≥)" },
  { value: "gt", label: "大于 (>)" },
  { value: "lte", label: "小于等于 (≤)" },
  { value: "lt", label: "小于 (<)" },
  { value: "equals", label: "等于 (=)" },
];

const BOOL_OPS: Array<{ value: SmartRuleOp; label: string }> = [
  { value: "is_true", label: "是" },
  { value: "is_false", label: "否" },
];

const SORT_OPTIONS: Array<{ value: LocalLibrarySortBy; label: string }> = [
  { value: "added_at_desc", label: "按添加时间（最新优先）" },
  { value: "added_at_asc", label: "按添加时间（最早优先）" },
  { value: "play_count_desc", label: "按播放次数（最多优先）" },
  { value: "play_count_asc", label: "按播放次数（最少优先）" },
  { value: "owner_name_asc", label: "按 UP 主名称（A → Z）" },
  { value: "owner_name_desc", label: "按 UP 主名称（Z → A）" },
];

function fieldKind(field: SmartRuleField): "text" | "number" | "bool" {
  return FIELD_OPTIONS.find((f) => f.value === field)?.kind ?? "text";
}

function defaultOpForField(field: SmartRuleField): SmartRuleOp {
  const kind = fieldKind(field);
  if (kind === "number") return "gte";
  if (kind === "bool") return "is_true";
  return "contains";
}

export function SmartPlaylistModal({
  open,
  editing,
  onClose,
  onSaved,
  onError,
}: SmartPlaylistModalProps) {
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [matchMode, setMatchMode] = useState<SmartPlaylistMatchMode>("all");
  const [rules, setRules] = useState<SmartPlaylistRule[]>([
    { field: "tag", op: "contains", value: "" },
  ]);
  const [sortBy, setSortBy] = useState<LocalLibrarySortBy>("added_at_desc");
  const [limitText, setLimitText] = useState("");
  const [previewItems, setPreviewItems] = useState<LocalPlaylistTrackView[]>([]);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    if (editing) {
      setTitle(editing.title);
      setDescription(editing.description);
      setMatchMode(editing.rule_set.match_mode);
      setRules(
        editing.rule_set.rules.length > 0
          ? editing.rule_set.rules
          : [{ field: "tag", op: "contains", value: "" }],
      );
      setSortBy(editing.sort_by);
      setLimitText(editing.limit_count ? String(editing.limit_count) : "");
    } else {
      setTitle("");
      setDescription("");
      setMatchMode("all");
      setRules([{ field: "tag", op: "contains", value: "" }]);
      setSortBy("added_at_desc");
      setLimitText("");
    }
  }, [open, editing]);

  useEffect(() => {
    if (!open) return;
    const timer = window.setTimeout(() => {
      setPreviewLoading(true);
      const lim = Number(limitText);
      const validRules = rules.filter(
        (r) => fieldKind(r.field) === "bool" || r.value.trim().length > 0,
      );
      void ipcSmartPlaylistPreview(
        { match_mode: matchMode, rules: validRules },
        sortBy,
        Number.isFinite(lim) && lim > 0 ? Math.floor(lim) : null,
      )
        .then(setPreviewItems)
        .catch(() => setPreviewItems([]))
        .finally(() => setPreviewLoading(false));
    }, 180);
    return () => window.clearTimeout(timer);
  }, [open, matchMode, rules, sortBy, limitText]);

  const applyPreset = (
    presetTitle: string,
    presetRules: SmartPlaylistRule[],
    presetSort: LocalLibrarySortBy = "added_at_desc",
  ) => {
    if (!title.trim()) setTitle(presetTitle);
    setMatchMode("all");
    setRules(presetRules);
    setSortBy(presetSort);
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!title.trim()) {
      onError("请输入智能歌单名称");
      return;
    }
    const validRules = rules.filter(
      (r) => fieldKind(r.field) === "bool" || r.value.trim().length > 0,
    );
    const lim = Number(limitText);
    const limitCount = Number.isFinite(lim) && lim > 0 ? Math.floor(lim) : null;
    setSaving(true);
    try {
      const saved = editing
        ? await ipcSmartPlaylistUpdate(
            editing.id,
            title.trim(),
            description.trim(),
            { match_mode: matchMode, rules: validRules },
            sortBy,
            limitCount,
          )
        : await ipcSmartPlaylistCreate(
            title.trim(),
            description.trim(),
            { match_mode: matchMode, rules: validRules },
            sortBy,
            limitCount,
          );
      onSaved(saved);
      onClose();
    } catch (err) {
      onError(err);
    } finally {
      setSaving(false);
    }
  };

  return (
    <AnimatePresence>
      {open && (
        <Dialog label="智能歌单"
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
            className="glass-modal flex max-h-[85vh] w-full max-w-2xl flex-col rounded-2xl p-5 text-white"
          >
            <div className="mb-4 flex items-center justify-between">
              <div className="flex items-center gap-2">
                <Sparkles size={16} className="text-indigo-300" />
                <h3 className="text-sm font-semibold">
                  {editing ? "编辑智能歌单" : "新建智能歌单"}
                </h3>
              </div>
              <button aria-label="关闭"
                type="button"
                onClick={onClose}
                className="rounded-full p-1 text-white/55 hover:bg-white/10 hover:text-white"
              >
                <X size={16} />
              </button>
            </div>

            <div className="min-h-0 flex-1 space-y-3.5 overflow-y-auto pr-1">
              {/* Quick presets */}
              <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                <span className="text-white/45">快捷模板：</span>
                <button
                  type="button"
                  onClick={() =>
                    applyPreset(
                      "常听精选",
                      [{ field: "play_count", op: "gte", value: "3" }],
                      "play_count_desc",
                    )
                  }
                  className="rounded-full border border-white/12 bg-white/[0.06] px-2.5 py-0.5 text-white/75 hover:bg-white/12"
                >
                  常听精选 (播放 ≥ 3)
                </button>
                <button
                  type="button"
                  onClick={() =>
                    applyPreset("已剪辑片段", [{ field: "has_clip", op: "is_true", value: "true" }])
                  }
                  className="rounded-full border border-white/12 bg-white/[0.06] px-2.5 py-0.5 text-white/75 hover:bg-white/12"
                >
                  已剪辑片段
                </button>
                <button
                  type="button"
                  onClick={() =>
                    applyPreset("本地红心收藏", [
                      { field: "is_favorited", op: "is_true", value: "true" },
                    ])
                  }
                  className="rounded-full border border-white/12 bg-white/[0.06] px-2.5 py-0.5 text-white/75 hover:bg-white/12"
                >
                  本地红心收藏
                </button>
                <button
                  type="button"
                  onClick={() =>
                    applyPreset("最近 7 天新曲", [
                      { field: "added_within_days", op: "lte", value: "7" },
                    ])
                  }
                  className="rounded-full border border-white/12 bg-white/[0.06] px-2.5 py-0.5 text-white/75 hover:bg-white/12"
                >
                  最近 7 天新曲
                </button>
              </div>

              <div className="grid grid-cols-2 gap-3">
                <div>
                  <label className="mb-1 block text-[11px] text-white/60">歌单名称</label>
                  <input
                    required
                    value={title}
                    onChange={(e) => setTitle(e.target.value)}
                    placeholder="例如：深夜纯音乐"
                    className="w-full rounded-xl border border-white/12 bg-white/[0.06] px-3 py-2 text-xs text-white outline-none focus:border-indigo-400/60"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[11px] text-white/60">说明（可选）</label>
                  <input
                    value={description}
                    onChange={(e) => setDescription(e.target.value)}
                    placeholder="自动聚合符合条件的曲目"
                    className="w-full rounded-xl border border-white/12 bg-white/[0.06] px-3 py-2 text-xs text-white outline-none focus:border-indigo-400/60"
                  />
                </div>
              </div>

              {/* Match mode & sorting */}
              <div className="grid grid-cols-3 gap-2.5">
                <div>
                  <label className="mb-1 block text-[11px] text-white/60">匹配方式</label>
                  <select
                    value={matchMode}
                    onChange={(e) => setMatchMode(e.target.value as SmartPlaylistMatchMode)}
                    className="w-full rounded-xl border border-white/12 bg-[#1a1d2b] px-2.5 py-2 text-xs text-white outline-none"
                  >
                    <option value="all">满足全部规则 (AND)</option>
                    <option value="any">满足任一规则 (OR)</option>
                  </select>
                </div>
                <div>
                  <label className="mb-1 block text-[11px] text-white/60">排序方式</label>
                  <select
                    value={sortBy}
                    onChange={(e) => setSortBy(e.target.value as LocalLibrarySortBy)}
                    className="w-full rounded-xl border border-white/12 bg-[#1a1d2b] px-2.5 py-2 text-xs text-white outline-none"
                  >
                    {SORT_OPTIONS.map((o) => (
                      <option key={o.value} value={o.value}>
                        {o.label}
                      </option>
                    ))}
                  </select>
                </div>
                <div>
                  <label className="mb-1 block text-[11px] text-white/60">数量上限（留空不限）</label>
                  <input
                    type="number"
                    min={1}
                    value={limitText}
                    onChange={(e) => setLimitText(e.target.value)}
                    placeholder="不限"
                    className="w-full rounded-xl border border-white/12 bg-white/[0.06] px-3 py-2 text-xs text-white outline-none"
                  />
                </div>
              </div>

              {/* Dynamic rule list */}
              <div className="space-y-2 rounded-xl border border-white/10 bg-white/[0.03] p-3">
                <div className="flex items-center justify-between">
                  <span className="text-[11px] font-medium text-white/75">筛选规则</span>
                  <button
                    type="button"
                    onClick={() =>
                      setRules((prev) => [...prev, { field: "tag", op: "contains", value: "" }])
                    }
                    className="inline-flex items-center gap-1 rounded-lg bg-white/10 px-2 py-1 text-[11px] text-white hover:bg-white/15"
                  >
                    <Plus size={11} />
                    添加规则
                  </button>
                </div>

                {rules.map((rule, idx) => {
                  const kind = fieldKind(rule.field);
                  const ops = kind === "number" ? NUM_OPS : kind === "bool" ? BOOL_OPS : TEXT_OPS;
                  return (
                    <div key={idx} className="flex items-center gap-2">
                      <select
                        value={rule.field}
                        onChange={(e) => {
                          const nextField = e.target.value as SmartRuleField;
                          setRules((prev) =>
                            prev.map((r, i) =>
                              i === idx
                                ? {
                                    field: nextField,
                                    op: defaultOpForField(nextField),
                                    value: fieldKind(nextField) === "bool" ? "true" : "",
                                  }
                                : r,
                            ),
                          );
                        }}
                        className="w-36 rounded-lg border border-white/12 bg-[#1a1d2b] px-2 py-1.5 text-xs text-white outline-none"
                      >
                        {FIELD_OPTIONS.map((f) => (
                          <option key={f.value} value={f.value}>
                            {f.label}
                          </option>
                        ))}
                      </select>

                      <select
                        value={rule.op}
                        onChange={(e) =>
                          setRules((prev) =>
                            prev.map((r, i) =>
                              i === idx ? { ...r, op: e.target.value as SmartRuleOp } : r,
                            ),
                          )
                        }
                        className="w-32 rounded-lg border border-white/12 bg-[#1a1d2b] px-2 py-1.5 text-xs text-white outline-none"
                      >
                        {ops.map((o) => (
                          <option key={o.value} value={o.value}>
                            {o.label}
                          </option>
                        ))}
                      </select>

                      {kind !== "bool" ? (
                        <input
                          type={kind === "number" ? "number" : "text"}
                          value={rule.value}
                          onChange={(e) =>
                            setRules((prev) =>
                              prev.map((r, i) =>
                                i === idx ? { ...r, value: e.target.value } : r,
                              ),
                            )
                          }
                          placeholder={kind === "number" ? "输入数字" : "输入关键词或标签"}
                          className="min-w-0 flex-1 rounded-lg border border-white/12 bg-white/[0.06] px-2.5 py-1.5 text-xs text-white outline-none"
                        />
                      ) : (
                        <div className="flex-1 text-[11px] text-white/45">
                          自动实时检测曲库状态
                        </div>
                      )}

                      <button
                        type="button"
                        disabled={rules.length <= 1}
                        onClick={() => setRules((prev) => prev.filter((_, i) => i !== idx))}
                        className="rounded p-1.5 text-white/40 hover:bg-rose-500/20 hover:text-rose-200 disabled:opacity-25"
                        title="删除此规则"
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  );
                })}
              </div>

              {/* Live preview */}
              <div className="rounded-xl border border-white/10 bg-white/[0.03] p-3">
                <div className="mb-2 flex items-center justify-between text-[11px]">
                  <span className="font-medium text-white/75">
                    实时命中预览（{previewItems.length} 首）
                  </span>
                  {previewLoading && <Loader2 size={12} className="animate-spin text-indigo-300" />}
                </div>
                {previewItems.length === 0 ? (
                  <div className="py-3 text-center text-[11px] text-white/40">
                    当前规则暂未匹配到曲目
                  </div>
                ) : (
                  <div className="max-h-32 space-y-1 overflow-y-auto pr-1 text-[11px]">
                    {previewItems.slice(0, 8).map((it) => (
                      <div
                        key={it.item_id ?? `${it.track.bvid}-${it.cid}-${it.position}`}
                        className="flex items-center justify-between gap-2 rounded-lg bg-white/[0.04] px-2.5 py-1"
                      >
                        <span className="truncate text-white/85">
                          {it.custom_title || it.track.title}
                        </span>
                        <span className="shrink-0 text-white/45">
                          {it.custom_artist || it.track.owner_name}
                        </span>
                      </div>
                    ))}
                    {previewItems.length > 8 && (
                      <div className="text-center text-[10px] text-white/40">
                        还有 {previewItems.length - 8} 首匹配曲目…
                      </div>
                    )}
                  </div>
                )}
              </div>
            </div>

            <div className="mt-4 flex items-center justify-end gap-2">
              <button
                type="button"
                onClick={onClose}
                className="rounded-xl border border-white/12 px-3.5 py-1.5 text-xs text-white/70 hover:bg-white/10"
              >
                取消
              </button>
              <button
                type="submit"
                disabled={saving}
                className="inline-flex items-center gap-1.5 rounded-xl bg-indigo-500 px-4 py-1.5 text-xs font-medium text-white hover:bg-indigo-400 disabled:opacity-50"
              >
                {saving ? <Loader2 size={13} className="animate-spin" /> : <Save size={13} />}
                保存智能歌单
              </button>
            </div>
          </motion.form>
        </Dialog>
      )}
    </AnimatePresence>
  );
}
