import { useEffect } from "react";
import { usePlayerStore } from "../store/playerStore";
import { startPlaybackTickStream, startSpectrumStream } from "./ipc";
import { subscribeLiveTick } from "./liveBus";
import { awaitingPlayback, refreshPlayback, stateToCode } from "./transport";
export { stateToCode } from "./transport";

export function useTelemetry(windowHidden: boolean, nowPlayingOpen: boolean) {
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
      if (!awaitingPlayback() && frame.state !== storeCode) {
        const now = Date.now();
        if (now - lastReconcileTs > 350) {
          lastReconcileTs = now;
          void refreshPlayback().catch(() => {});
        }
      }
    });

    const watchdogTimer = window.setInterval(() => {
      if (document.hidden) return;
      const curState = usePlayerStore.getState().state;
      if (!awaitingPlayback() && curState !== "playing" && curState !== "buffering") return;
      if (Date.now() - lastTickTs > 1500) {
        void refreshPlayback().catch(() => {});
      }
    }, 1000);

    return () => { stopLiveWatch(); window.clearInterval(watchdogTimer); };
  }, [windowHidden]);
}
