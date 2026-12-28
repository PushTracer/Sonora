import { useEffect, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { AnimatePresence, motion } from "motion/react";
import {
  ArrowDown,
  ArrowUp,
  GripVertical,
  Play,
  Repeat,
  Repeat1,
  Scissors,
  Shuffle,
  Trash2,
  X,
} from "lucide-react";
import {
  ipcPlayerClearQueue,
  ipcPlayerJumpQueue,
  ipcPlayerRemoveQueueItem,
  ipcPlayerReorderQueue,
  type PlayMode,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import { usePlayerStore } from "../store/playerStore";

const MODE_LABELS: Record<PlayMode, string> = {
  sequential: "顺序播放",
  repeat_all: "列表循环",
  repeat_one: "单曲循环",
  shuffle: "随机播放",
};

export function QueueDrawer() {
  const open = usePlayerStore((s) => s.queueOpen);
  const setOpen = usePlayerStore((s) => s.setQueueOpen);
  const queue = usePlayerStore((s) => s.queue);

  const [dragFromIdx, setDragFromIdx] = useState<number | null>(null);
  const [dragOverIdx, setDragOverIdx] = useState<number | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const rows = useVirtualizer({
    count: queue.items.length,
    enabled: open,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 52,
    overscan: 8,
  });
  useEffect(() => {
    if (open && queue.current_index != null) {
      rows.scrollToIndex(queue.current_index, { align: "auto" });
    }
  }, [open, queue.current_index, rows]);

  const handleMove = (fromIndex: number, toIndex: number) => {
    if (
      fromIndex === toIndex ||
      fromIndex < 0 ||
      toIndex < 0 ||
      fromIndex >= queue.items.length ||
      toIndex >= queue.items.length
    ) {
      return;
    }
    void ipcPlayerReorderQueue(fromIndex, toIndex);
  };

  return (
    <AnimatePresence>
      {open && (
        <motion.aside
          initial={{ opacity: 0, x: 24 }}
          animate={{ opacity: 1, x: 0 }}
          exit={{ opacity: 0, x: 24 }}
          transition={SPRING_FLUID}
          className="glass-dock fixed bottom-24 right-4 top-14 z-30 flex w-84 flex-col rounded-2xl p-4"
        >
          <div className="mb-3 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <h3 className="text-sm font-semibold text-white">播放队列</h3>
                <span className="inline-flex items-center gap-1 rounded-full bg-white/10 px-2 py-0.5 text-[10px] text-white/75">
                  {queue.mode === "shuffle" ? (
                    <Shuffle size={10} />
                  ) : queue.mode === "repeat_one" ? (
                    <Repeat1 size={10} />
                  ) : (
                    <Repeat size={10} />
                  )}
                  {MODE_LABELS[queue.mode]}
                </span>
              </div>
              <p className="mt-0.5 text-[11px] text-white/45 tabular-nums">
                {queue.items.length} 首 · 拖拽调整顺序 · 重启自动恢复
              </p>
            </div>
            <div className="flex items-center gap-1">
              {queue.items.length > 0 && (
                <button
                  type="button"
                  onClick={() => void ipcPlayerClearQueue()}
                  className="inline-flex items-center gap-1 rounded-lg px-2 py-1 text-[11px] text-white/55 transition hover:bg-rose-500/20 hover:text-rose-200"
                  title="清空播放队列"
                >
                  <Trash2 size={12} />
                  清空
                </button>
              )}
              <button
                type="button"
                onClick={() => setOpen(false)}
                className="rounded-full p-1 text-white/55 hover:bg-white/10 hover:text-white"
                title="关闭队列面板"
              >
                <X size={15} />
              </button>
            </div>
          </div>

          <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto pr-1">
            {queue.items.length === 0 ? (
              <div className="py-12 text-center text-xs text-white/40">队列为空</div>
            ) : (
              <div className="relative" style={{ height: rows.getTotalSize() }}>
              {rows.getVirtualItems().map(({ index: idx, start }) => {
                const item = queue.items[idx];
                const active = queue.current_index === idx;
                const isDragging = dragFromIdx === idx;
                const isDragOver = dragOverIdx === idx && dragFromIdx !== null && dragFromIdx !== idx;
                const hasClips = Boolean(item.clip_segments && item.clip_segments.length > 0);
                return (
                  <div
                    key={`${item.bvid}-${item.cid}-${idx}`}
                    style={{ position: "absolute", top: start, height: 48 }}
                    draggable
                    onDragStart={(e) => {
                      setDragFromIdx(idx);
                      e.dataTransfer.effectAllowed = "move";
                      e.dataTransfer.setData("text/plain", String(idx));
                    }}
                    onDragOver={(e) => {
                      e.preventDefault();
                      e.dataTransfer.dropEffect = "move";
                      if (dragOverIdx !== idx) setDragOverIdx(idx);
                    }}
                    onDragLeave={() => {
                      if (dragOverIdx === idx) setDragOverIdx(null);
                    }}
                    onDrop={(e) => {
                      e.preventDefault();
                      const raw = e.dataTransfer.getData("text/plain");
                      const from = dragFromIdx ?? (raw ? Number(raw) : -1);
                      setDragFromIdx(null);
                      setDragOverIdx(null);
                      if (Number.isInteger(from) && from >= 0) {
                        handleMove(from, idx);
                      }
                    }}
                    onDragEnd={() => {
                      setDragFromIdx(null);
                      setDragOverIdx(null);
                    }}
                    className={`group flex w-full items-center gap-1.5 rounded-xl border px-2 py-1.5 text-left text-xs transition ${
                      isDragOver
                        ? "border-indigo-400 bg-indigo-500/20"
                        : active
                          ? "border-indigo-400/35 bg-indigo-500/25 text-white"
                          : "border-transparent text-white/75 hover:bg-white/[0.08] hover:text-white"
                    } ${isDragging ? "opacity-45" : ""}`}
                  >
                    <span
                      className="cursor-grab text-white/25 transition hover:text-white/65 active:cursor-grabbing"
                      title="拖拽调整队列顺序"
                    >
                      <GripVertical size={13} />
                    </span>

                    <button
                      type="button"
                      onClick={() => void ipcPlayerJumpQueue(idx, item).catch(() => {})}
                      className="flex min-w-0 flex-1 items-center gap-2 text-left"
                    >
                      <span className="w-5 shrink-0 text-center text-[10px] text-white/40 tabular-nums">
                        {active ? (
                          <Play size={11} className="mx-auto text-indigo-300" />
                        ) : (
                          idx + 1
                        )}
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1 truncate font-medium">
                          <span className="truncate">{item.part_title || item.title}</span>
                          {hasClips && (
                            <Scissors
                              size={10}
                              className="shrink-0 text-indigo-300"
                              aria-label="含时间码剪辑"
                            />
                          )}
                        </div>
                        <div className="truncate text-[10px] text-white/45">
                          {item.part_title && item.part_title !== item.title
                            ? `${item.owner_name} · ${item.title}`
                            : item.owner_name}
                        </div>
                      </div>
                    </button>

                    <div className="flex shrink-0 items-center gap-0.5 opacity-0 transition group-hover:opacity-100 focus-within:opacity-100">
                      <button
                        type="button"
                        disabled={idx === 0}
                        onClick={() => handleMove(idx, idx - 1)}
                        className="rounded p-1 text-white/45 hover:bg-white/10 hover:text-white disabled:opacity-25"
                        title="上移一位"
                      >
                        <ArrowUp size={11} />
                      </button>
                      <button
                        type="button"
                        disabled={idx === queue.items.length - 1}
                        onClick={() => handleMove(idx, idx + 1)}
                        className="rounded p-1 text-white/45 hover:bg-white/10 hover:text-white disabled:opacity-25"
                        title="下移一位"
                      >
                        <ArrowDown size={11} />
                      </button>
                      <button
                        type="button"
                        onClick={() => void ipcPlayerRemoveQueueItem(idx)}
                        className="rounded p-1 text-white/45 hover:bg-rose-500/20 hover:text-rose-200"
                        title="从队列移除"
                      >
                        <X size={11} />
                      </button>
                    </div>
                  </div>
                );
              })}
              </div>
            )}
          </div>
        </motion.aside>
      )}
    </AnimatePresence>
  );
}
