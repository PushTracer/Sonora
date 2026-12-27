import { Dialog } from "./Dialog";
import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { AlertCircle, CheckCircle2, RefreshCw, Smartphone, X } from "lucide-react";
import {
  ipcAuthGetSession,
  ipcAuthQrCancel,
  ipcAuthQrGenerate,
  ipcAuthQrPoll,
  type QrSession,
} from "../lib/ipc";
import { SPRING_FLUID, SPRING_SNAPPY } from "../lib/motion";
import { useAuthStore } from "../store/authStore";

interface QrLoginModalProps {
  onSuccess: () => void;
}

type QrUiStatus = "loading" | "waiting" | "scanned" | "expired" | "success" | "error";

export function QrLoginModal({ onSuccess }: QrLoginModalProps) {
  const open = useAuthStore((s) => s.loginModalOpen);
  const setOpen = useAuthStore((s) => s.setLoginModalOpen);
  const setSession = useAuthStore((s) => s.setSession);

  const [qrSession, setQrSession] = useState<QrSession | null>(null);
  const [status, setStatus] = useState<QrUiStatus>("loading");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  // Monotonically increasing run ID guarantees zero overlapping polls and instant cancel on close.
  const runIdRef = useRef(0);
  const pollTimerRef = useRef<number | null>(null);
  const closeTimerRef = useRef<number | null>(null);

  const stopPolling = (cancelBackend: boolean) => {
    runIdRef.current += 1;
    if (pollTimerRef.current !== null) {
      window.clearTimeout(pollTimerRef.current);
      pollTimerRef.current = null;
    }
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
    if (cancelBackend) {
      void ipcAuthQrCancel();
    }
  };

  const scheduleNextPoll = (runId: number, qrcodeKey: string, delayMs: number) => {
    if (runIdRef.current !== runId) return;
    pollTimerRef.current = window.setTimeout(() => {
      void pollOnce(runId, qrcodeKey);
    }, delayMs);
  };

  const pollOnce = async (runId: number, qrcodeKey: string) => {
    if (runIdRef.current !== runId) return;
    try {
      const res = await ipcAuthQrPoll(qrcodeKey);
      if (runIdRef.current !== runId) return;

      if (res.status === "waiting") {
        setStatus("waiting");
        setErrorMsg(null);
        scheduleNextPoll(runId, qrcodeKey, 2000);
      } else if (res.status === "scanned") {
        setStatus("scanned");
        setErrorMsg(null);
        scheduleNextPoll(runId, qrcodeKey, 1500);
      } else if (res.status === "expired") {
        setStatus("expired");
        setErrorMsg("二维码已过期，请点击刷新重新生成");
      } else if (res.status === "cancelled") {
        return;
      } else if (res.status === "success") {
        setStatus("success");
        setErrorMsg(null);
        const latestSession = await ipcAuthGetSession();
        if (runIdRef.current !== runId) return;
        setSession(latestSession);
        closeTimerRef.current = window.setTimeout(() => {
          if (runIdRef.current !== runId) return;
          setOpen(false);
          onSuccess();
        }, 550);
      }
    } catch (err) {
      if (runIdRef.current !== runId) return;
      const msg =
        typeof err === "object" && err !== null && "message" in err
          ? String((err as { message: string }).message)
          : String(err);
      setErrorMsg(msg);
      // Retry sequentially with backoff only after previous call finishes (never overlapping).
      scheduleNextPoll(runId, qrcodeKey, 3000);
    }
  };

  const loadQr = async () => {
    stopPolling(true);
    const runId = runIdRef.current;
    setStatus("loading");
    setErrorMsg(null);
    setQrSession(null);

    try {
      const next = await ipcAuthQrGenerate();
      if (runIdRef.current !== runId) {
        void ipcAuthQrCancel();
        return;
      }
      setQrSession(next);
      setStatus("waiting");
      scheduleNextPoll(runId, next.qrcode_key, 1500);
    } catch (err) {
      if (runIdRef.current !== runId) return;
      setStatus("error");
      const msg =
        typeof err === "object" && err !== null && "message" in err
          ? String((err as { message: string }).message)
          : "无法生成二维码";
      setErrorMsg(msg);
    }
  };

  useEffect(() => {
    if (open) {
      void loadQr();
    } else {
      stopPolling(true);
    }
    return () => {
      stopPolling(true);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const handleClose = () => {
    stopPolling(true);
    setOpen(false);
  };

  return (
    <AnimatePresence>
      {open && (
        <Dialog label="扫码登录"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur-md"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          onClick={handleClose}
        >
          <motion.div
            className="glass-dock relative w-[360px] rounded-3xl p-7 text-center"
            style={{ background: "var(--surface-modal)" }}
            initial={{ opacity: 0, scale: 0.92, y: 12 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.94, y: 8 }}
            transition={SPRING_FLUID}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              onClick={handleClose}
              className="absolute right-4 top-4 rounded-full p-1.5 text-white/55 transition hover:bg-white/10 hover:text-white"
              aria-label="关闭登录窗口"
            >
              <X size={16} strokeWidth={1.75} />
            </button>

            <h2 className="text-lg font-semibold tracking-tight text-white">扫码登录哔哩哔哩</h2>
            <p className="mt-1 text-xs text-white/55">凭证仅保存在系统钥匙串，关闭窗口即自动取消轮询</p>

            <div className="mx-auto mt-6 flex h-[236px] w-[236px] items-center justify-center overflow-hidden rounded-2xl bg-white p-2 shadow-lg">
              {status === "loading" && (
                <RefreshCw className="animate-spin text-neutral-500" size={28} strokeWidth={1.75} />
              )}
              {status === "error" && (
                <button
                  type="button"
                  onClick={() => void loadQr()}
                  className="rounded-xl bg-neutral-900 px-4 py-2 text-xs font-medium text-white"
                >
                  点击重试
                </button>
              )}
              {qrSession && status !== "loading" && status !== "error" && (
                <div className="relative flex h-full w-full items-center justify-center">
                  <div
                    className={`h-full w-full [&>svg]:h-full [&>svg]:w-full transition-opacity ${
                      status === "scanned" || status === "expired" ? "opacity-20" : "opacity-100"
                    }`}
                    dangerouslySetInnerHTML={{ __html: qrSession.svg }}
                  />
                  {status === "scanned" && (
                    <motion.div
                      initial={{ scale: 0.85, opacity: 0 }}
                      animate={{ scale: 1, opacity: 1 }}
                      transition={SPRING_SNAPPY}
                      className="absolute inset-0 flex flex-col items-center justify-center text-neutral-900"
                    >
                      <Smartphone className="animate-pulse text-sky-600" size={34} strokeWidth={1.75} />
                      <span className="mt-2 text-xs font-semibold">请在手机上确认登录</span>
                    </motion.div>
                  )}
                  {status === "expired" && (
                    <motion.div
                      initial={{ scale: 0.85, opacity: 0 }}
                      animate={{ scale: 1, opacity: 1 }}
                      transition={SPRING_SNAPPY}
                      className="absolute inset-0 flex flex-col items-center justify-center text-neutral-900"
                    >
                      <AlertCircle className="text-amber-600" size={32} strokeWidth={1.75} />
                      <span className="mt-1.5 text-xs font-semibold">二维码已过期</span>
                      <button
                        type="button"
                        onClick={() => void loadQr()}
                        className="mt-2.5 inline-flex items-center gap-1 rounded-xl bg-neutral-900 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-neutral-800"
                      >
                        <RefreshCw size={12} />
                        重新获取
                      </button>
                    </motion.div>
                  )}
                  {status === "success" && (
                    <motion.div
                      initial={{ scale: 0.8, opacity: 0 }}
                      animate={{ scale: 1, opacity: 1 }}
                      transition={SPRING_SNAPPY}
                      className="absolute inset-0 flex flex-col items-center justify-center bg-white/95 text-emerald-600"
                    >
                      <CheckCircle2 size={42} strokeWidth={1.75} />
                      <span className="mt-2 text-sm font-semibold">登录成功</span>
                    </motion.div>
                  )}
                </div>
              )}
            </div>

            {errorMsg && <p className="mt-3 text-xs text-rose-300">{errorMsg}</p>}

            <div className="mt-5 flex items-center justify-center gap-3 text-xs text-white/55">
              <span>使用哔哩哔哩 App 扫一扫</span>
              <button
                type="button"
                onClick={() => void loadQr()}
                className="inline-flex items-center gap-1 rounded-full border border-white/15 px-2.5 py-1 text-white/75 transition hover:bg-white/10 hover:text-white"
              >
                <RefreshCw size={12} strokeWidth={1.75} />
                刷新
              </button>
            </div>
          </motion.div>
        </Dialog>
      )}
    </AnimatePresence>
  );
}
