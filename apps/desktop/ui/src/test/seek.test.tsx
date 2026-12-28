import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { PlayerDock } from "../components/PlayerDock";
import { usePlayerStore } from "../store/playerStore";
import { acceptPlayback, playbackSerial } from "../lib/transport";
import type { PlaybackSnapshot } from "../lib/ipc";

afterEach(() => { cleanup(); clearMocks(); });

function paused(id: string): PlaybackSnapshot {
  return {
    request_id: playbackSerial(), state: "paused", track_key: id + ":1",
    current_track: {
      bvid: id, cid: 1, title: id, owner_name: "Test", cover_hash: null, cover_url: "",
      part_title: null, aid: 1, duration_sec: 90, clip_segments: [{ start_ms: 20000, end_ms: 50000 }],
    },
    duration_ms: 90000, position_ms: 21000, buffered_ms: 90000, quality: null, error_message: null,
    volume: 1, muted: false,
  };
}

it("maps a split-track drag to source time and cancels stale drags", async () => {
  const calls: unknown[] = [];
  mockIPC((cmd, args) => { if (cmd === "player_seek") calls.push(args); });
  acceptPlayback(paused("seg_BVa_one"));
  const view = render(<PlayerDock />);
  const bar = screen.getByTitle("点击直接输入时间码跳转").nextElementSibling as HTMLElement;
  bar.setPointerCapture = vi.fn();
  bar.hasPointerCapture = () => false;
  const line = bar.firstElementChild!;
  vi.spyOn(line, "getBoundingClientRect").mockReturnValue(new DOMRect(0,0,200,5));
  const pointer = (type: string, clientX: number) =>
    fireEvent(bar, new MouseEvent("pointer" + type, {bubbles:true, button:0, clientX}));
  pointer("down", 50); pointer("move", 160); pointer("cancel", 160); pointer("up", 160);
  pointer("down", 60);
  usePlayerStore.getState().applySnapshot(paused("seg_BVa_two"));
  view.rerender(<PlayerDock />);
  pointer("up", 180);
  pointer("down", 30); pointer("move", 80); pointer("up", 100);
  await waitFor(() => expect(calls).toHaveLength(1));
  expect(calls[0]).toMatchObject({positionMs: 35000, expected: ["seg_BVa_two",1]});
  acceptPlayback(paused("seg_BVa_two"));
});
