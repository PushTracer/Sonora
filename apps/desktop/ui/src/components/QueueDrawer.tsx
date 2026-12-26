import { AnimatePresence, motion } from "motion/react";
import { Play, X } from "lucide-react";
import { ipcPlayerJumpQueue } from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import { usePlayerStore } from "../store/playerStore";

export function QueueDrawer() {
  const open = usePlayerStore((s) => s.queueOpen);
  const setOpen = usePlayerStore((s) => s.setQueueOpen);
  const queue = usePlayerStore((s) => s.queue);

  return (
    <AnimatePresence>
      {open && (
        <motion.aside
          initial={{ opacity: 0, x: 24 }}
          animate={{ opacity: 1, x: 0 }}
          exit={{ opacity: 0, x: 24 }}
          transition={SPRING_FLUID}
          className="glass-dock fixed bottom-24 right-4 top-14 z-30 flex w-80 flex-col rounded-2xl p-4"
        >
          <div className="mb-3 flex items-center justify-between">
            <div>
              <h3 className="text-sm font-semibold text-white">播放队列</h3>
              <p className="text-[11px] text-white/45 tabular-nums">
                {queue.items.length} 首 · 15s 自动预热下一首
              </p>
            </div>
            <button
              type="button"
              onClick={() => setOpen(false)}
              className="rounded-full p-1 text-white/55 hover:bg-white/10 hover:text-white"
            >
              <X size={15} />
            </button>
          </div>

          <div className="flex-1 space-y-1 overflow-y-auto pr-1">
            {queue.items.length === 0 ? (
              <div className="py-12 text-center text-xs text-white/40">队列为空</div>
            ) : (
              queue.items.map((item, idx) => {
                const active = queue.current_index === idx;
                return (
                  <button
                    key={`${item.bvid}-${item.cid}-${idx}`}
                    type="button"
                    onClick={() => void ipcPlayerJumpQueue(idx)}
                    className={`flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2 text-left text-xs transition ${
                      active
                        ? "bg-indigo-500/25 text-white"
                        : "text-white/70 hover:bg-white/[0.08] hover:text-white"
                    }`}
                  >
                    <span className="w-5 text-center text-[10px] text-white/40 tabular-nums">
                      {active ? <Play size={11} className="mx-auto text-indigo-300" /> : idx + 1}
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="truncate font-medium">
                        {item.part_title || item.title}
                      </div>
                      <div className="truncate text-[10px] text-white/45">
                        {item.part_title && item.part_title !== item.title
                          ? `${item.owner_name} · ${item.title}`
                          : item.owner_name}
                      </div>
                    </div>
                  </button>
                );
              })
            )}
          </div>
        </motion.aside>
      )}
    </AnimatePresence>
  );
}
