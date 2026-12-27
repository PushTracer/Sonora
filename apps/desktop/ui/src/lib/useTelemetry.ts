import { useEffect } from "react";
import { usePlayerStore } from "../store/playerStore";
import { startPlaybackTickStream, startSpectrumStream, ipcPlayerGetSnapshot } from "./ipc";
import { publishTick, subscribeLiveTick } from "./liveBus";

export const stateToCode = (st: string) =>
  st === "buffering" ? 1 : st === "playing" ? 2 : st === "paused" ? 3 : st === "error" ? 4 : 0;

export function useTelemetry(windowHidden: boolean, nowPlayingOpen: boolean) {
  const applySnapshot = usePlayerStore((s) => s.applySnapshot);
  useEffect(() => {
    if (!windowHidden) return startPlaybackTickStream();
  }, [windowHidden]);
  useEffect(() => {
    if (nowPlayingOpen && !windowHidden) return startSpectrumStream();
  }, [windowHidden, nowPlayingOpen]);

  useEffect(() => {
    if (windowHidden) return;
    let lastTickTs = Date.now();
    let lastReconcileTs = 0;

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

    return () => { stopLiveWatch(); window.clearInterval(watchdogTimer); };
  }, [applySnapshot, windowHidden]);
}
