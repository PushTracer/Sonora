import { create } from "zustand";
import type {
  AudioDeviceStatus,
  AudioQualityInfo,
  ColorPalette,
  PlayMode,
  PlayableTrack,
  PlaybackErrorKind,
  PlaybackSnapshot,
  PlaybackState,
  QueueSnapshot,
} from "../lib/ipc";

interface PlayerStoreState {
  state: PlaybackState;
  transportError: { message: string; retry: () => void } | null;
  currentTrack: PlayableTrack | null;
  quality: AudioQualityInfo | null;
  deviceStatus: AudioDeviceStatus | null;
  palette: ColorPalette | null;
  durationMs: number;
  volume: number;
  muted: boolean;
  mode: PlayMode;
  errorMessage: string | null;
  errorKind: PlaybackErrorKind | null;
  queue: QueueSnapshot;
  nowPlayingOpen: boolean;
  settingsOpen: boolean;
  queueOpen: boolean;
  commandPaletteOpen: boolean;
  applySnapshot: (snap: PlaybackSnapshot) => void;
  setOptimisticBuffering: (track: PlayableTrack) => void;
  setDeviceStatus: (status: AudioDeviceStatus | null) => void;
  setQueue: (queue: QueueSnapshot) => void;
  setPalette: (palette: ColorPalette | null) => void;
  setVolume: (volume: number) => void;
  setMuted: (muted: boolean) => void;
  setMode: (mode: PlayMode) => void;
  setNowPlayingOpen: (open: boolean) => void;
  setSettingsOpen: (open: boolean) => void;
  setQueueOpen: (open: boolean) => void;
  setCommandPaletteOpen: (open: boolean) => void;
}

/**
 * Holds ONLY discrete low-frequency playback state.
 * High-frequency 20Hz `positionMs` and 60Hz `fftBands` live exclusively in `liveBus.ts`!
 */
export const usePlayerStore = create<PlayerStoreState>((set) => ({
  state: "idle",
  transportError: null,
  currentTrack: null,
  quality: null,
  deviceStatus: null,
  palette: null,
  durationMs: 0,
  volume: 0.85,
  muted: false,
  mode: "sequential",
  errorMessage: null,
  errorKind: null,
  queue: { items: [], current_index: null, mode: "sequential" },
  nowPlayingOpen: false,
  settingsOpen: false,
  queueOpen: false,
  commandPaletteOpen: false,
  applySnapshot: (snap) =>
    set({
      state: snap.state,
      currentTrack: snap.current_track,
      quality: snap.quality,
      durationMs: snap.duration_ms,
      volume: snap.volume,
      muted: snap.muted,
      errorMessage: snap.error_message,
      errorKind: snap.error_kind ?? null,
    }),
  setOptimisticBuffering: (track) =>
    set({
      state: "buffering",
      currentTrack: track,
      durationMs: Math.max(0, track.duration_sec) * 1000,
      quality: null,
      errorMessage: null,
      errorKind: null,
    }),
  setDeviceStatus: (deviceStatus) => set({ deviceStatus }),
  setQueue: (queue) => set({ queue, mode: queue.mode }),
  setPalette: (palette) => set({ palette }),
  setVolume: (volume) => set({ volume }),
  setMuted: (muted) => set({ muted }),
  setMode: (mode) => set({ mode }),
  setNowPlayingOpen: (nowPlayingOpen) => set({ nowPlayingOpen }),
  setSettingsOpen: (settingsOpen) => set({ settingsOpen }),
  setQueueOpen: (queueOpen) => set({ queueOpen }),
  setCommandPaletteOpen: (commandPaletteOpen) => set({ commandPaletteOpen }),
}));
