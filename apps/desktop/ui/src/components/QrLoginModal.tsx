import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { CheckCircle2, RefreshCw, Smartphone, X } from "lucide-react";
import { ipcAuthQrGenerate, ipcAuthQrPoll, type QrSession } from "../lib/ipc";
import { SPRING_FLUID, SPRING_SNAPPY } from "../lib/motion";
import { useAuthStore } from "../store/authStore";

interface QrLoginModalProps {
  onSuccess: () => void;
}

export function QrLoginModal({ onSuccess }: QrLoginModalProps) {
  const open = useAuthStore((s) => s.loginModalOpen);
  const setOpen = useAuthStore((s) => s.setLoginModalOpen);
  const setAccount = useAuthStore((s) => s.setAccount);

  const [session, setSession] = useState<QrSession | null>(null);
  const [status, setStatus] = useState<"loading" | "waiting" | "scanned" | "success" | "error">("loading");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const timerRef = useRef<number | null>(null);

  const clearTimer = () => {
    if (timerRef.current !== null) {
      window.clearInterval(timerRef.current);
      timerRef.current = null;
    }
  };

  const loadQr = async () => {
    clearTimer();
    setStatus("loading");
    setErrorMsg(null);
    try {
      const next = await ipcAuthQrGenerate();
      setSession(next);
      setStatus("waiting");

      timerRef.current = window.setInterval(async () => {
        try {
          const res = await ipcAuthQrPoll(next.qrcode_key);
          if (res.status === "waiting") {
            setStatus("waiting");
          } else if (res.status === "scanned") {
            setStatus("scanned");
          } else if (res.status === "expired") {
            void loadQr();
          } else if (res.status === "success") {
            clearTimer();
            setStatus("success");
            setAccount(res.account);
            window.setTimeout(() => {
              setOpen(false);
              onSuccess();
            }, 600);
          }
        } catch (err) {
          setErrorMsg(err instanceof Error ? err.message : String(err));
        }
      }, 2000);
    } catch (err) {
      setStatus("error");
      setErrorMsg(err instanceof Error ? err.message : "无法生成二维码");
    }
  };

  useEffect(() => {
    if (open) {
      void loadQr();
    } else {
      clearTimer();
    }
    return clearTimer;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur-md"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          onClick={() => setOpen(false)}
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
              onClick={() => setOpen(false)}
              className="absolute right-4 top-4 rounded-full p-1.5 text-white/55 transition hover:bg-white/10 hover:text-white"
              aria-label="关闭登录窗口"
            >
              <X size={16} strokeWidth={1.75} />
            </button>

            <h2 className="text-lg font-semibold tracking-tight text-white">扫码登录哔哩哔哩</h2>
            <p className="mt-1 text-xs text-white/55">凭证仅保存在系统钥匙串，不会写入前端或数据库</p>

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
              {session && status !== "loading" && status !== "error" && (
                <div className="relative flex h-full w-full items-center justify-center">
                  <div
                    className={`h-full w-full [&>svg]:h-full [&>svg]:w-full transition-opacity ${
                      status === "scanned" ? "opacity-25" : "opacity-100"
                    }`}
                    dangerouslySetInnerHTML={{ __html: session.svg }}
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
        </motion.div>
      )}
    </AnimatePresence>
  );
}
