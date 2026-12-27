import { create } from "zustand";
import type { AccountInfo, AuthSessionSnapshot } from "../lib/ipc";

const DEFAULT_SESSION: AuthSessionSnapshot = {
  state: "logged_out",
  account: null,
  has_credentials: false,
  needs_cookie_refresh: false,
  cookie_refresh_timestamp: null,
  last_verified_at: null,
  status_message: null,
};

interface AuthStoreState {
  session: AuthSessionSnapshot;
  account: AccountInfo | null;
  loginModalOpen: boolean;
  verifying: boolean;
  setSession: (session: AuthSessionSnapshot) => void;
  setAccount: (account: AccountInfo | null) => void;
  setLoginModalOpen: (open: boolean) => void;
  setVerifying: (verifying: boolean) => void;
}

export const useAuthStore = create<AuthStoreState>((set) => ({
  session: DEFAULT_SESSION,
  account: null,
  loginModalOpen: false,
  verifying: false,
  setSession: (session) =>
    set({
      session,
      account: session.state === "logged_out" ? null : session.account,
    }),
  setAccount: (account) =>
    set((prev) => ({
      account,
      session: account
        ? { ...prev.session, account }
        : DEFAULT_SESSION,
    })),
  setLoginModalOpen: (loginModalOpen) => set({ loginModalOpen }),
  setVerifying: (verifying) => set({ verifying }),
}));
