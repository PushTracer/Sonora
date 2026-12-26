import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Link2, Play, Search } from "lucide-react";
import {
  ipcResolveBiliInput,
  ipcSearchBili,
  ipcVideoGetParts,
  type Track,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import { useLibraryStore } from "../store/libraryStore";
import { usePlayerStore } from "../store/playerStore";

interface CommandPaletteProps {
  onPlayTrack: (track: Track) => void;
}

/**
 * Spotlight Command Palette (`⌘K` / `Ctrl+K`):
 * instant local folder filter, live Bilibili WBI search, and BV/av/`b23.tv` paste-and-play.
 */
export function CommandPalette({ onPlayTrack }: CommandPaletteProps) {
  const open = usePlayerStore((s) => s.commandPaletteOpen);
  const setOpen = usePlayerStore((s) => s.setCommandPaletteOpen);
  const folderTracks = useLibraryStore((s) => s.folderTracks);

  const [query, setQuery] = useState("");
  const [remoteResults, setRemoteResults] = useState<Track[]>([]);
  const [loading, setLoading] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setQuery("");
      setRemoteResults([]);
      window.setTimeout(() => inputRef.current?.focus(), 40);
    }
  }, [open]);

  const localMatches = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return folderTracks.slice(0, 6).map((i) => i.track);
    return folderTracks
      .map((i) => i.track)
      .filter((t) => t.title.toLowerCase().includes(q) || t.owner_name.toLowerCase().includes(q))
      .slice(0, 6);
  }, [folderTracks, query]);

  const isLink = /^(BV|av|https?:\/\/|b23\.tv)/i.test(query.trim());

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = query.trim();
    if (!trimmed) return;
    setLoading(true);
    try {
      if (isLink) {
        const resolved = await ipcResolveBiliInput(trimmed);
        if (resolved.kind === "bvid") {
          const { track } = await ipcVideoGetParts(resolved.bvid);
          onPlayTrack(track);
          setOpen(false);
          return;
        }
      }
      const res = await ipcSearchBili(trimmed, 1);
      setRemoteResults(res.items.slice(0, 8));
    } finally {
      setLoading(false);
    }
  };

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          className="fixed inset-0 z-50 flex items-start justify-center bg-black/55 pt-[14vh] backdrop-blur-md"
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
            className="glass-dock w-full max-w-xl overflow-hidden rounded-2xl"
            style={{ background: "rgba(22, 24, 34, 0.92)" }}
          >
            <form onSubmit={(e) => void handleSubmit(e)} className="flex items-center gap-3 border-b border-white/10 px-4 py-3.5">
              {isLink ? (
                <Link2 size={17} className="shrink-0 text-indigo-300" />
              ) : (
                <Search size={17} className="shrink-0 text-white/45" />
              )}
              <input
                ref={inputRef}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="检索本地收藏、搜索 B 站，或粘贴 BV / 链接 / b23.tv 回车即播…"
                className="flex-1 bg-transparent text-sm text-white placeholder-white/40 outline-none"
              />
              <kbd className="rounded bg-white/10 px-1.5 py-0.5 text-[10px] text-white/50">Esc</kbd>
            </form>

            <div className="max-h-[380px] overflow-y-auto p-2">
              {loading && (
                <div className="py-6 text-center text-xs text-white/50">正在解析 / 搜索…</div>
              )}

              {localMatches.length > 0 && (
                <div className="mb-2">
                  <div className="px-2.5 py-1 text-[10px] font-medium uppercase tracking-wider text-white/35">
                    本地缓存收藏
                  </div>
                  {localMatches.map((t) => (
                    <button
                      key={`loc-${t.bvid}`}
                      type="button"
                      onClick={() => {
                        onPlayTrack(t);
                        setOpen(false);
                      }}
                      className="flex w-full items-center gap-3 rounded-xl px-3 py-2 text-left text-xs transition hover:bg-white/10"
                    >
                      <Play size={12} className="shrink-0 text-indigo-300" />
                      <span className="flex-1 truncate text-white/90">{t.title}</span>
                      <span className="truncate text-[11px] text-white/45">{t.owner_name}</span>
                    </button>
                  ))}
                </div>
              )}

              {remoteResults.length > 0 && (
                <div>
                  <div className="px-2.5 py-1 text-[10px] font-medium uppercase tracking-wider text-white/35">
                    B 站全站搜索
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
        </motion.div>
      )}
    </AnimatePresence>
  );
}
