import { create } from "zustand";
import type { AccountInfo } from "../lib/ipc";

interface AuthStoreState {
  account: AccountInfo | null;
  loginModalOpen: boolean;
  setAccount: (account: AccountInfo | null) => void;
  setLoginModalOpen: (open: boolean) => void;
}

export const useAuthStore = create<AuthStoreState>((set) => ({
  account: null,
  loginModalOpen: false,
  setAccount: (account) => set({ account }),
  setLoginModalOpen: (loginModalOpen) => set({ loginModalOpen }),
}));
