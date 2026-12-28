import { invoke } from "@tauri-apps/api/core";
import type { PlaybackSnapshot, PlayableTrack, QueueSnapshot } from "./ipc";
import { publishTick } from "./liveBus";
import { usePlayerStore } from "../store/playerStore";
import { errMsg } from "./format";

export const stateToCode = (st: string) =>
  st === "buffering" ? 1 : st === "playing" ? 2 : st === "paused" ? 3 : st === "error" ? 4 : 0;

// Serialize IPC submission only. Stream resolution stays cancellable on the worker.
let tail = Promise.resolve();
let serial = Date.now() * 1000;
let pending = 0;
let confirmed = 0;
let revision = 0;
let queueRevision = 0;

export function ordered(command: string, args?: Record<string, unknown>) {
  if (["player_next", "player_prev", "player_clear_queue", "player_retry"].includes(command)) serial++;
  const sent = tail.then(() => invoke<void>(command, args));
  tail = sent.catch(() => {});
  return sent;
}

export const awaitingPlayback = () => pending !== 0;
export const playbackSerial = () => serial;

export function acceptPlayback(snap: PlaybackSnapshot) {
  const id = snap.request_id ?? 0;
  if ((pending && id !== pending) || id < confirmed) return;
  serial = Math.max(serial, id);
  confirmed = id;
  pending = 0;
  revision++;
  usePlayerStore.getState().applySnapshot(snap);
  publishTick(snap.position_ms, snap.buffered_ms, stateToCode(snap.state));
}

export async function refreshPlayback() {
  const version = revision;
  const snap = await invoke<PlaybackSnapshot>("player_get_snapshot");
  if (snap && version === revision) acceptPlayback(snap);
}

export function acceptQueue(queue: QueueSnapshot) {
  queueRevision++;
  usePlayerStore.getState().setQueue(queue);
}

export async function refreshQueue() {
  const version = queueRevision;
  const queue = await invoke<QueueSnapshot>("player_get_queue");
  if (queue && version === queueRevision) acceptQueue(queue);
}

type Selection = {
  command: string;
  args: Record<string, unknown>;
  track?: PlayableTrack;
  position?: number;
};

export async function selectPlayback(selection: Selection) {
  const { command, args, track, position = 0 } = selection;
  const id = ++serial;
  pending = id;
  revision++;
  const store = usePlayerStore.getState();
  usePlayerStore.setState({ transportError: null });
  if (track) store.setOptimisticBuffering(track);
  publishTick(position, 0, 1);
  try {
    await ordered(command, { ...args, requestId: id });
    if (pending !== id) return;
    // Reconcile even when a discrete event was lost while the window was hidden.
    window.setTimeout(() => {
      if (pending === id) void refreshPlayback().catch(() => {});
    }, 500);
  } catch (err) {
    if (pending !== id) return;
    pending = 0;
    const retry = () => { void selectPlayback(selection).catch(() => {}); };
    usePlayerStore.setState({ transportError: { message: "跳转失败 · " + errMsg(err), retry } });
    await refreshPlayback().catch(() => {
      if (id === serial) usePlayerStore.setState({ state: "error", errorMessage: errMsg(err) });
    });
    throw err;
  }
}

export function seekPlayback(positionMs: number) {
  const track = usePlayerStore.getState().currentTrack;
  const position = Math.max(0, Math.round(positionMs));
  return selectPlayback({
    command: "player_seek",
    args: { positionMs: position, expected: track ? [track.bvid, track.cid] : null },
    position,
  });
}

// Fire-and-forget controls render failures through the shared retry banner.
export function seekFromControl(positionMs: number) {
  void seekPlayback(positionMs).catch(() => {});
}
