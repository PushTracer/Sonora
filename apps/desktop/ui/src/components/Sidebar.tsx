import { dragType } from "../lib/selection";
import { useState } from "react";
import {
  AlertTriangle,
  Clock,
  Disc3,
  FolderDown,
  Library,
  ListMusic,
  Loader2,
  LogIn,
  LogOut,
  Palette,
  Pencil,
  Plus,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
  Wand2,
  WifiOff,
} from "lucide-react";
import { sonoraCoverUrl, type SmartPlaylist } from "../lib/ipc";
import { useAuthStore } from "../store/authStore";
import { useLibraryStore } from "../store/libraryStore";
import { useThemeStore } from "../store/themeStore";

interface SidebarProps {
  onDropTracks: (id: string) => void;
  onOpenImport: (tab: "manual" | "favorites") => void;
  onSelectPlaylist: (id: string) => void;
  onCreatePlaylist: (title: string) => void;
  onDeletePlaylist: (id: string) => void;
  onSelectSmartPlaylist: (id: string) => void;
  onCreateSmartPlaylist: () => void;
  onEditSmartPlaylist: (sp: SmartPlaylist) => void;
  onDeleteSmartPlaylist: (id: string) => void;
  onSelectHistory: () => void;
  onVerifySession: () => void;
  onLogout: () => void;
}

export function Sidebar({
  onDropTracks,
  onOpenImport,
  onSelectPlaylist,
  onCreatePlaylist,
  onDeletePlaylist,
  onSelectSmartPlaylist,
  onCreateSmartPlaylist,
  onEditSmartPlaylist,
  onDeleteSmartPlaylist,
  onSelectHistory,
  onVerifySession,
  onLogout,
}: SidebarProps) {
  const session = useAuthStore((s) => s.session);
  const account = useAuthStore((s) => s.account);
  const verifying = useAuthStore((s) => s.verifying);
  const setLoginModalOpen = useAuthStore((s) => s.setLoginModalOpen);

  const playlists = useLibraryStore((s) => s.playlists);
  const smartPlaylists = useLibraryStore((s) => s.smartPlaylists);
  const selectedPlaylistId = useLibraryStore((s) => s.selectedPlaylistId);
  const selectedSmartPlaylistId = useLibraryStore((s) => s.selectedSmartPlaylistId);
  const viewMode = useLibraryStore((s) => s.viewMode);
  const setThemeStudioOpen = useThemeStore((s) => s.setThemeStudioOpen);

  const [addingPlaylist, setAddingPlaylist] = useState(false);
  const [newPlaylistName, setNewPlaylistName] = useState("");
  const avatarSrc = account ? sonoraCoverUrl(account.face_hash, 256) : null;

  const dropProps = (id: string) => ({
    onDragOver(e: React.DragEvent) {
      if (!e.dataTransfer.types.includes(dragType)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
      e.currentTarget.classList.add("ring-2","ring-sky-300");
    },
    onDragLeave(e: React.DragEvent) { e.currentTarget.classList.remove("ring-2","ring-sky-300"); },
    onDrop(e: React.DragEvent) {
      e.preventDefault();
      e.currentTarget.classList.remove("ring-2","ring-sky-300");
      if (e.dataTransfer.types.includes(dragType)) onDropTracks(id);
    },
  });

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
          {...dropProps(defaultLibrary.id)} onClick={() => onSelectPlaylist(defaultLibrary.id)}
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
                    {...dropProps(pl.id)} onClick={() => onSelectPlaylist(pl.id)}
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

          {/* Smart playlists section (L07) */}
          <div className="mt-4 pt-2">
            <div className="mb-1.5 flex items-center justify-between px-2">
              <span className="text-[10px] font-semibold tracking-wider text-white/40 uppercase">
                智能歌单
              </span>
              <button
                type="button"
                onClick={onCreateSmartPlaylist}
                className="rounded p-0.5 text-white/45 transition hover:bg-white/10 hover:text-white"
                title="新建智能歌单"
              >
                <Plus size={13} />
              </button>
            </div>
            {smartPlaylists.length === 0 ? (
              <button
                type="button"
                onClick={onCreateSmartPlaylist}
                className="flex w-full items-center gap-2 rounded-xl border border-dashed border-white/10 px-2.5 py-2 text-left text-[11px] text-white/45 transition hover:border-indigo-400/35 hover:text-white/75"
              >
                <Wand2 size={13} className="shrink-0 text-indigo-300/80" />
                <span>按标签/播放次数自动建单…</span>
              </button>
            ) : (
              smartPlaylists.map((sp) => {
                const active = viewMode === "smart" && selectedSmartPlaylistId === sp.id;
                return (
                  <div key={sp.id} className="group flex items-center gap-0.5">
                    <button
                      type="button"
                      onClick={() => onSelectSmartPlaylist(sp.id)}
                      className={`flex min-w-0 flex-1 items-center gap-2 rounded-xl px-2.5 py-2 text-left text-[12.5px] transition ${
                        active
                          ? "bg-white/14 font-medium text-white shadow-sm"
                          : "text-white/70 hover:bg-white/[0.07] hover:text-white"
                      }`}
                    >
                      <Wand2
                        size={13}
                        strokeWidth={1.75}
                        className={active ? "shrink-0 text-indigo-300" : "shrink-0 text-sky-300/70"}
                      />
                      <span className="flex-1 truncate">{sp.title}</span>
                      <span className="tabular-nums text-[10px] text-white/35">
                        {sp.matched_count}
                      </span>
                    </button>
                    <button
                      type="button"
                      onClick={() => onEditSmartPlaylist(sp)}
                      className="hidden rounded p-1 text-white/35 hover:bg-white/10 hover:text-white group-hover:inline-flex"
                      title="编辑智能歌单规则"
                    >
                      <Pencil size={11} />
                    </button>
                    <button
                      type="button"
                      onClick={() => onDeleteSmartPlaylist(sp.id)}
                      className="hidden rounded p-1 text-white/35 hover:bg-white/10 hover:text-rose-300 group-hover:inline-flex"
                      title="删除智能歌单"
                    >
                      <Trash2 size={11} />
                    </button>
                  </div>
                );
              })
            )}
          </div>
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

      {/* Account lifecycle footer (L05) */}
      <div className="mt-2.5 border-t border-white/10 pt-2.5">
        {account && session.state !== "logged_out" ? (
          <div className="space-y-1.5 rounded-xl bg-white/[0.04] px-2 py-2">
            <div className="flex items-center gap-2.5">
              <div className="flex h-8 w-8 shrink-0 items-center justify-center overflow-hidden rounded-full bg-indigo-500/30 text-xs font-semibold text-white">
                {avatarSrc ? (
                  <img src={avatarSrc} alt="" className="h-full w-full object-cover" />
                ) : (
                  account.uname.slice(0, 1).toUpperCase()
                )}
              </div>
              <div className="min-w-0 flex-1">
                <div className="truncate text-xs font-medium text-white">{account.uname}</div>
                <div className="mt-0.5 flex flex-wrap items-center gap-1 text-[10px]">
                  {session.state === "verified" && (
                    <span
                      className="inline-flex items-center gap-0.5 rounded-full bg-emerald-400/18 px-1.5 text-emerald-200"
                      title="已在线验证登录态"
                    >
                      <ShieldCheck size={9} strokeWidth={2} />
                      已验证
                    </span>
                  )}
                  {session.state === "local_profile" && (
                    <span
                      className="inline-flex items-center gap-0.5 rounded-full bg-sky-400/20 px-1.5 text-sky-200"
                      title={session.status_message ?? "正在验证本地账号资料"}
                    >
                      <Loader2 size={9} className="animate-spin" />
                      本地资料
                    </span>
                  )}
                  {session.state === "offline" && (
                    <span
                      className="inline-flex items-center gap-0.5 rounded-full bg-amber-400/20 px-1.5 text-amber-200"
                      title={session.status_message ?? "离线保留本地资料"}
                    >
                      <WifiOff size={9} strokeWidth={2} />
                      离线
                    </span>
                  )}
                  {session.state === "expired" && (
                    <span
                      className="inline-flex items-center gap-0.5 rounded-full bg-rose-500/25 px-1.5 text-rose-200"
                      title={session.status_message ?? "登录已过期"}
                    >
                      <AlertTriangle size={9} strokeWidth={2} />
                      已过期
                    </span>
                  )}
                  {account.vip.status === 1 && session.state !== "expired" && (
                    <span className="inline-flex items-center gap-0.5 rounded-full bg-amber-400/20 px-1.5 text-amber-200">
                      <Sparkles size={9} strokeWidth={2} />
                      {account.vip.label || "大会员"}
                    </span>
                  )}
                </div>
              </div>
              <button
                type="button"
                onClick={onLogout}
                className="rounded-lg p-1.5 text-white/45 transition hover:bg-white/10 hover:text-rose-300"
                title="退出登录并清除钥匙串与远端收藏缓存"
              >
                <LogOut size={14} strokeWidth={1.75} />
              </button>
            </div>

            {session.state === "expired" && (
              <button
                type="button"
                onClick={() => setLoginModalOpen(true)}
                className="flex w-full items-center justify-center gap-1 rounded-lg bg-rose-500/25 px-2 py-1 text-[10.5px] font-medium text-rose-100 transition hover:bg-rose-500/35"
              >
                <LogIn size={11} />
                重新扫码登录
              </button>
            )}

            {session.state === "offline" && (
              <button
                type="button"
                disabled={verifying}
                onClick={onVerifySession}
                className="flex w-full items-center justify-center gap-1 rounded-lg bg-amber-400/18 px-2 py-1 text-[10.5px] font-medium text-amber-100 transition hover:bg-amber-400/28 disabled:opacity-50"
              >
                <RefreshCw size={10} className={verifying ? "animate-spin" : undefined} />
                {verifying ? "正在验证…" : "重试在线验证"}
              </button>
            )}

            {session.state === "verified" && session.needs_cookie_refresh && (
              <button
                type="button"
                onClick={() => setLoginModalOpen(true)}
                className="flex w-full items-center justify-center gap-1 rounded-lg border border-amber-400/35 bg-amber-500/18 px-2 py-1 text-[10.5px] font-medium text-amber-100 transition hover:bg-amber-500/28"
              >
                <AlertTriangle size={10} />
                凭证将过期 · 点击重新扫码
              </button>
            )}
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
