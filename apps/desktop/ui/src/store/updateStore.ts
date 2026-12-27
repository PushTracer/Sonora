import { create } from "zustand";
import {
  ipcUpdateCheckNow,
  ipcUpdateDismissPrompt,
  ipcUpdateGetStatus,
  ipcUpdateOpenReleasePage,
  ipcUpdateSetEnabled,
  type UpdateStatusSnapshot,
} from "../lib/ipc";

interface UpdateStoreState {
  status: UpdateStatusSnapshot | null;
  savingToggle: boolean;
  actionError: string | null;
  hydrate: () => Promise<void>;
  applyStatus: (status: UpdateStatusSnapshot) => void;
  setEnabled: (enabled: boolean) => Promise<boolean>;
  checkNow: () => Promise<void>;
  dismissPrompt: () => Promise<void>;
  openReleasePage: () => Promise<void>;
  clearActionError: () => void;
}

function errMsg(err: unknown): string {
  if (typeof err === "object" && err !== null && "message" in err) {
    return String((err as { message: string }).message);
  }
  return String(err);
}

export const useUpdateStore = create<UpdateStoreState>((set, get) => ({
  status: null,
  savingToggle: false,
  actionError: null,

  hydrate: async () => {
    try {
      const snap = await ipcUpdateGetStatus();
      if (snap) set({ status: snap });
    } catch {
      // Ignore in browser preview
    }
  },

  applyStatus: (status) => set({ status }),

  setEnabled: async (enabled) => {
    const prev = get().status;
    set({
      savingToggle: true,
      actionError: null,
      status: prev ? { ...prev, enabled } : prev,
    });
    try {
      const next = await ipcUpdateSetEnabled(enabled);
      set({ status: next, savingToggle: false, actionError: null });
      return true;
    } catch (err) {
      // Rollback toggle state on persistence failure
      set({
        status: prev,
        savingToggle: false,
        actionError: `保存更新设置失败：${errMsg(err)}`,
      });
      return false;
    }
  },

  checkNow: async () => {
    set({ actionError: null });
    try {
      const next = await ipcUpdateCheckNow();
      set({ status: next });
    } catch (err) {
      set({ actionError: `检查更新失败：${errMsg(err)}` });
    }
  },

  dismissPrompt: async () => {
    const prev = get().status;
    if (prev) {
      set({ status: { ...prev, should_prompt: false } });
    }
    try {
      const next = await ipcUpdateDismissPrompt();
      set({ status: next });
    } catch (err) {
      set({ status: prev, actionError: errMsg(err) });
    }
  },

  openReleasePage: async () => {
    try {
      await ipcUpdateOpenReleasePage();
    } catch (err) {
      set({ actionError: `打开发布页失败：${errMsg(err)}` });
    }
  },

  clearActionError: () => set({ actionError: null }),
}));
