import { useState } from "react";
import {
  Clock,
  Disc3,
  FolderDown,
  Library,
  ListMusic,
  LogIn,
  LogOut,
  Palette,
  Plus,
  Sparkles,
  Trash2,
} from "lucide-react";
import { sonoraCoverUrl } from "../lib/ipc";
import { useAuthStore } from "../store/authStore";
import { useLibraryStore } from "../store/libraryStore";
import { useThemeStore } from "../store/themeStore";

interface SidebarProps {
  onOpenImport: (tab: "manual" | "favorites") => void;
  onSelectPlaylist: (id: string) => void;
  onCreatePlaylist: (title: string) => void;
  onDeletePlaylist: (id: string) => void;
  onSelectHistory: () => void;
  onLogout: () => void;
}

export function Sidebar({
  onOpenImport,
  onSelectPlaylist,
  onCreatePlaylist,
  onDeletePlaylist,
  onSelectHistory,
  onLogout,
}: SidebarProps) {
  const account = useAuthStore((s) => s.account);
  const setLoginModalOpen = useAuthStore((s) => s.setLoginModalOpen);

  const playlists = useLibraryStore((s) => s.playlists);
  const selectedPlaylistId = useLibraryStore((s) => s.selectedPlaylistId);
  const viewMode = useLibraryStore((s) => s.viewMode);
  const setThemeStudioOpen = useThemeStore((s) => s.setThemeStudioOpen);

  const [addingPlaylist, setAddingPlaylist] = useState(false);
  const [newPlaylistName, setNewPlaylistName] = useState("");
  const avatarSrc = account ? sonoraCoverUrl(account.face_hash, 256) : null;

  const defaultLibrary = playlists.find((p) => p.is_default || p.id === "default_library") ?? null;
  const customLibraries = playlists.filter((p) => !(p.is_default || p.id === "default_library"));

  return (
    <aside className="glass-sidebar flex h-full w-[244px] shrink-0 flex-col rounded-2xl p-3">
      {/* Brand header */}
      <div className="mb-4 flex items-center gap-2.5 px-2 pt-1">
        <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-gradient-to-br from-indigo-400 to-sky-500 shadow-lg shadow-indigo-500/25">
          <Disc3 size={18} strokeWidth={1.75} className="text-white" />
        </div>
        <div>
          <div className="text-sm font-semibold tracking-tight text-white">Sonora</div>
          <div className="text-[10px] tracking-wide text-white/45 uppercase">Audio Player</div>
        </div>
      </div>

      {/* Primary import button */}
      <button
        type="button"
        onClick={() => onOpenImport("favorites")}
        className="mb-3 flex w-full items-center justify-center gap-2 rounded-xl border border-indigo-400/35 bg-indigo-500/20 py-2 text-xs font-medium text-indigo-100 transition hover:bg-indigo-500/32"
      >
        <FolderDown size={14} strokeWidth={1.75} />
        引入音乐 / 收藏夹
      </button>

      {/* History shortcut */}
      <button
        type="button"
        onClick={onSelectHistory}
        className={`mb-1.5 flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2 text-left text-[13px] transition ${
          viewMode === "history"
            ? "bg-white/14 font-medium text-white shadow-sm"
            : "text-white/70 hover:bg-white/[0.07] hover:text-white"
        }`}
      >
        <Clock size={15} strokeWidth={1.75} className={viewMode === "history" ? "text-indigo-300" : "text-white/45"} />
        <span>最近播放</span>
      </button>

      {/* Pinned default master library */}
      {defaultLibrary && (
        <button
          type="button"
          onClick={() => onSelectPlaylist(defaultLibrary.id)}
          className={`mb-4 flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2 text-left text-[13px] transition ${
            viewMode === "playlist" && selectedPlaylistId === defaultLibrary.id
              ? "bg-white/14 font-medium text-white shadow-sm"
              : "text-white/78 hover:bg-white/[0.07] hover:text-white"
          }`}
        >
          <Library
            size={15}
            strokeWidth={1.75}
            className={
              viewMode === "playlist" && selectedPlaylistId === defaultLibrary.id
                ? "shrink-0 text-indigo-300"
                : "shrink-0 text-sky-300/80"
            }
          />
          <span className="flex-1 truncate">{defaultLibrary.title}</span>
          <span className="tabular-nums text-[10px] text-white/45">{defaultLibrary.item_count}</span>
        </button>
      )}

      {/* Custom sub-libraries */}
      <div className="flex min-h-0 flex-1 flex-col">
        <div className="mb-1.5 flex items-center justify-between px-2">
          <span className="text-[10px] font-semibold tracking-wider text-white/40 uppercase">
            自定义曲库
          </span>
          <button
            type="button"
            onClick={() => setAddingPlaylist((v) => !v)}
            className="rounded p-0.5 text-white/45 transition hover:bg-white/10 hover:text-white"
            title="新建自定义曲库"
          >
            <Plus size={13} />
          </button>
        </div>

        {addingPlaylist && (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (!newPlaylistName.trim()) return;
              onCreatePlaylist(newPlaylistName.trim());
              setNewPlaylistName("");
              setAddingPlaylist(false);
            }}
            className="mb-2 px-1"
          >
            <input
              autoFocus
              value={newPlaylistName}
              onChange={(e) => setNewPlaylistName(e.target.value)}
              onBlur={() => setAddingPlaylist(false)}
              placeholder="输入曲库名称回车…"
              className="w-full rounded-lg border border-indigo-400/40 bg-white/[0.07] px-2.5 py-1.5 text-xs text-white outline-none"
            />
          </form>
        )}

        <div className="flex-1 space-y-0.5 overflow-y-auto pr-1">
          {customLibraries.length === 0 ? (
            <div className="rounded-xl border border-dashed border-white/10 p-3.5 text-center">
              <ListMusic size={18} strokeWidth={1.5} className="mx-auto text-white/30" />
              <p className="mt-1.5 text-[11px] leading-relaxed text-white/45">
                可在自建曲库基础上点击右上角 + 创建不同分类的曲库
              </p>
            </div>
          ) : (
            customLibraries.map((pl) => {
              const active = viewMode === "playlist" && selectedPlaylistId === pl.id;
              return (
                <div key={pl.id} className="group flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => onSelectPlaylist(pl.id)}
                    className={`flex min-w-0 flex-1 items-center gap-2 rounded-xl px-2.5 py-2 text-left text-[12.5px] transition ${
                      active ? "bg-white/14 font-medium text-white shadow-sm" : "text-white/70 hover:bg-white/[0.07] hover:text-white"
                    }`}
                  >
                    <ListMusic
                      size={14}
                      strokeWidth={1.75}
                      className={active ? "shrink-0 text-indigo-300" : "shrink-0 text-white/45"}
                    />
                    <span className="flex-1 truncate">{pl.title}</span>
                    <span className="tabular-nums text-[10px] text-white/35">{pl.item_count}</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => onDeletePlaylist(pl.id)}
                    className="hidden rounded p-1 text-white/35 hover:bg-white/10 hover:text-rose-300 group-hover:inline-flex"
                    title="删除曲库"
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              );
            })
          )}
        </div>
      </div>

      {/* Theme Studio trigger */}
      <button
        type="button"
        onClick={() => setThemeStudioOpen(true)}
        className="mt-2 flex w-full items-center gap-2 rounded-xl border border-white/[0.08] bg-white/[0.03] px-2.5 py-2 text-left text-xs text-white/75 transition hover:bg-white/10 hover:text-white"
      >
        <Palette size={14} strokeWidth={1.75} style={{ color: "var(--accent)" }} />
        <span className="flex-1 truncate">主题工坊 & 插件</span>
      </button>

      {/* Account footer */}
      <div className="mt-2.5 border-t border-white/10 pt-2.5">
        {account ? (
          <div className="flex items-center gap-2.5 rounded-xl bg-white/[0.04] px-2 py-2">
            <div className="flex h-8 w-8 shrink-0 items-center justify-center overflow-hidden rounded-full bg-indigo-500/30 text-xs font-semibold text-white">
              {avatarSrc ? (
                <img src={avatarSrc} alt="" className="h-full w-full object-cover" />
              ) : (
                account.uname.slice(0, 1).toUpperCase()
              )}
            </div>
            <div className="min-w-0 flex-1">
              <div className="truncate text-xs font-medium text-white">{account.uname}</div>
              <div className="mt-0.5 flex items-center gap-1 text-[10px]">
                {account.vip.status === 1 ? (
                  <span className="inline-flex items-center gap-0.5 rounded-full bg-amber-400/20 px-1.5 text-amber-200">
                    <Sparkles size={9} strokeWidth={2} />
                    {account.vip.label || "大会员"}
                  </span>
                ) : (
                  <span className="text-white/40">普通账号</span>
                )}
              </div>
            </div>
            <button
              type="button"
              onClick={onLogout}
              className="rounded-lg p-1.5 text-white/45 transition hover:bg-white/10 hover:text-rose-300"
              title="退出登录并清除钥匙串"
            >
              <LogOut size={14} strokeWidth={1.75} />
            </button>
          </div>
        ) : (
          <button
            type="button"
            onClick={() => setLoginModalOpen(true)}
            className="flex w-full items-center justify-center gap-2 rounded-xl bg-gradient-to-r from-indigo-500/80 to-sky-500/80 py-2.5 text-xs font-semibold text-white shadow-lg shadow-indigo-500/20 transition hover:brightness-110"
          >
            <LogIn size={14} strokeWidth={1.75} />
            扫码登录哔哩哔哩
          </button>
        )}
      </div>
    </aside>
  );
}
