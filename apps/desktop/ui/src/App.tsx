import { useEffect, useMemo, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  CheckSquare,
  Command,
  FolderHeart,
  Link2,
  ListPlus,
  Minus,
  Play,
  Plus,
  Search,
  Square,
  Trash2,
  X,
} from "lucide-react";
import {
  ipcAuthGetAccount,
  ipcAuthLogout,
  ipcFavDealTrack,
  ipcFavListFolders,
  ipcPing,
  ipcPlayHistoryList,
  ipcPlayerGetQueue,
  ipcPlayerGetSnapshot,
  ipcPlayerPlayQueue,
  ipcPlayerPlayTrack,
  ipcPlayerTogglePause,
  ipcPlaylistAddItems,
  ipcPlaylistCreate,
  ipcPlaylistDelete,
  ipcPlaylistGetItems,
  ipcPlaylistList,
  ipcPlaylistRemoveItem,
  ipcResolveBiliInput,
  ipcSearchBili,
  ipcTrackClipListBvids,
  ipcUiSetVisibility,
  ipcVideoGetParts,
  isTauriEnv,
  startPlaybackTickStream,
  startSpectrumStream,
  startSyncEventStream,
  type LocalPlaylist,
  type Track,
  type TrackPart,
} from "./lib/ipc";
import { publishTick, subscribeLiveTick } from "./lib/liveBus";
import { useAuthStore } from "./store/authStore";
import { useLibraryStore } from "./store/libraryStore";
import { usePlayerStore } from "./store/playerStore";
import { useThemeStore } from "./store/themeStore";
import { useUiStore } from "./store/uiStore";
import { hydrateCachedTheme } from "./lib/themeRuntime";
import { AudioSettingsModal } from "./components/AudioSettingsModal";
import { ClipEditorModal } from "./components/ClipEditorModal";
import { CommandPalette } from "./components/CommandPalette";
import { ImportModal, type ImportModalTab } from "./components/ImportModal";
import { NowPlaying } from "./components/NowPlaying";
import { PlayerDock } from "./components/PlayerDock";
import { QrLoginModal } from "./components/QrLoginModal";
import { QueueDrawer } from "./components/QueueDrawer";
import { Sidebar } from "./components/Sidebar";
import { ThemeStudioModal } from "./components/ThemeStudioModal";
import { TrackTable, trackToPlayable } from "./components/TrackTable";

const DEFAULT_LIBRARY_ID = "default_library";

export function App() {
  const setAccount = useAuthStore((s) => s.setAccount);

  const folders = useLibraryStore((s) => s.folders);
  const playlists = useLibraryStore((s) => s.playlists);
  const history = useLibraryStore((s) => s.history);
  const selectedPlaylistId = useLibraryStore((s) => s.selectedPlaylistId);
  const playlistTracks = useLibraryStore((s) => s.playlistTracks);
  const searchResults = useLibraryStore((s) => s.searchResults);
  const searchQuery = useLibraryStore((s) => s.searchQuery);
  const viewMode = useLibraryStore((s) => s.viewMode);

  const setFolders = useLibraryStore((s) => s.setFolders);
  const setPlaylists = useLibraryStore((s) => s.setPlaylists);
  const setHistory = useLibraryStore((s) => s.setHistory);
  const setSelectedPlaylistId = useLibraryStore((s) => s.setSelectedPlaylistId);
  const setPlaylistTracks = useLibraryStore((s) => s.setPlaylistTracks);
  const setSearchResults = useLibraryStore((s) => s.setSearchResults);
  const setViewMode = useLibraryStore((s) => s.setViewMode);

  const currentTrack = usePlayerStore((s) => s.currentTrack);
  const playbackState = usePlayerStore((s) => s.state);
  const applySnapshot = usePlayerStore((s) => s.applySnapshot);
  const setOptimisticBuffering = usePlayerStore((s) => s.setOptimisticBuffering);
  const setQueue = usePlayerStore((s) => s.setQueue);
  const setPalette = usePlayerStore((s) => s.setPalette);
  const setCommandPaletteOpen = usePlayerStore((s) => s.setCommandPaletteOpen);
  const setNowPlayingOpen = usePlayerStore((s) => s.setNowPlayingOpen);
  const commandPaletteOpen = usePlayerStore((s) => s.commandPaletteOpen);
  const nowPlayingOpen = usePlayerStore((s) => s.nowPlayingOpen);
  const settingsOpen = usePlayerStore((s) => s.settingsOpen);
  const setSettingsOpen = usePlayerStore((s) => s.setSettingsOpen);
  const activeTheme = useThemeStore((s) => s.activeTheme);
  const themeStudioOpen = useThemeStore((s) => s.themeStudioOpen);
  const setThemeStudioOpen = useThemeStore((s) => s.setThemeStudioOpen);
  const setActiveTheme = useThemeStore((s) => s.setActiveTheme);
  const refreshThemes = useThemeStore((s) => s.refreshThemes);

  const engineStatus = useUiStore((s) => s.engineStatus);
  const errorToast = useUiStore((s) => s.errorToast);
  const setEngineStatus = useUiStore((s) => s.setEngineStatus);
  const setErrorToast = useUiStore((s) => s.setErrorToast);

  const [query, setQuery] = useState("");
  const [libraryFilter, setLibraryFilter] = useState("");
  const [expandedParts, setExpandedParts] = useState<Record<string, TrackPart[]>>({});
  const [favoritedIds, setFavoritedIds] = useState<Set<number>>(new Set());
  const [clippedBvids, setClippedBvids] = useState<Set<string>>(new Set());
  const [importOpen, setImportOpen] = useState(false);
  const [importTab, setImportTab] = useState<ImportModalTab>("favorites");
  const [clipTarget, setClipTarget] = useState<{ track: Track; cid: number } | null>(null);
  const [selectionMode, setSelectionMode] = useState(false);
  const [selectedPositions, setSelectedPositions] = useState<Set<number>>(new Set());
  const [pickerEntries, setPickerEntries] = useState<
    Array<{ bvid: string; cid: number; custom_title: string | null }> | null
  >(null);
  const [pickerNewName, setPickerNewName] = useState("");
  const [windowHidden, setWindowHidden] = useState<boolean>(() => document.hidden);

  const showToast = (msg: string) => {
    setErrorToast(msg);
    window.setTimeout(() => setErrorToast(null), 4200);
  };

  const showError = (err: unknown) => {
    const msg =
      typeof err === "object" && err !== null && "message" in err
        ? String((err as { message: string }).message)
        : String(err);
    showToast(msg);
  };

  const openImport = (tab: ImportModalTab) => {
    setImportTab(tab);
    setImportOpen(true);
  };

  const refreshLocalLibrary = async () => {
    const [acc, localPlaylists, snap, q, clips] = await Promise.all([
      ipcAuthGetAccount(),
      ipcPlaylistList(),
      ipcPlayerGetSnapshot(),
      ipcPlayerGetQueue(),
      ipcTrackClipListBvids(),
    ]);
    setAccount(acc);
    setPlaylists(localPlaylists);
    setClippedBvids(new Set(clips));
    setViewMode("playlist");
    if (snap) applySnapshot(snap);
    if (q) setQueue(q);

    if (localPlaylists.length > 0 && !selectedPlaylistId) {
      const def =
        localPlaylists.find((p) => p.is_default || p.id === DEFAULT_LIBRARY_ID) ??
        localPlaylists[0];
      setSelectedPlaylistId(def.id);
      const items = await ipcPlaylistGetItems(def.id);
      setPlaylistTracks(items);
    }
  };

  useEffect(() => {
    const cached = hydrateCachedTheme();
    setActiveTheme(cached);
    void refreshThemes();

    ipcPing()
      .then((res) => setEngineStatus(`${res.engine} v${res.version} (${res.status})`))
      .catch(() => setEngineStatus("引擎未响应"));

    void refreshLocalLibrary();
    void ipcUiSetVisibility(!document.hidden);

    let stopTick: (() => void) | undefined;
    let stopSpec: (() => void) | undefined;
    let stopSync: (() => void) | undefined;

    let lastTickTs = Date.now();
    let lastReconcileTs = 0;

    const stateToCode = (st: string) =>
      st === "buffering" ? 1 : st === "playing" ? 2 : st === "paused" ? 3 : st === "error" ? 4 : 0;

    const stopLiveWatch = subscribeLiveTick((frame) => {
      lastTickTs = Date.now();
      // If binary tick already reports Playing (2) while store is still stuck on Buffering, reconcile immediately.
      if (frame.state === 2 && usePlayerStore.getState().state === "buffering") {
        const now = Date.now();
        if (now - lastReconcileTs > 500) {
          lastReconcileTs = now;
          void ipcPlayerGetSnapshot().then((snap) => {
            if (snap) applySnapshot(snap);
          });
        }
      }
    });

    const watchdogTimer = window.setInterval(() => {
      if (document.hidden) return;
      const curState = usePlayerStore.getState().state;
      if (curState !== "playing" && curState !== "buffering") return;
      if (Date.now() - lastTickTs > 1500) {
        void ipcPlayerGetSnapshot().then((snap) => {
          if (!snap) return;
          applySnapshot(snap);
          publishTick(snap.position_ms, snap.buffered_ms, stateToCode(snap.state));
        });
      }
    }, 1000);

    startPlaybackTickStream().then((fn) => {
      stopTick = fn;
    });
    startSpectrumStream().then((fn) => {
      stopSpec = fn;
    });
    startSyncEventStream((evt) => {
      if (evt.kind === "playback_changed") {
        applySnapshot(evt.snapshot);
      } else if (evt.kind === "queue_changed") {
        setQueue(evt.queue);
      } else if (evt.kind === "theme_changed") {
        setActiveTheme(evt.theme);
      } else if (evt.kind === "quality_fallback") {
        showToast(`当前曲目无 FLAC，已回退至 ${evt.codec_label}`);
      } else if (evt.kind === "cookie_refresh_needed") {
        showToast("B 站登录凭证即将过期，建议重新扫码登录");
      } else if (evt.kind === "notice") {
        showToast(evt.message);
      } else if (evt.kind === "folders_synced") {
        void ipcFavListFolders().then(setFolders);
      }
    }).then((fn) => {
      stopSync = fn;
    });

    const syncOnRestore = () => {
      lastTickTs = Date.now();
      void ipcUiSetVisibility(true);
      void Promise.all([ipcPlayerGetSnapshot(), ipcPlayerGetQueue()]).then(([snap, q]) => {
        if (snap) {
          applySnapshot(snap);
          publishTick(snap.position_ms, snap.buffered_ms, stateToCode(snap.state));
        }
        if (q) setQueue(q);
      });
    };

    const onVisibility = () => {
      const hidden = document.hidden;
      setWindowHidden(hidden);
      if (hidden) {
        void ipcUiSetVisibility(false);
      } else {
        syncOnRestore();
      }
    };
    const onFocus = () => {
      if (!document.hidden) {
        syncOnRestore();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", onFocus);

    return () => {
      stopLiveWatch();
      window.clearInterval(watchdogTimer);
      stopTick?.();
      stopSpec?.();
      stopSync?.();
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", onFocus);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const inInput = target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName);

      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCommandPaletteOpen(!commandPaletteOpen);
        return;
      }
      if (e.key === "Escape") {
        if (inInput) return;
        if (clipTarget) setClipTarget(null);
        else if (pickerEntries) setPickerEntries(null);
        else if (importOpen) setImportOpen(false);
        else if (themeStudioOpen) setThemeStudioOpen(false);
        else if (commandPaletteOpen) setCommandPaletteOpen(false);
        else if (settingsOpen) setSettingsOpen(false);
        else if (nowPlayingOpen) setNowPlayingOpen(false);
        return;
      }
      if (e.key === " " && !inInput) {
        e.preventDefault();
        void ipcPlayerTogglePause();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [clipTarget, pickerEntries, themeStudioOpen, commandPaletteOpen, importOpen, nowPlayingOpen, settingsOpen, setThemeStudioOpen, setCommandPaletteOpen, setNowPlayingOpen, setSettingsOpen]);

  const resolveAndPlayTrack = async (track: Track, part?: TrackPart, explicitCid?: number) => {
    try {
      setPalette(track.palette);
      const optimistic = trackToPlayable(track, part);
      if (explicitCid && explicitCid > 0) optimistic.cid = explicitCid;
      setOptimisticBuffering(optimistic);
      publishTick(0, 0, 1);

      let chosenCid = part?.cid ?? explicitCid ?? 0;
      let resolvedTrack = track;
      if (chosenCid <= 0) {
        const view = await ipcVideoGetParts(track.bvid);
        resolvedTrack = view.track;
        if (resolvedTrack.palette) setPalette(resolvedTrack.palette);
        chosenCid = view.parts[0]?.cid ?? 0;
      }
      if (chosenCid <= 0) {
        throw new Error("未找到可播放分 P");
      }
      const playable = trackToPlayable(resolvedTrack, part);
      playable.cid = chosenCid;
      await ipcPlayerPlayTrack(playable, 0);
    } catch (err) {
      showError(err);
    }
  };

  const buildQueueWithExpandedMultiP = (
    list: Track[],
    targetIndex: number,
    targetParts: TrackPart[],
    selectedPartCid?: number,
    cids?: number[],
  ) => {
    const playables: ReturnType<typeof trackToPlayable>[] = [];
    let startIdx = 0;
    let recordedStart = false;
    list.forEach((t, i) => {
      if (t.is_invalid) return;
      if (i === targetIndex && targetParts.length > 0) {
        const firstPartStart = playables.length;
        targetParts.forEach((part) => {
          if (selectedPartCid && selectedPartCid > 0 && part.cid === selectedPartCid) {
            startIdx = playables.length;
            recordedStart = true;
          }
          playables.push(trackToPlayable(t, part));
        });
        if (!recordedStart) {
          startIdx = firstPartStart;
          recordedStart = true;
        }
        return;
      }
      const p = trackToPlayable(t);
      p.cid = cids?.[i] ?? 0;
      if (i === targetIndex && !recordedStart) {
        startIdx = playables.length;
        recordedStart = true;
      }
      playables.push(p);
    });
    return { playables, startIdx };
  };

  const handlePlayPart = async (track: Track, part: TrackPart) => {
    setPalette(track.palette);
    setOptimisticBuffering(trackToPlayable(track, part));
    publishTick(0, 0, 1);
    try {
      let parts = expandedParts[track.bvid];
      if (!parts || parts.length === 0) {
        const view = await ipcVideoGetParts(track.bvid);
        parts = view.parts;
        setExpandedParts((prev) => ({ ...prev, [track.bvid]: parts }));
      }
      const trackIdx = displayedTracks.findIndex((t) => t.bvid === track.bvid);
      if (trackIdx >= 0) {
        const { playables, startIdx } = buildQueueWithExpandedMultiP(
          displayedTracks,
          trackIdx,
          parts,
          part.cid,
          displayedCids,
        );
        await ipcPlayerPlayQueue(playables, startIdx);
      } else {
        const playables = parts.map((p) => trackToPlayable(track, p));
        const idx = Math.max(0, parts.findIndex((p) => p.cid === part.cid));
        await ipcPlayerPlayQueue(playables, idx);
      }
    } catch (err) {
      showError(err);
    }
  };

  const handlePlayFromList = async (list: Track[], index: number, cids?: number[]) => {
    const target = list[index];
    if (!target || target.is_invalid) return;
    setPalette(target.palette);

    const optimistic = trackToPlayable(target);
    optimistic.cid = cids?.[index] ?? 0;
    setOptimisticBuffering(optimistic);
    publishTick(0, 0, 1);

    try {
      if (target.page_count > 1) {
        let parts = expandedParts[target.bvid];
        if (!parts || parts.length === 0) {
          const view = await ipcVideoGetParts(target.bvid);
          parts = view.parts;
          setExpandedParts((prev) => ({ ...prev, [target.bvid]: parts }));
        }
        if (parts.length > 1) {
          const { playables, startIdx } = buildQueueWithExpandedMultiP(
            list,
            index,
            parts,
            cids?.[index],
            cids,
          );
          await ipcPlayerPlayQueue(playables, startIdx);
          return;
        }
      }

      // Start streaming immediately with zero blocking UI round-trip; Rust resolves `cid` from SQLite cache or API lazily.
      const playables: ReturnType<typeof trackToPlayable>[] = [];
      let startIdx = 0;
      list.forEach((t, i) => {
        if (t.is_invalid) return;
        const p = trackToPlayable(t);
        p.cid = cids?.[i] ?? 0;
        if (i === index) startIdx = playables.length;
        playables.push(p);
      });
      await ipcPlayerPlayQueue(playables, startIdx);
    } catch (err) {
      showError(err);
    }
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
      const view = await ipcVideoGetParts(track.bvid);
      setExpandedParts((prev) => ({ ...prev, [track.bvid]: view.parts }));
    } catch (err) {
      showError(err);
    }
  };

  const handleToggleFavorite = async (track: Track) => {
    const defaultFolder = folders.find((f) => f.kind === "created");
    if (!defaultFolder) {
      showToast("点击「加入歌单」即可保存至你的音乐歌单");
      return;
    }
    const isFav = favoritedIds.has(track.aid);
    try {
      await ipcFavDealTrack(
        track.aid,
        isFav ? [] : [defaultFolder.media_id],
        isFav ? [defaultFolder.media_id] : [],
      );
      setFavoritedIds((prev) => {
        const next = new Set(prev);
        if (isFav) next.delete(track.aid);
        else next.add(track.aid);
        return next;
      });
    } catch (err) {
      showError(err);
    }
  };

  const handleAddToPlaylist = async (track: Track, part?: TrackPart) => {
    try {
      let cid = part?.cid ?? 0;
      if (cid <= 0 && viewMode === "playlist") {
        const hit = playlistTracks.find((pt) => pt.track.bvid === track.bvid);
        if (hit && hit.cid > 0) cid = hit.cid;
      }
      setPickerEntries([
        { bvid: track.bvid, cid, custom_title: part?.part_title ?? track.title },
      ]);
      setPickerNewName("");
    } catch (err) {
      showError(err);
    }
  };

  const handleConfirmAddToLibrary = async (targetId: string) => {
    if (!pickerEntries || pickerEntries.length === 0) return;
    try {
      await ipcPlaylistAddItems(targetId, pickerEntries);
      const updated = await ipcPlaylistList();
      setPlaylists(updated);
      if (selectedPlaylistId === targetId && viewMode === "playlist") {
        setPlaylistTracks(await ipcPlaylistGetItems(targetId));
      }
      const targetName = updated.find((p) => p.id === targetId)?.title ?? "曲库";
      showToast(`已将 ${pickerEntries.length} 首加入「${targetName}」`);
      setPickerEntries(null);
      setSelectionMode(false);
      setSelectedPositions(new Set());
    } catch (err) {
      showError(err);
    }
  };

  const handleCreateAndAddFromPicker = async (e: React.FormEvent) => {
    e.preventDefault();
    const name = pickerNewName.trim();
    if (!name || !pickerEntries || pickerEntries.length === 0) return;
    try {
      const created = await ipcPlaylistCreate(name, "");
      await ipcPlaylistAddItems(created.id, pickerEntries);
      const updated = await ipcPlaylistList();
      setPlaylists(updated);
      showToast(`已新建「${created.title}」并加入 ${pickerEntries.length} 首`);
      setPickerEntries(null);
      setPickerNewName("");
      setSelectionMode(false);
      setSelectedPositions(new Set());
    } catch (err) {
      showError(err);
    }
  };

  const handleBatchRemoveSelected = async () => {
    if (!selectedPlaylistId || selectedPositions.size === 0) return;
    const desc = Array.from(selectedPositions).sort((a, b) => b - a);
    try {
      for (const pos of desc) {
        await ipcPlaylistRemoveItem(selectedPlaylistId, pos);
      }
      const [items, pls] = await Promise.all([
        ipcPlaylistGetItems(selectedPlaylistId),
        ipcPlaylistList(),
      ]);
      setPlaylistTracks(items);
      setPlaylists(pls);
      setSelectedPositions(new Set());
      setSelectionMode(false);
      showToast(`已移出 ${desc.length} 首曲目`);
    } catch (err) {
      showError(err);
    }
  };

  const handleRemoveFromPlaylist = async (position: number) => {
    if (!selectedPlaylistId) return;
    const item = playlistTracks.find((i) => i.position === position) ?? playlistTracks[position];
    if (!item) return;
    try {
      await ipcPlaylistRemoveItem(selectedPlaylistId, item.position);
      const [items, pls] = await Promise.all([
        ipcPlaylistGetItems(selectedPlaylistId),
        ipcPlaylistList(),
      ]);
      setPlaylistTracks(items);
      setPlaylists(pls);
    } catch (err) {
      showError(err);
    }
  };

  const handleImported = async (playlist: LocalPlaylist) => {
    const [pls, items] = await Promise.all([
      ipcPlaylistList(),
      ipcPlaylistGetItems(playlist.id),
    ]);
    setPlaylists(pls);
    setSelectedPlaylistId(playlist.id);
    setPlaylistTracks(items);
    setLibraryFilter("");
    showToast(`已导入至「${playlist.title}」`);
  };

  const handleSelectPlaylist = async (id: string) => {
    setSelectedPlaylistId(id);
    setLibraryFilter("");
    setSelectionMode(false);
    setSelectedPositions(new Set());
    try {
      const items = await ipcPlaylistGetItems(id);
      setPlaylistTracks(items);
    } catch (err) {
      showError(err);
    }
  };

  const handleSelectHistory = async () => {
    setViewMode("history");
    const list = await ipcPlayHistoryList(60);
    setHistory(list);
  };

  const handleLogout = async () => {
    await ipcAuthLogout();
    setAccount(null);
    setFolders([]);
  };

  const handleSearchOrResolve = async (keywordInput: string) => {
    const trimmed = keywordInput.trim();
    if (!trimmed) return;
    setQuery(trimmed);
    try {
      if (/^(BV|av|https?:\/\/|b23\.tv)/i.test(trimmed)) {
        const resolved = await ipcResolveBiliInput(trimmed);
        if (resolved.kind === "bvid") {
          const { track, parts } = await ipcVideoGetParts(resolved.bvid);
          setSearchResults([track], trimmed);
          if (parts.length > 0) {
            await resolveAndPlayTrack(track, parts[0]);
          }
          return;
        }
      }
      const res = await ipcSearchBili(trimmed, 1);
      setSearchResults(res.items, trimmed);
    } catch (err) {
      showError(err);
    }
  };

  const activePlaylist = playlists.find((p) => p.id === selectedPlaylistId);
  const rawDisplayedTracks: Track[] = useMemo(
    () => (viewMode === "search" ? searchResults : playlistTracks.map((i) => i.track)),
    [viewMode, searchResults, playlistTracks],
  );
  const rawDisplayedCids = useMemo(
    () => (viewMode === "playlist" ? playlistTracks.map((i) => i.cid) : undefined),
    [viewMode, playlistTracks],
  );

  const filteredEntries = useMemo(() => {
    const kw = libraryFilter.trim().toLowerCase();
    return rawDisplayedTracks
      .map((track, idx) => ({
        track,
        cid: rawDisplayedCids?.[idx] ?? 0,
        position: viewMode === "playlist" ? playlistTracks[idx]?.position ?? idx : idx,
      }))
      .filter((entry) => {
        if (!kw) return true;
        return (
          entry.track.title.toLowerCase().includes(kw) ||
          entry.track.owner_name.toLowerCase().includes(kw)
        );
      });
  }, [rawDisplayedTracks, rawDisplayedCids, libraryFilter, viewMode, playlistTracks]);

  const displayedTracks = useMemo(
    () => filteredEntries.map((e) => e.track),
    [filteredEntries],
  );
  const displayedCids = useMemo(
    () => (viewMode === "playlist" ? filteredEntries.map((e) => e.cid) : undefined),
    [viewMode, filteredEntries],
  );

  const selectedIndices = useMemo(() => {
    const s = new Set<number>();
    filteredEntries.forEach((entry, idx) => {
      if (selectedPositions.has(entry.position)) s.add(idx);
    });
    return s;
  }, [filteredEntries, selectedPositions]);

  const heading =
    viewMode === "search"
      ? `搜索: ${searchQuery}`
      : viewMode === "history"
        ? "最近播放"
        : activePlaylist?.title ?? "自建曲库";

  const win = isTauriEnv() ? getCurrentWindow() : null;

  return (
    <div className="glass-shell flex h-screen w-screen flex-col">
      {/* Optional theme wallpaper / artistic gradient backdrop */}
      {activeTheme.wallpaper.kind !== "none" && activeTheme.wallpaper.value && (
        <div
          aria-hidden="true"
          className="pointer-events-none absolute inset-0 -z-10 transition-opacity duration-500"
          style={{
            opacity: activeTheme.wallpaper.opacity,
            filter:
              activeTheme.wallpaper.blur_px > 0
                ? `blur(${activeTheme.wallpaper.blur_px}px)`
                : undefined,
            transform: activeTheme.wallpaper.blur_px > 0 ? "scale(1.06)" : undefined,
            backgroundImage:
              activeTheme.wallpaper.kind === "image"
                ? `url("${activeTheme.wallpaper.value}")`
                : activeTheme.wallpaper.value,
            backgroundSize: "cover",
            backgroundPosition: "center",
          }}
        />
      )}

      {/* Custom frameless drag titlebar */}
      <header
        data-tauri-drag-region
        className="flex h-10 shrink-0 items-center justify-between border-b border-white/[0.06] px-4"
      >
        <div className="flex items-center gap-2 text-[11px] text-white/50">
          <span className="h-2 w-2 rounded-full bg-emerald-400/90 shadow-[0_0_8px_rgba(52,211,153,0.7)]" />
          <span className="tabular-nums">{engineStatus}</span>
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => setCommandPaletteOpen(true)}
            className="mr-3 hidden items-center gap-1.5 rounded-lg border border-white/10 bg-white/[0.04] px-2.5 py-1 text-[11px] text-white/55 transition hover:bg-white/10 hover:text-white sm:inline-flex"
          >
            <Command size={11} />
            <span>K</span>
            <span className="text-white/35">快速搜索 / BV 直达</span>
          </button>
          <button
            type="button"
            onClick={() => void win?.minimize()}
            className="flex h-7 w-8 items-center justify-center rounded-md text-white/60 transition hover:bg-white/10 hover:text-white"
            aria-label="最小化"
          >
            <Minus size={14} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => void win?.toggleMaximize()}
            className="flex h-7 w-8 items-center justify-center rounded-md text-white/60 transition hover:bg-white/10 hover:text-white"
            aria-label="最大化"
          >
            <Square size={11} strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => void win?.close()}
            className="flex h-7 w-8 items-center justify-center rounded-md text-white/60 transition hover:bg-rose-500/80 hover:text-white"
            aria-label="关闭"
          >
            <X size={14} strokeWidth={1.75} />
          </button>
        </div>
      </header>

      {/* Main workspace */}
      <div className="flex min-h-0 flex-1 gap-3 p-3 pb-2">
        <Sidebar
          onOpenImport={openImport}
          onSelectPlaylist={(id) => void handleSelectPlaylist(id)}
          onCreatePlaylist={(title) =>
            void ipcPlaylistCreate(title, "")
              .then(async (pl) => {
                setPlaylists(await ipcPlaylistList());
                setSelectedPlaylistId(pl.id);
                setPlaylistTracks([]);
              })
              .catch(showError)
          }
          onDeletePlaylist={(id) =>
            void ipcPlaylistDelete(id)
              .then(async () => {
                const pls = await ipcPlaylistList();
                setPlaylists(pls);
                if (selectedPlaylistId === id) {
                  setSelectedPlaylistId(pls[0]?.id ?? null);
                  setPlaylistTracks(pls[0] ? await ipcPlaylistGetItems(pls[0].id) : []);
                }
              })
              .catch(showError)
          }
          onSelectHistory={() => void handleSelectHistory()}
          onLogout={() => void handleLogout()}
        />

        <main className="flex min-w-0 flex-1 flex-col overflow-hidden rounded-2xl border border-white/[0.06] bg-white/[0.025] p-5">
          {/* Search / BV resolver bar */}
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void handleSearchOrResolve(query);
            }}
            className="mb-4 flex items-center gap-3"
          >
            <div className="relative flex-1">
              <Search
                size={15}
                strokeWidth={1.75}
                className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-white/40"
              />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="搜索 B 站音乐，或直接粘贴 BV 号 / 链接 / b23.tv…"
                className="w-full rounded-xl border border-white/10 bg-white/[0.05] py-2 pl-10 pr-4 text-sm text-white placeholder-white/35 outline-none transition focus:border-indigo-400/60 focus:bg-white/[0.08]"
              />
            </div>
            <button
              type="submit"
              className="rounded-xl border border-white/12 bg-white/[0.08] px-4 py-2 text-xs font-medium text-white/90 transition hover:bg-white/15"
            >
              搜索 / 直达
            </button>
          </form>

          <div className="mb-3 flex flex-wrap items-end justify-between gap-3">
            <div>
              <h1 className="text-xl font-semibold tracking-tight text-white">{heading}</h1>
              <p className="mt-0.5 text-xs text-white/45 tabular-nums">
                {viewMode === "history"
                  ? `${history.length} 条播放记录`
                  : libraryFilter.trim()
                    ? `筛选显示 ${displayedTracks.length} / ${rawDisplayedTracks.length} 首曲目`
                    : `${rawDisplayedTracks.length} 首曲目`}
              </p>
            </div>

            {viewMode !== "history" && rawDisplayedTracks.length > 0 && (
              <div className="flex flex-wrap items-center gap-2">
                <input
                  value={libraryFilter}
                  onChange={(e) => setLibraryFilter(e.target.value)}
                  placeholder="在当前曲库筛选…"
                  className="w-44 rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1.5 text-xs text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                />
                {viewMode === "playlist" && (
                  <button
                    type="button"
                    onClick={() => {
                      setSelectionMode((v) => !v);
                      setSelectedPositions(new Set());
                    }}
                    className={`inline-flex items-center gap-1 rounded-lg border px-2.5 py-1.5 text-xs transition ${
                      selectionMode
                        ? "border-sky-400/45 bg-sky-500/20 text-sky-100"
                        : "border-white/12 bg-white/[0.04] text-white/70 hover:bg-white/10"
                    }`}
                  >
                    <CheckSquare size={12} />
                    {selectionMode ? "退出整理" : "批量整理"}
                  </button>
                )}
              </div>
            )}
          </div>

          {selectionMode && viewMode === "playlist" && (
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-sky-400/25 bg-sky-500/10 px-3 py-2 text-xs text-sky-100">
              <div className="flex items-center gap-2 tabular-nums">
                <span>已选 {selectedPositions.size} 首</span>
                <button
                  type="button"
                  onClick={() => {
                    const next = new Set(selectedPositions);
                    filteredEntries.forEach((e) => next.add(e.position));
                    setSelectedPositions(next);
                  }}
                  className="rounded-md bg-white/10 px-2 py-0.5 text-[11px] hover:bg-white/20"
                >
                  全选当前
                </button>
                {selectedPositions.size > 0 && (
                  <button
                    type="button"
                    onClick={() => setSelectedPositions(new Set())}
                    className="rounded-md px-2 py-0.5 text-[11px] text-white/70 hover:bg-white/10"
                  >
                    清空
                  </button>
                )}
              </div>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  disabled={selectedPositions.size === 0}
                  onClick={() => {
                    const entries = playlistTracks
                      .filter((pt) => selectedPositions.has(pt.position))
                      .map((pt) => ({
                        bvid: pt.track.bvid,
                        cid: pt.cid,
                        custom_title: pt.custom_title ?? pt.track.title,
                      }));
                    setPickerEntries(entries);
                    setPickerNewName("");
                  }}
                  className="inline-flex items-center gap-1 rounded-lg bg-indigo-500/80 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-indigo-500 disabled:opacity-40"
                >
                  <ListPlus size={12} />
                  加入其他曲库…
                </button>
                <button
                  type="button"
                  disabled={selectedPositions.size === 0}
                  onClick={() => void handleBatchRemoveSelected()}
                  className="inline-flex items-center gap-1 rounded-lg border border-rose-400/35 bg-rose-500/20 px-2.5 py-1 text-[11px] text-rose-100 hover:bg-rose-500/30 disabled:opacity-40"
                >
                  <Trash2 size={12} />
                  移出当前曲库
                </button>
              </div>
            </div>
          )}

          {viewMode === "history" ? (
            <div className="min-h-0 flex-1 space-y-1.5 overflow-y-auto pr-1">
              {history.length === 0 ? (
                <div className="flex h-full flex-col items-center justify-center text-xs text-white/40">
                  暂无播放历史
                </div>
              ) : (
                history.map((h) => (
                  <button
                    key={h.id}
                    type="button"
                    onClick={() =>
                      void resolveAndPlayTrack(
                        {
                          bvid: h.bvid,
                          aid: 0,
                          title: h.title,
                          owner_mid: 0,
                          owner_name: h.owner_name,
                          cover_url: "",
                          cover_hash: h.cover_hash,
                          duration_sec: 0,
                          page_count: 1,
                          is_invalid: false,
                          palette: null,
                          updated_at: h.played_at,
                        },
                        undefined,
                        h.cid,
                      )
                    }
                    className="glass-card flex w-full items-center gap-3 rounded-xl px-3.5 py-2.5 text-left text-xs transition"
                  >
                    <Play size={12} className="shrink-0 text-indigo-300" />
                    <span className="flex-1 truncate font-medium text-white/90">{h.title}</span>
                    <span className="truncate text-[11px] text-white/45">{h.owner_name}</span>
                  </button>
                ))
              )}
            </div>
          ) : rawDisplayedTracks.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center px-4 text-center">
              <h2 className="text-base font-semibold text-white/88">歌单是空的，选择你喜欢的方式引入音乐</h2>
              <p className="mt-1.5 max-w-md text-xs leading-relaxed text-white/48">
                不会自动把你的全部 B 站视频收藏夹塞进播放器，只导入你挑选的音乐内容。
              </p>
              <div className="mt-6 grid w-full max-w-xl grid-cols-1 gap-3 sm:grid-cols-2">
                <button
                  type="button"
                  onClick={() => openImport("manual")}
                  className="glass-card flex flex-col items-start gap-2 rounded-2xl p-5 text-left transition hover:border-indigo-400/45"
                >
                  <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-sky-500/20 text-sky-300">
                    <Link2 size={18} />
                  </div>
                  <div className="text-sm font-semibold text-white">手动输入 BV / 链接 / 搜索</div>
                  <div className="text-[11px] leading-relaxed text-white/50">
                    批量粘贴 BV 号、链接或按关键词搜索，自由选分 P 加入歌单
                  </div>
                </button>
                <button
                  type="button"
                  onClick={() => openImport("favorites")}
                  className="glass-card flex flex-col items-start gap-2 rounded-2xl p-5 text-left transition hover:border-indigo-400/45"
                >
                  <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-indigo-500/20 text-indigo-300">
                    <FolderHeart size={18} />
                  </div>
                  <div className="text-sm font-semibold text-white">从 B 站收藏夹挑选导入</div>
                  <div className="text-[11px] leading-relaxed text-white/50">
                    自选某个收藏夹，预览并一键移除不想要的视频后再确认导入
                  </div>
                </button>
              </div>
            </div>
          ) : windowHidden ? (
            <div className="flex-1" />
          ) : (
            <TrackTable
              tracks={displayedTracks}
              currentBvid={currentTrack?.bvid ?? null}
              currentCid={currentTrack?.cid ?? null}
              currentPartTitle={currentTrack?.part_title ?? null}
              playbackState={playbackState}
              favoritedIds={favoritedIds}
              expandedParts={expandedParts}
              clippedBvids={clippedBvids}
              selectionMode={selectionMode && viewMode === "playlist"}
              selectedIndices={selectedIndices}
              onToggleSelect={(idx) => {
                const pos = filteredEntries[idx]?.position;
                if (pos === undefined) return;
                setSelectedPositions((prev) => {
                  const next = new Set(prev);
                  if (next.has(pos)) next.delete(pos);
                  else next.add(pos);
                  return next;
                });
              }}
              onPlayTrack={(_, i) => void handlePlayFromList(displayedTracks, i, displayedCids)}
              onPlayPart={(t, p) => void handlePlayPart(t, p)}
              onToggleExpand={(t) => void handleToggleExpand(t)}
              onToggleFavorite={(t) => void handleToggleFavorite(t)}
              onFindAlternative={(t) => void handleSearchOrResolve(t.title)}
              onAddPartToPlaylist={(t, p) => void handleAddToPlaylist(t, p)}
              onEditClip={(t, explicitCid) => {
                const cid =
                  explicitCid ??
                  (viewMode === "playlist"
                    ? playlistTracks.find((pt) => pt.track.bvid === t.bvid)?.cid ?? 0
                    : 0);
                setClipTarget({ track: t, cid });
              }}
              onRemoveItem={
                viewMode === "playlist"
                  ? (i) => {
                      const pos = filteredEntries[i]?.position;
                      if (pos !== undefined) void handleRemoveFromPlaylist(pos);
                    }
                  : undefined
              }
            />
          )}
        </main>
      </div>

      {/* Bottom floating capsule */}
      <div className="px-4">
        <PlayerDock
          onOpenClipEditor={() => {
            if (!currentTrack) return;
            setClipTarget({
              track: {
                bvid: currentTrack.bvid,
                aid: currentTrack.aid,
                title: currentTrack.title,
                owner_mid: 0,
                owner_name: currentTrack.owner_name,
                cover_url: currentTrack.cover_url,
                cover_hash: currentTrack.cover_hash,
                duration_sec: currentTrack.duration_sec,
                page_count: 1,
                is_invalid: false,
                palette: null,
                updated_at: 0,
              },
              cid: currentTrack.cid,
            });
          }}
        />
      </div>

      {/* Toast (above modals) */}
      {errorToast && (
        <div className="glass-dock fixed right-5 top-14 z-[70] max-w-sm rounded-xl border-white/20 px-4 py-2.5 text-xs text-white/95 shadow-2xl">
          {errorToast}
        </div>
      )}

      {/* Library picker popover modal */}
      {pickerEntries && (
        <div
          className="fixed inset-0 z-[60] flex items-center justify-center bg-black/55 backdrop-blur-sm"
          onClick={() => setPickerEntries(null)}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            className="glass-dock w-full max-w-sm rounded-2xl p-5"
            style={{ background: "var(--surface-modal)" }}
          >
            <div className="mb-3 flex items-center justify-between">
              <div className="text-sm font-semibold text-white">
                将 {pickerEntries.length} 首加入曲库
              </div>
              <button
                type="button"
                onClick={() => setPickerEntries(null)}
                className="rounded-full p-1 text-white/50 hover:bg-white/10 hover:text-white"
              >
                <X size={15} />
              </button>
            </div>
            <div className="max-h-56 space-y-1 overflow-y-auto pr-1">
              {playlists.map((pl) => (
                <button
                  key={pl.id}
                  type="button"
                  onClick={() => void handleConfirmAddToLibrary(pl.id)}
                  className="flex w-full items-center justify-between rounded-xl border border-white/[0.06] bg-white/[0.04] px-3 py-2 text-left text-xs text-white/90 transition hover:bg-indigo-500/25"
                >
                  <span className="truncate">
                    {pl.title}
                    {(pl.is_default || pl.id === DEFAULT_LIBRARY_ID) && (
                      <span className="ml-1.5 rounded bg-sky-500/20 px-1 py-0.5 text-[9px] text-sky-200">
                        默认
                      </span>
                    )}
                  </span>
                  <span className="tabular-nums text-[10px] text-white/40">{pl.item_count}</span>
                </button>
              ))}
            </div>
            <form onSubmit={(e) => void handleCreateAndAddFromPicker(e)} className="mt-3 flex gap-2 border-t border-white/10 pt-3">
              <input
                value={pickerNewName}
                onChange={(e) => setPickerNewName(e.target.value)}
                placeholder="新建曲库并加入…"
                className="flex-1 rounded-lg border border-white/12 bg-white/[0.06] px-2.5 py-1.5 text-xs text-white outline-none focus:border-indigo-400"
              />
              <button
                type="submit"
                disabled={!pickerNewName.trim()}
                className="inline-flex items-center gap-1 rounded-lg bg-indigo-500/85 px-3 py-1.5 text-xs font-medium text-white hover:bg-indigo-500 disabled:opacity-40"
              >
                <Plus size={12} />
                新建
              </button>
            </form>
          </div>
        </div>
      )}

      {/* Overlays & Modals */}
      <QueueDrawer />
      <NowPlaying />
      <CommandPalette onPlayTrack={(t) => void resolveAndPlayTrack(t)} />
      <AudioSettingsModal />
      <ThemeStudioModal onNotice={showToast} onError={showError} />
      <ClipEditorModal
        open={Boolean(clipTarget)}
        track={clipTarget?.track ?? null}
        cid={clipTarget?.cid ?? 0}
        onClose={() => setClipTarget(null)}
        onSaved={(bvid, hasClip) => {
          setClippedBvids((prev) => {
            const next = new Set(prev);
            if (hasClip) next.add(bvid);
            else next.delete(bvid);
            return next;
          });
          showToast(hasClip ? "已保存时间码截取，下次播放将自动生效" : "已恢复完整视频播放");
        }}
        onError={showError}
      />
      <ImportModal
        open={importOpen}
        initialTab={importTab}
        playlists={playlists}
        onClose={() => setImportOpen(false)}
        onImported={(pl) => void handleImported(pl)}
        onError={showError}
      />
      <QrLoginModal
        onSuccess={() => {
          showToast("登录成功！点击左侧「引入音乐 / 收藏夹」即可挑选导入");
          void refreshLocalLibrary();
        }}
      />
    </div>
  );
}

export default App;
