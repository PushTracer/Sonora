import { create } from "zustand";
import type { AudioQualityInfo, Track } from "../lib/ipc";

interface UiStoreState {
  engineStatus: string;
  activeTrack: Track | null;
  activeQuality: AudioQualityInfo | null;
  errorToast: string | null;
  setEngineStatus: (engineStatus: string) => void;
  setActiveTrack: (track: Track | null, quality?: AudioQualityInfo | null) => void;
  setErrorToast: (errorToast: string | null) => void;
}

export const useUiStore = create<UiStoreState>((set) => ({
  engineStatus: "连接中…",
  activeTrack: null,
  activeQuality: null,
  errorToast: null,
  setEngineStatus: (engineStatus) => set({ engineStatus }),
  setActiveTrack: (activeTrack, activeQuality = null) => set({ activeTrack, activeQuality }),
  setErrorToast: (errorToast) => set({ errorToast }),
}));
