import { create } from "zustand";
import {
  ipcThemeGetActive,
  ipcThemeListInstalled,
  type ThemeManifest,
} from "../lib/ipc";
import { applyThemeToDocument, FALLBACK_THEME } from "../lib/themeRuntime";

interface ThemeStoreState {
  activeTheme: ThemeManifest;
  installedThemes: ThemeManifest[];
  themeStudioOpen: boolean;
  setThemeStudioOpen: (open: boolean) => void;
  setActiveTheme: (theme: ThemeManifest) => void;
  setInstalledThemes: (themes: ThemeManifest[]) => void;
  refreshThemes: () => Promise<void>;
}

export const useThemeStore = create<ThemeStoreState>((set) => ({
  activeTheme: FALLBACK_THEME,
  installedThemes: [FALLBACK_THEME],
  themeStudioOpen: false,
  setThemeStudioOpen: (themeStudioOpen) => set({ themeStudioOpen }),
  setActiveTheme: (activeTheme) => {
    applyThemeToDocument(activeTheme);
    set({ activeTheme });
  },
  setInstalledThemes: (installedThemes) => set({ installedThemes }),
  refreshThemes: async () => {
    const [active, list] = await Promise.all([
      ipcThemeGetActive().catch(() => null),
      ipcThemeListInstalled().catch(() => []),
    ]);
    if (active) {
      applyThemeToDocument(active);
    }
    set((prev) => ({
      activeTheme: active ?? prev.activeTheme,
      installedThemes: list.length > 0 ? list : prev.installedThemes,
    }));
  },
}));
