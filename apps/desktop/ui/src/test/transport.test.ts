import { afterEach, expect, it, vi } from "vitest";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { buildSelection, locateRow, trackToPlayable } from "../components/TrackTable";
import { ipcPlayerPlayQueue, ipcPlayerSeek, startPlaybackTickStream, type PlaybackSnapshot, type Track } from "../lib/ipc";
import { acceptPlayback, awaitingPlayback, playbackSerial, refreshPlayback } from "../lib/transport";
import { latestTick } from "../lib/liveBus";
import { usePlayerStore } from "../store/playerStore";

const track: Track = {
  bvid: "BVfixture", aid: 1, title: "Test", owner_mid: 0, owner_name: "Test",
  cover_url: "", cover_hash: null, duration_sec: 60, page_count: 2, is_invalid: false,
  palette: null, updated_at: 0,
};
const parts = [17, 18].map((cid, i) => ({
  bvid: track.bvid, cid, page_num: i+1, part_title: "part " + cid, duration_sec: 60,
}));
const [a, b] = parts.map(p => trackToPlayable(track, p));
const snap = (request_id: number, current_track = b): PlaybackSnapshot => ({
  request_id, state: "playing", current_track, track_key: track.bvid + ":" + current_track.cid,
  position_ms: 6400, buffered_ms: 9000, duration_ms: 60000, quality: null, volume: 1, muted: false, error_message: null,
});

afterEach(() => { clearMocks(); vi.useRealTimers(); });

it("preserves the clicked parent index, unresolved explicit CID, segment identity and filtered order", () => {
  const split = { ...track, bvid: "seg_BVfixture_one", page_count: 1 };
  const list = [{ ...track, is_invalid: true }, track, split, track];
  const chosen = buildSelection(list, 3, [0,17,17,0], parts, parts[1]);
  expect(chosen.start).toBe(3);
  expect(chosen.tracks.map(t => [t.bvid, t.cid])).toEqual([
    [track.bvid,17], [split.bvid,17], [track.bvid,17], [track.bvid,18],
  ]);
  expect(buildSelection([track], 0, [19], parts).tracks[0].cid).toBe(19);
  expect(buildSelection([track], 0, [0], parts).tracks).toEqual([a,b]);
  expect(buildSelection([track], 0, [0]).tracks[0].cid).toBe(0);
});

it("locates exact rows before expanded children and generic parents, never another part", () => {
  const parent = { track, kind: "track" as const, key: "p", trackIndex: 0 };
  const rows = [parent, ...parts.map(part => ({ ...parent, part, key: String(part.cid), kind: "part" as const }))];
  expect(locateRow(rows, b, [0])).toBe(2);
  expect(locateRow([...rows,{ ...parent, trackIndex: 1 }], b, [0,18])).toBe(3);
  expect(locateRow([parent], b, [0])).toBe(0);
  expect(locateRow([parent], b, [17])).toBe(-1);
});

it("orders rapid selections and rejects late restores, stale events and old binary ticks until acknowledged", async () => {
  vi.useFakeTimers();
  let release!: () => void, restore!: () => void;
  const slow = new Promise<void>(r => {release = r;});
  const stale = new Promise<void>(r => {restore = r;});
  const calls: number[] = [];
  let tick!: { onmessage: (bytes: Uint8Array) => void };
  mockIPC(async (cmd, args) => {
    const data = args as {requestId: number; channel: typeof tick};
    if (cmd === "subscribe_playback_tick") tick = data.channel;
    if (cmd === "player_get_snapshot") { await stale; return snap(0,a); }
    if (cmd === "player_play_queue") {
      calls.push(data.requestId);
      if (calls.length === 1) await slow;
    }
  });
  const stop = startPlaybackTickStream();
  const read = refreshPlayback();
  const first = ipcPlayerPlayQueue([a,b],0);
  const second = ipcPlayerPlayQueue([a,b],1);
  const id = playbackSerial();
  await vi.advanceTimersByTimeAsync(1);
  expect(calls).toEqual([id-1]);
  acceptPlayback(snap(id-1,a));
  tick.onmessage(new Uint8Array(17));
  expect(latestTick.state).toBe(1);
  expect(usePlayerStore.getState().currentTrack).toEqual(b);
  release();
  await Promise.all([first,second]);
  expect(calls).toEqual([id-1,id]);
  acceptPlayback(snap(id));
  restore(); await read;
  expect(usePlayerStore.getState().currentTrack).toEqual(b);
  await ipcPlayerSeek(30000);
  acceptPlayback(snap(id));
  expect(latestTick.positionMs).toBe(30000);
  acceptPlayback({ ...snap(id+1), position_ms: 30000, state:"paused" });
  expect(awaitingPlayback()).toBe(false);
  expect(latestTick.state).toBe(3);
  stop();
});

it("retains the failed target for a real retry after IPC rejection", async () => {
  vi.useFakeTimers();
  const sent: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "player_play_queue") {
      sent.push((args as {startIndex:number}).startIndex);
      if (sent.length === 1) throw new Error("offline");
    }
  });
  await expect(ipcPlayerPlayQueue([a,b],1)).rejects.toThrow("offline");
  const failure = usePlayerStore.getState().transportError;
  expect(failure?.message).toContain("offline");
  failure!.retry();
  await vi.advanceTimersByTimeAsync(1);
  expect(sent).toEqual([1,1]);
  acceptPlayback(snap(playbackSerial()));
  expect(usePlayerStore.getState().transportError).toBeNull();
});
