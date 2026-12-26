import { create } from "zustand";
import type {
  AudioQualityInfo,
  ColorPalette,
  PlayMode,
  PlayableTrack,
  PlaybackSnapshot,
  PlaybackState,
  QueueSnapshot,
} from "../lib/ipc";

interface PlayerStoreState {
  state: PlaybackState;
  currentTrack: PlayableTrack | null;
  quality: AudioQualityInfo | null;
  palette: ColorPalette | null;
  durationMs: number;
  volume: number;
  muted: boolean;
  mode: PlayMode;
  queue: QueueSnapshot;
  nowPlayingOpen: boolean;
  settingsOpen: boolean;
  queueOpen: boolean;
  commandPaletteOpen: boolean;
  applySnapshot: (snap: PlaybackSnapshot) => void;
  setOptimisticBuffering: (track: PlayableTrack) => void;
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
  currentTrack: null,
  quality: null,
  palette: null,
  durationMs: 0,
  volume: 0.85,
  muted: false,
  mode: "sequential",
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
    }),
  setOptimisticBuffering: (track) =>
    set({
      state: "buffering",
      currentTrack: track,
      durationMs: Math.max(0, track.duration_sec) * 1000,
      quality: null,
    }),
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
