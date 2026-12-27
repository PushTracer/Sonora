import { useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AlertCircle,
  CheckSquare,
  ChevronLeft,
  ChevronRight,
  Cloud,
  CloudOff,
  Command,
  ExternalLink,
  FolderHeart,
  FolderSync,
  Link2,
  ListPlus,
  Loader2,
  Minus,
  Play,
  Plus,
  Search,
  Sparkles,
  Square,
  Tag,
  Trash2,
  Wrench,
  X,
} from "lucide-react";
import {
  ipcAuthGetSession,
  ipcAuthLogout,
  ipcAuthVerifySession,
  ipcFavGetFavoriteState,
  ipcFavListFolders,
  ipcFavSetSyncRemoteOnHeart,
  ipcFavToggleHeart,
  ipcPing,
  ipcPlayHistoryList,
  ipcPlayerGetDeviceStatus,
  ipcPlayerGetQueue,
  ipcPlayerGetSnapshot,
  ipcPlayerPlayNext,
  ipcPlayerPlayQueue,
  ipcPlayerPlayTrack,
  ipcPlayerTogglePause,
  ipcPlaylistAddItems,
  ipcPlaylistCreate,
  ipcPlaylistDelete,
  ipcPlaylistGetItems,
  ipcPlaylistList,
  ipcPlaylistRemoveItem,
  ipcPlaylistRemoveItemsBatch,
  ipcPlaylistRemoveItemsByIds,
  ipcPlaylistRestoreItems,
  ipcSmartPlaylistDelete,
  ipcSmartPlaylistGetItems,
  ipcSmartPlaylistList,
  ipcResolveBiliVideo,
  ipcSearchBili,
  ipcSearchCancel,
  ipcTrackClipListBvids,
  ipcUiSetVisibility,
  ipcUpdateGetStatus,
  ipcVideoGetParts,
  isBiliLinkOrId,
  isCancelledError,
  isTauriEnv,
  startPlaybackTickStream,
  startSpectrumStream,
  startSyncEventStream,
  type LocalPlaylist,
  type LocalPlaylistItem,
  type LocalPlaylistTrackView,
  type SmartPlaylist,
  type Track,
  type TrackPart,
} from "./lib/ipc";
import { publishTick, subscribeLiveTick } from "./lib/liveBus";
import { useAuthStore } from "./store/authStore";
import { useLibraryStore } from "./store/libraryStore";
import { usePlayerStore } from "./store/playerStore";
import { useThemeStore } from "./store/themeStore";
import { useUiStore } from "./store/uiStore";
import { useUpdateStore } from "./store/updateStore";
import { hydrateCachedTheme } from "./lib/themeRuntime";
import { AudioSettingsModal } from "./components/AudioSettingsModal";
import { ClipEditorModal } from "./components/ClipEditorModal";
import { CommandPalette } from "./components/CommandPalette";
import { ImportModal, type ImportModalTab } from "./components/ImportModal";
import {
  LibraryMaintenanceModal,
  type MaintenanceTab,
} from "./components/LibraryMaintenanceModal";
import { NowPlaying } from "./components/NowPlaying";
import { PlayerDock } from "./components/PlayerDock";
import { QrLoginModal } from "./components/QrLoginModal";
import { QueueDrawer } from "./components/QueueDrawer";
import { Sidebar } from "./components/Sidebar";
import { ThemeStudioModal } from "./components/ThemeStudioModal";
import { TrackTable, trackToPlayable } from "./components/TrackTable";
import { SmartPlaylistModal } from "./components/SmartPlaylistModal";
import { TrackMetadataModal } from "./components/TrackMetadataModal";

const DEFAULT_LIBRARY_ID = "default_library";

export function App() {
  const setSession = useAuthStore((s) => s.setSession);
  const setVerifying = useAuthStore((s) => s.setVerifying);

  const playlists = useLibraryStore((s) => s.playlists);
  const history = useLibraryStore((s) => s.history);
  const selectedPlaylistId = useLibraryStore((s) => s.selectedPlaylistId);
  const playlistTracks = useLibraryStore((s) => s.playlistTracks);
  const smartPlaylists = useLibraryStore((s) => s.smartPlaylists);
  const selectedSmartPlaylistId = useLibraryStore((s) => s.selectedSmartPlaylistId);
  const smartPlaylistTracks = useLibraryStore((s) => s.smartPlaylistTracks);
  const setSmartPlaylists = useLibraryStore((s) => s.setSmartPlaylists);
  const setSelectedSmartPlaylistId = useLibraryStore((s) => s.setSelectedSmartPlaylistId);
  const setSmartPlaylistTracks = useLibraryStore((s) => s.setSmartPlaylistTracks);
  const searchResults = useLibraryStore((s) => s.searchResults);
  const searchQuery = useLibraryStore((s) => s.searchQuery);
  const searchPage = useLibraryStore((s) => s.searchPage);
  const searchTotal = useLibraryStore((s) => s.searchTotal);
  const searchHasMore = useLibraryStore((s) => s.searchHasMore);
  const searchWarning = useLibraryStore((s) => s.searchWarning);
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
  const setDeviceStatus = usePlayerStore((s) => s.setDeviceStatus);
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

  const updateStatus = useUpdateStore((s) => s.status);
  const hydrateUpdate = useUpdateStore((s) => s.hydrate);
  const applyUpdateStatus = useUpdateStore((s) => s.applyStatus);
  const dismissUpdatePrompt = useUpdateStore((s) => s.dismissPrompt);
  const openReleasePage = useUpdateStore((s) => s.openReleasePage);

  const [query, setQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const searchSeqRef = useRef(0);
  const [libraryFilter, setLibraryFilter] = useState("");
  const [expandedParts, setExpandedParts] = useState<Record<string, TrackPart[]>>({});
  const [localFavoritedBvids, setLocalFavoritedBvids] = useState<Set<string>>(new Set());
  const [remoteFavoritedBvids, setRemoteFavoritedBvids] = useState<Set<string>>(new Set());
  const [remoteDefaultFolderTitle, setRemoteDefaultFolderTitle] = useState<string | null>(null);
  const [syncRemoteOnHeart, setSyncRemoteOnHeart] = useState(false);
  const [clippedBvids, setClippedBvids] = useState<Set<string>>(new Set());
  const [importOpen, setImportOpen] = useState(false);
  const [importTab, setImportTab] = useState<ImportModalTab>("favorites");
  const [maintenanceOpen, setMaintenanceOpen] = useState(false);
  const [smartEditor, setSmartEditor] = useState<SmartPlaylist | "new" | null>(null);
  const [metadataEditor, setMetadataEditor] = useState<
    { item: LocalPlaylistTrackView } | { ids: string[] } | null
  >(null);
  const [removedBatch, setRemovedBatch] = useState<LocalPlaylistItem[]>([]);
  const [changingBatch, setChangingBatch] = useState(false);
  const librarySeq = useRef(0);
  const [libraryStatus, setLibraryStatus] = useState<"loading" | "ready" | "failed">("loading");
  const smartListSeq = useRef(0);
  const smartItemsSeq = useRef(0);
  const [maintenanceTab, setMaintenanceTab] = useState<MaintenanceTab>("invalid");
  const [maintenanceReplaceTarget, setMaintenanceReplaceTarget] = useState<{
    bvid: string;
    cid: number;
    title: string;
  } | null>(null);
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

  const refreshFavoriteState = async () => {
    try {
      const favState = await ipcFavGetFavoriteState();
      setLocalFavoritedBvids(new Set(favState.local_bvids));
      setRemoteFavoritedBvids(new Set(favState.remote_bvids));
      setRemoteDefaultFolderTitle(favState.remote_default_folder?.title ?? null);
      setSyncRemoteOnHeart(favState.sync_remote_on_heart);
    } catch {
      // Ignore transient hydration error in browser preview
    }
  };

  const refreshSmartPlaylists = async () => {
    const seq = ++smartListSeq.current;
    const lists = await ipcSmartPlaylistList();
    if (seq === smartListSeq.current) setSmartPlaylists(lists);
  };

  const loadLocalTracks = async (id?: string) => {
    const seq = ++librarySeq.current;
    setLibraryStatus("loading");
    try {
      let target = id;
      if (!target) {
        const lists = await ipcPlaylistList();
        if (seq !== librarySeq.current) return;
        setPlaylists(lists);
        target = lists.find((p) => p.id === selectedPlaylistId)?.id ??
          lists.find((p) => p.is_default || p.id === DEFAULT_LIBRARY_ID)?.id ?? lists[0]?.id;
      }
      if (!target) throw new Error("找不到本地曲库");
      setSelectedPlaylistId(target);
      const items = await ipcPlaylistGetItems(target);
      if (seq !== librarySeq.current) return;
      setPlaylistTracks(items);
      setLibraryStatus("ready");
    } catch (err) {
      if (seq !== librarySeq.current) return;
      setLibraryStatus("failed");
      showError(err);
    }
  };

  const refreshLocalLibrary = () => {
    // Device, account and smart playlist failures must never hide local songs.
    void loadLocalTracks();
    void refreshSmartPlaylists().catch(showError);
    void ipcAuthGetSession().then(setSession).catch(showError);
    void ipcFavListFolders().then(setFolders).catch(showError);
    void ipcTrackClipListBvids().then((clips) => setClippedBvids(new Set(clips))).catch(showError);
    void refreshFavoriteState();
    void ipcPlayerGetQueue().then((q) => { if (q) setQueue(q); }).catch(showError);
    void ipcPlayerGetDeviceStatus().then((status) => { if (status) setDeviceStatus(status); }).catch(showError);
    void ipcPlayerGetSnapshot().then((snap) => {
      if (snap) {
        applySnapshot(snap);
        const code =
          snap.state === "buffering"
            ? 1
            : snap.state === "playing"
              ? 2
              : snap.state === "paused"
                ? 3
                : snap.state === "error"
                  ? 4
                  : 0;
        publishTick(snap.position_ms, snap.buffered_ms, code);
      }
    }).catch(showError);
  };

  useEffect(() => {
    const cached = hydrateCachedTheme();
    setActiveTheme(cached);
    void refreshThemes();
    void hydrateUpdate();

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
      // Reconcile immediately whenever binary tick state diverges from Zustand discrete state
      // (e.g., buffering -> playing, buffering -> error, playing -> paused on device unplug) (A05).
      const storeCode = stateToCode(usePlayerStore.getState().state);
      if (frame.state !== storeCode) {
        const now = Date.now();
        if (now - lastReconcileTs > 350) {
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
      } else if (evt.kind === "device_status_changed") {
        setDeviceStatus(evt.status);
        if (!evt.status.available && evt.status.error_message) {
          showToast(evt.status.error_message);
        }
      } else if (evt.kind === "theme_changed") {
        setActiveTheme(evt.theme);
      } else if (evt.kind === "update_changed") {
        applyUpdateStatus(evt.status);
      } else if (evt.kind === "quality_fallback") {
        showToast(`当前曲目无 FLAC，已回退至 ${evt.codec_label}`);
      } else if (evt.kind === "account_session_changed") {
        setSession(evt.session);
        void refreshFavoriteState();
        void ipcFavListFolders().then(setFolders);
      } else if (evt.kind === "favorite_state_changed") {
        void refreshFavoriteState();
      } else if (evt.kind === "cookie_refresh_needed") {
        showToast("B 站登录凭证即将过期，建议在左下角点击重新扫码刷新");
      } else if (evt.kind === "notice") {
        showToast(evt.message);
      } else if (evt.kind === "folders_synced") {
        void ipcFavListFolders().then(setFolders);
        void refreshFavoriteState();
      }
    }).then((fn) => {
      stopSync = fn;
    });

    const syncOnRestore = () => {
      lastTickTs = Date.now();
      void ipcUiSetVisibility(true);
      void Promise.all([
        ipcPlayerGetSnapshot(),
        ipcPlayerGetQueue(),
        ipcUpdateGetStatus(),
        ipcPlayerGetDeviceStatus(),
        ipcAuthGetSession(),
        ipcFavGetFavoriteState(),
      ]).then(([snap, q, upd, devStatus, authSess, favState]) => {
        if (snap) {
          applySnapshot(snap);
          publishTick(snap.position_ms, snap.buffered_ms, stateToCode(snap.state));
        }
        if (q) setQueue(q);
        if (upd) applyUpdateStatus(upd);
        if (devStatus) setDeviceStatus(devStatus);
        if (authSess) setSession(authSess);
        if (favState) {
          setLocalFavoritedBvids(new Set(favState.local_bvids));
          setRemoteFavoritedBvids(new Set(favState.remote_bvids));
          setRemoteDefaultFolderTitle(favState.remote_default_folder?.title ?? null);
          setSyncRemoteOnHeart(favState.sync_remote_on_heart);
        }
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
        if (metadataEditor) setMetadataEditor(null);
        else if (smartEditor) setSmartEditor(null);
        else if (clipTarget) setClipTarget(null);
        else if (pickerEntries) setPickerEntries(null);
        else if (maintenanceOpen) setMaintenanceOpen(false);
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
  }, [metadataEditor, smartEditor, clipTarget, pickerEntries, maintenanceOpen, themeStudioOpen, commandPaletteOpen, importOpen, nowPlayingOpen, settingsOpen, setThemeStudioOpen, setCommandPaletteOpen, setNowPlayingOpen, setSettingsOpen]);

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

  const handlePlayNext = async (track: Track, part?: TrackPart, trackIndex?: number) => {
    try {
      const playable = trackToPlayable(track, part);
      if (!part && typeof trackIndex === "number") {
        const entry = filteredEntries[trackIndex];
        if (entry && entry.cid > 0) playable.cid = entry.cid;
      }
      await ipcPlayerPlayNext(playable);
      showToast(`已将「${playable.part_title || playable.title}」设为下一首播放`);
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

  const handleToggleFavorite = async (track: Track, trackIndex?: number) => {
    const cid = typeof trackIndex === "number" ? filteredEntries[trackIndex]?.cid ?? 0 : 0;
    try {
      const res = await ipcFavToggleHeart(track.bvid, cid, track.aid);
      setLocalFavoritedBvids((prev) => {
        const next = new Set(prev);
        if (res.local_favorited) next.add(res.bvid);
        else next.delete(res.bvid);
        return next;
      });
      if (res.remote_favorited !== null) {
        setRemoteFavoritedBvids((prev) => {
          const next = new Set(prev);
          if (res.remote_favorited) next.add(res.bvid);
          else next.delete(res.bvid);
          return next;
        });
      }
      if (res.remote_error) {
        showToast(
          `${res.local_favorited ? "已本地收藏" : "已取消本地收藏"}，但 B 站默认夹写入失败：${res.remote_error}`,
        );
      } else if (res.remote_attempted && res.remote_folder_title) {
        showToast(
          res.local_favorited
            ? `已收藏并同步写入 B 站「${res.remote_folder_title}」`
            : `已取消本地收藏并移出 B 站「${res.remote_folder_title}」`,
        );
      }
    } catch (err) {
      showError(err);
    }
  };

  const handleToggleSyncRemoteOnHeart = async () => {
    const next = !syncRemoteOnHeart;
    setSyncRemoteOnHeart(next);
    try {
      await ipcFavSetSyncRemoteOnHeart(next);
      showToast(
        next
          ? "已开启：点击爱心将同时写入 B 站默认收藏夹"
          : "已切换：点击爱心仅保存本地收藏，不写入 B 站远端",
      );
    } catch (err) {
      setSyncRemoteOnHeart(!next);
      showError(err);
    }
  };

  const handleVerifySession = async () => {
    setVerifying(true);
    try {
      const next = await ipcAuthVerifySession();
      setSession(next);
      await refreshFavoriteState();
      if (next.state === "verified") {
        showToast("账号在线验证通过");
      } else if (next.status_message) {
        showToast(next.status_message);
      }
    } catch (err) {
      showError(err);
    } finally {
      setVerifying(false);
    }
  };

  const handleAddToPlaylist = async (track: Track, part?: TrackPart, trackIndex?: number) => {
    try {
      let cid = part?.cid ?? 0;
      if (cid <= 0 && typeof trackIndex === "number") {
        cid = filteredEntries[trackIndex]?.cid ?? 0;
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
      void refreshSmartPlaylists().catch(showError);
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
      void refreshSmartPlaylists().catch(showError);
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

  const refreshAfterBatch = (playlistId: string) => {
    void refreshSmartPlaylists().catch(showError);
    void ipcPlaylistList().then(setPlaylists).catch(showError);
    const current = useLibraryStore.getState();
    if (current.viewMode !== "playlist" || current.selectedPlaylistId !== playlistId) return;
    setSelectedPositions(new Set());
    setSelectionMode(false);
    void loadLocalTracks(playlistId);
  };

  const handleUndoBatch = async () => {
    const id = removedBatch[0]?.playlist_id;
    if (!id || id !== selectedPlaylistId || changingBatch) return;
    setChangingBatch(true);
    try {
      await ipcPlaylistRestoreItems(id, removedBatch);
      showToast(`已恢复 ${removedBatch.length} 首曲目`);
      setRemovedBatch([]);
      refreshAfterBatch(id);
    } catch (err) {
      showError(err);
    } finally {
      setChangingBatch(false);
    }
  };

  const handleBatchRemoveSelected = async () => {
    if (!selectedPlaylistId || selectedPositions.size === 0 || changingBatch) return;
    const positions = Array.from(selectedPositions);
    const stableIds = playlistTracks
      .filter((pt) => selectedPositions.has(pt.position))
      .map((pt) => pt.item_id)
      .filter((id): id is string => Boolean(id && id.trim()));
    setChangingBatch(true);
    try {
      const removed =
        stableIds.length === positions.length
          ? await ipcPlaylistRemoveItemsByIds(selectedPlaylistId, stableIds)
          : await ipcPlaylistRemoveItemsBatch(selectedPlaylistId, positions);
      if (removed.length) setRemovedBatch(removed);
      refreshAfterBatch(selectedPlaylistId);
      showToast(`已移出 ${removed.length} 首曲目`);
    } catch (err) {
      showError(err);
    } finally {
      setChangingBatch(false);
    }
  };

  const handleRemoveFromPlaylist = async (position: number) => {
    if (!selectedPlaylistId) return;
    const item = playlistTracks.find((i) => i.position === position) ?? playlistTracks[position];
    if (!item) return;
    try {
      await ipcPlaylistRemoveItem(selectedPlaylistId, item.position);
      refreshAfterBatch(selectedPlaylistId);
    } catch (err) {
      showError(err);
    }
  };

  const handleImported = async (playlist: LocalPlaylist) => {
    void refreshSmartPlaylists().catch(showError);
    const [pls, items] = await Promise.all([
      ipcPlaylistList(),
      ipcPlaylistGetItems(playlist.id),
    ]);
    setPlaylists(pls);
    librarySeq.current++;
    setLibraryStatus("ready");
    setSelectedPlaylistId(playlist.id);
    setPlaylistTracks(items);
    setLibraryFilter("");
    showToast(`已导入至「${playlist.title}」`);
  };

  const handleSelectPlaylist = async (id: string) => {
    setLibraryFilter("");
    setSelectionMode(false);
    setSelectedPositions(new Set());
    await loadLocalTracks(id);
  };

  const selectSmartPlaylist = async (id: string) => {
    const seq = ++smartItemsSeq.current;
    setSelectedSmartPlaylistId(id);
    setSmartPlaylistTracks([]);
    setLibraryFilter("");
    setSelectionMode(false);
    setSelectedPositions(new Set());
    const items = await ipcSmartPlaylistGetItems(id);
    const current = useLibraryStore.getState();
    if (seq === smartItemsSeq.current && current.viewMode === "smart" && current.selectedSmartPlaylistId === id) {
      setSmartPlaylistTracks(items);
    }
  };

  const deleteSmartPlaylist = async (id: string) => {
    const list = smartPlaylists.find((p) => p.id === id);
    if (!list || !window.confirm(`删除智能歌单「${list.title}」？曲库中的歌曲会保留。`)) return;
    await ipcSmartPlaylistDelete(id);
    const current = useLibraryStore.getState();
    if (current.viewMode === "smart" && current.selectedSmartPlaylistId === id) {
      await handleSelectPlaylist(current.selectedPlaylistId ?? DEFAULT_LIBRARY_ID);
    }
    await refreshSmartPlaylists();
  };

  const handleSelectHistory = async () => {
    setViewMode("history");
    const list = await ipcPlayHistoryList(60);
    setHistory(list);
  };

  const handleLogout = async () => {
    await ipcAuthLogout();
    setSession({
      state: "logged_out",
      account: null,
      has_credentials: false,
      needs_cookie_refresh: false,
      cookie_refresh_timestamp: null,
      last_verified_at: null,
      status_message: null,
    });
    setFolders([]);
    setRemoteFavoritedBvids(new Set());
    setRemoteDefaultFolderTitle(null);
    showToast("已退出登录并清除钥匙串与远端收藏缓存（本地曲库、剪辑与歌词已保留）");
  };

  const handleCancelMainSearch = () => {
    searchSeqRef.current += 1;
    setSearching(false);
    void ipcSearchCancel("main");
  };

  const handleSearchOrResolve = async (keywordInput: string, page = 1) => {
    const trimmed = keywordInput.trim();
    if (!trimmed) return;
    const seq = ++searchSeqRef.current;
    setQuery(trimmed);
    setSearching(true);
    try {
      if (page === 1 && isBiliLinkOrId(trimmed)) {
        const resolved = await ipcResolveBiliVideo(trimmed);
        if (searchSeqRef.current !== seq) return;
        setSearchResults([resolved.track], trimmed, {
          page: 1,
          total: 1,
          hasMore: false,
          warning: resolved.warning,
        });
        if (resolved.parts.length > 0) {
          setExpandedParts((prev) => ({
            ...prev,
            [resolved.track.bvid]: resolved.parts,
          }));
        }
        if (resolved.page_out_of_range) {
          showToast(resolved.warning ?? "指定分 P 超出范围，请从展开的分 P 列表中选择");
          return;
        }
        if (resolved.selected_part) {
          await resolveAndPlayTrack(resolved.track, resolved.selected_part);
        } else {
          await resolveAndPlayTrack(resolved.track);
        }
        return;
      }
      const targetPage = Math.max(1, page);
      const res = await ipcSearchBili(trimmed, targetPage, "main");
      if (searchSeqRef.current !== seq) return;
      setSearchResults(res.items, trimmed, {
        page: res.page,
        total: res.total,
        hasMore: res.has_more,
        warning: null,
      });
    } catch (err) {
      if (searchSeqRef.current !== seq || isCancelledError(err)) return;
      showError(err);
    } finally {
      if (searchSeqRef.current === seq) {
        setSearching(false);
      }
    }
  };

  const activePlaylist = playlists.find((p) => p.id === selectedPlaylistId);
  const displayedItems = viewMode === "smart" ? smartPlaylistTracks : playlistTracks;
  const rawDisplayedTracks: Track[] = useMemo(
    () => (viewMode === "search" ? searchResults : displayedItems.map((i) => ({
      ...i.track,
      title: i.custom_title?.trim() || i.track.title,
      owner_name: i.custom_artist?.trim() || i.track.owner_name,
      cover_hash: i.custom_cover_hash || i.track.cover_hash,
    }))),
    [viewMode, searchResults, displayedItems],
  );
  const rawDisplayedCids = useMemo(
    () => (viewMode === "playlist" || viewMode === "smart" ? displayedItems.map((i) => i.cid) : undefined),
    [viewMode, displayedItems],
  );

  const filteredEntries = useMemo(() => {
    const kw = libraryFilter.trim().toLowerCase();
    return rawDisplayedTracks
      .map((track, idx) => ({
        track,
        cid: rawDisplayedCids?.[idx] ?? 0,
        item: viewMode === "search" ? undefined : displayedItems[idx],
        position: viewMode === "playlist" ? displayedItems[idx]?.position ?? idx : idx,
      }))
      .filter((entry) => {
        if (!kw) return true;
        return (
          entry.track.title.toLowerCase().includes(kw) ||
          entry.track.owner_name.toLowerCase().includes(kw) ||
          entry.item?.custom_album?.toLowerCase().includes(kw) ||
          entry.item?.tags?.some((tag) => tag.toLowerCase().includes(kw)) ||
          entry.item?.track.title.toLowerCase().includes(kw) ||
          entry.item?.track.owner_name.toLowerCase().includes(kw)
        );
      });
  }, [rawDisplayedTracks, rawDisplayedCids, libraryFilter, viewMode, displayedItems]);

  const rowMeta = useMemo(() => filteredEntries.map(({ item }) => item && ({
    itemId: item.item_id,
    customAlbum: item.custom_album,
    tags: item.tags,
  })), [filteredEntries]);

  const displayedTracks = useMemo(
    () => filteredEntries.map((e) => e.track),
    [filteredEntries],
  );
  const displayedCids = useMemo(
    () => (rawDisplayedCids ? filteredEntries.map((e) => e.cid) : undefined),
    [rawDisplayedCids, filteredEntries],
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
        : viewMode === "smart"
          ? smartPlaylists.find((p) => p.id === selectedSmartPlaylistId)?.title ?? "智能歌单"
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
          onSelectSmartPlaylist={(id) => void selectSmartPlaylist(id).catch(showError)}
          onCreateSmartPlaylist={() => setSmartEditor("new")}
          onEditSmartPlaylist={setSmartEditor}
          onDeleteSmartPlaylist={(id) => void deleteSmartPlaylist(id).catch(showError)}
          onCreatePlaylist={(title) =>
            void ipcPlaylistCreate(title, "")
              .then(async (pl) => {
                setPlaylists(await ipcPlaylistList());
                librarySeq.current++;
                setLibraryStatus("ready");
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
                  await loadLocalTracks(pls[0]?.id);
                }
              })
              .catch(showError)
          }
          onSelectHistory={() => void handleSelectHistory()}
          onVerifySession={() => void handleVerifySession()}
          onLogout={() => void handleLogout()}
        />

        <main className="flex min-w-0 flex-1 flex-col overflow-hidden rounded-2xl border border-white/[0.06] bg-white/[0.025] p-5">
          {/* Search / BV resolver bar */}
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void handleSearchOrResolve(query, 1);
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
                placeholder="搜索 B 站音乐，或直接粘贴 BV / av / 完整链接 / b23.tv（支持 ?p=N）…"
                className="w-full rounded-xl border border-white/10 bg-white/[0.05] py-2 pl-10 pr-4 text-sm text-white placeholder-white/35 outline-none transition focus:border-indigo-400/60 focus:bg-white/[0.08]"
              />
            </div>
            {searching ? (
              <button
                type="button"
                onClick={handleCancelMainSearch}
                className="inline-flex items-center gap-1.5 rounded-xl border border-rose-400/35 bg-rose-500/20 px-4 py-2 text-xs font-medium text-rose-100 transition hover:bg-rose-500/30"
              >
                <Loader2 size={12} className="animate-spin" />
                取消搜索
              </button>
            ) : (
              <button
                type="submit"
                className="rounded-xl border border-white/12 bg-white/[0.08] px-4 py-2 text-xs font-medium text-white/90 transition hover:bg-white/15"
              >
                搜索 / 直达
              </button>
            )}
          </form>

          {viewMode === "search" && searchWarning && (
            <div className="mb-3 flex items-center gap-2 rounded-xl border border-amber-400/35 bg-amber-500/15 px-3.5 py-2 text-xs text-amber-100">
              <AlertCircle size={14} className="shrink-0 text-amber-300" />
              <span className="flex-1">{searchWarning}</span>
            </div>
          )}

          <div className="mb-3 flex flex-wrap items-end justify-between gap-3">
            <div>
              <h1 className="text-xl font-semibold tracking-tight text-white">{heading}</h1>
              <p className="mt-0.5 text-xs text-white/45 tabular-nums">
                {viewMode === "history"
                  ? `${history.length} 条播放记录`
                  : viewMode === "search"
                    ? `第 ${searchPage} 页 · 显示 ${displayedTracks.length} 首${searchTotal > rawDisplayedTracks.length ? ` / 共约 ${searchTotal} 条` : ""}`
                    : libraryFilter.trim()
                      ? `筛选显示 ${displayedTracks.length} / ${rawDisplayedTracks.length} 首曲目`
                      : `${rawDisplayedTracks.length} 首曲目`}
              </p>
            </div>

            {viewMode === "search" && (searchPage > 1 || searchHasMore) && (
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={searching || searchPage <= 1}
                  onClick={() => void handleSearchOrResolve(searchQuery, searchPage - 1)}
                  className="inline-flex items-center gap-1 rounded-lg border border-white/12 bg-white/[0.05] px-2.5 py-1.5 text-xs text-white/80 hover:bg-white/10 disabled:opacity-35"
                >
                  <ChevronLeft size={13} />
                  上一页
                </button>
                <span className="px-1.5 text-xs text-white/55 tabular-nums">第 {searchPage} 页</span>
                <button
                  type="button"
                  disabled={searching || !searchHasMore}
                  onClick={() => void handleSearchOrResolve(searchQuery, searchPage + 1)}
                  className="inline-flex items-center gap-1 rounded-lg border border-white/12 bg-white/[0.05] px-2.5 py-1.5 text-xs text-white/80 hover:bg-white/10 disabled:opacity-35"
                >
                  下一页
                  <ChevronRight size={13} />
                </button>
              </div>
            )}

            {viewMode !== "history" && rawDisplayedTracks.length > 0 && (
              <div className="flex flex-wrap items-center gap-2">
                <input
                  value={libraryFilter}
                  onChange={(e) => setLibraryFilter(e.target.value)}
                  placeholder="在当前曲库筛选…"
                  className="w-44 rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1.5 text-xs text-white placeholder-white/35 outline-none focus:border-indigo-400/60"
                />
                {viewMode === "playlist" && (
                  <>
                    <button
                      type="button"
                      onClick={() => void handleToggleSyncRemoteOnHeart()}
                      className={`inline-flex items-center gap-1 rounded-lg border px-2.5 py-1.5 text-xs transition ${
                        syncRemoteOnHeart
                          ? "border-sky-400/45 bg-sky-500/20 text-sky-100"
                          : "border-white/12 bg-white/[0.04] text-white/65 hover:bg-white/10"
                      }`}
                      title={
                        syncRemoteOnHeart
                          ? `当前点击爱心会同时写入 B 站默认夹${remoteDefaultFolderTitle ? `（${remoteDefaultFolderTitle}）` : ""}`
                          : "当前点击爱心仅保存为本地收藏，不写入 B 站远端"
                      }
                    >
                      {syncRemoteOnHeart ? <Cloud size={12} /> : <CloudOff size={12} />}
                      {syncRemoteOnHeart ? "爱心同步 B 站" : "爱心仅本地"}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setMaintenanceReplaceTarget(null);
                        setMaintenanceTab("sync");
                        setMaintenanceOpen(true);
                      }}
                      className="inline-flex items-center gap-1 rounded-lg border border-white/12 bg-white/[0.04] px-2.5 py-1.5 text-xs text-white/70 transition hover:bg-white/10"
                      title="B 站收藏夹增量同步、分页续传与冲突预览"
                    >
                      <FolderSync size={12} />
                      增量同步
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setMaintenanceReplaceTarget(null);
                        setMaintenanceTab("invalid");
                        setMaintenanceOpen(true);
                      }}
                      className="inline-flex items-center gap-1 rounded-lg border border-white/12 bg-white/[0.04] px-2.5 py-1.5 text-xs text-white/70 transition hover:bg-white/10"
                      title="批量检测失效视频并替换（保留剪辑与歌词映射）"
                    >
                      <Wrench size={12} />
                      失效与去重
                    </button>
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
                  </>
                )}
              </div>
            )}
          </div>

          {viewMode === "playlist" && removedBatch.length > 0 && removedBatch[0].playlist_id === selectedPlaylistId && (
            <div role="status" className="mb-2 flex items-center gap-3 rounded-lg bg-white/5 px-3 py-2 text-xs text-white/80">
              已移出 {removedBatch.length} 首曲目
              <button type="button" disabled={changingBatch} onClick={() => void handleUndoBatch()} className="text-sky-200 hover:underline">
                撤销移出
              </button>
              <button type="button" disabled={changingBatch} aria-label="关闭撤销提示" className="ml-auto" onClick={() => setRemovedBatch([])}>
                <X size={14} />
              </button>
            </div>
          )}
          {selectionMode && viewMode === "playlist" && libraryStatus === "ready" && (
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
                  disabled={!selectedPositions.size || changingBatch}
                  onClick={() => {
                    const ids = playlistTracks.filter((pt) => selectedPositions.has(pt.position))
                      .flatMap((pt) => pt.item_id ? [pt.item_id] : []);
                    if (ids.length !== selectedPositions.size) return showToast("曲库已变化，请重新选择");
                    setMetadataEditor({ ids });
                  }}
                  className="inline-flex items-center gap-1 rounded-lg bg-white/10 px-2.5 py-1 text-[11px] hover:bg-white/20 disabled:opacity-40"
                >
                  <Tag size={12} />
                  批量标签
                </button>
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
                  disabled={selectedPositions.size === 0 || changingBatch}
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
          ) : viewMode === "smart" && rawDisplayedTracks.length === 0 ? (
            <div className="flex flex-1 items-center justify-center text-sm text-white/60">
              暂无符合智能歌单规则的曲目
            </div>
          ) : (viewMode === "playlist" || viewMode === "folder") && libraryStatus !== "ready" ? (
            <div role="status" className="flex flex-1 flex-col items-center justify-center gap-3 text-sm text-white/75">
              {libraryStatus === "loading" ? "正在读取本地曲库…" : (
                <>
                  本地曲库读取失败
                  <button type="button" className="glass-card rounded-lg px-4 py-2" onClick={() => void loadLocalTracks()}>
                    重新加载
                  </button>
                </>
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
              rowMeta={rowMeta}
              onEditMetadata={viewMode === "playlist" ? (idx) => {
                const item = filteredEntries[idx]?.item;
                if (item?.item_id) setMetadataEditor({ item });
              } : undefined}
              currentBvid={currentTrack?.bvid ?? null}
              currentCid={currentTrack?.cid ?? null}
              currentPartTitle={currentTrack?.part_title ?? null}
              playbackState={playbackState}
              localFavoritedBvids={localFavoritedBvids}
              remoteFavoritedBvids={remoteFavoritedBvids}
              syncRemoteOnHeart={syncRemoteOnHeart}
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
              onToggleFavorite={(t, idx) => void handleToggleFavorite(t, idx)}
              onFindAlternative={(t) => void handleSearchOrResolve(t.title)}
              onReplaceInvalid={(t, idx) => {
                const cid = typeof idx === "number" ? filteredEntries[idx]?.cid ?? 0 : 0;
                setMaintenanceReplaceTarget({ bvid: t.bvid, cid, title: t.title });
                setMaintenanceTab("invalid");
                setMaintenanceOpen(true);
              }}
              onAddPartToPlaylist={(t, p, idx) => void handleAddToPlaylist(t, p, idx)}
              onPlayNext={(t, p, idx) => void handlePlayNext(t, p, idx)}
              onEditClip={(t, explicitCid, idx) => {
                const cid =
                  explicitCid ??
                  (typeof idx === "number" ? filteredEntries[idx]?.cid ?? 0 : 0);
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

      {/* Non-intrusive App Update Banner (U01) */}
      {updateStatus?.should_prompt &&
        updateStatus.status === "available" &&
        updateStatus.latest_version && (
          <div
            role="status"
            aria-live="polite"
            className="glass-dock fixed bottom-24 right-5 z-[65] w-80 rounded-2xl border border-indigo-400/35 p-4 text-xs shadow-2xl"
            style={{ background: "var(--surface-modal)" }}
          >
            <div className="flex items-start justify-between gap-2">
              <div className="flex items-center gap-1.5 font-semibold text-white">
                <Sparkles size={13} className="shrink-0 text-indigo-300" />
                <span>
                  发现新版本 v{updateStatus.current_version} → v{updateStatus.latest_version}
                </span>
              </div>
              <button
                type="button"
                aria-label="稍后提醒"
                onClick={() => void dismissUpdatePrompt()}
                className="rounded-full p-0.5 text-white/45 hover:bg-white/10 hover:text-white"
              >
                <X size={13} />
              </button>
            </div>
            {updateStatus.notes && (
              <p className="mt-2 line-clamp-4 whitespace-pre-line break-words text-[11px] leading-relaxed text-white/70">
                {updateStatus.notes}
              </p>
            )}
            <div className="mt-3 flex items-center justify-end gap-2">
              <button
                type="button"
                onClick={() => void dismissUpdatePrompt()}
                className="rounded-lg border border-white/12 px-2.5 py-1 text-[11px] text-white/70 hover:bg-white/10 hover:text-white"
              >
                稍后提醒
              </button>
              <button
                type="button"
                onClick={() => void openReleasePage()}
                className="inline-flex items-center gap-1 rounded-lg bg-indigo-500/85 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-indigo-500"
              >
                <ExternalLink size={11} />
                查看发布页
              </button>
            </div>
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
      <CommandPalette
        onPlayTrack={(t, part, cid) => void resolveAndPlayTrack(t, part, cid)}
      />
      <AudioSettingsModal />
      <ThemeStudioModal onNotice={showToast} onError={showError} />
      <ClipEditorModal
        open={Boolean(clipTarget)}
        track={clipTarget?.track ?? null}
        cid={clipTarget?.cid ?? 0}
        onClose={() => setClipTarget(null)}
        onSaved={(_bvid, hasClip) => {
          void ipcTrackClipListBvids().then((bvids) => setClippedBvids(new Set(bvids)));
          showToast(hasClip ? "已保存时间码截取，下次播放将自动生效" : "已清除所选作用域的时间码截取");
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
      <TrackMetadataModal
        key={metadataEditor ? "open" : "closed"}
        open={metadataEditor !== null}
        item={metadataEditor && "item" in metadataEditor ? metadataEditor.item : null}
        batchItemIds={metadataEditor && "ids" in metadataEditor ? metadataEditor.ids : null}
        onClose={() => setMetadataEditor(null)}
        onSaved={() => { if (selectedPlaylistId) refreshAfterBatch(selectedPlaylistId); }}
        onNotice={showToast}
        onError={showError}
      />
      <SmartPlaylistModal
        open={smartEditor !== null}
        editing={smartEditor === "new" ? null : smartEditor}
        onClose={() => setSmartEditor(null)}
        onSaved={(saved) => {
          void refreshSmartPlaylists().catch(showError);
          void selectSmartPlaylist(saved.id).catch(showError);
        }}
        onError={showError}
      />
      <LibraryMaintenanceModal
        open={maintenanceOpen}
        initialTab={maintenanceTab}
        activePlaylist={activePlaylist ?? null}
        initialReplaceTarget={maintenanceReplaceTarget}
        onClose={() => setMaintenanceOpen(false)}
        onLibraryChanged={() => void refreshLocalLibrary()}
        onNotice={showToast}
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
