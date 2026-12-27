import { StrictMode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { deferred } from "../components/Deferred";
import { HistoryPanel } from "../components/HistoryPanel";
import { startPlaybackTickStream, startSpectrumStream, type PlaybackState, type AudioQualityPref } from "../lib/ipc";
import { latestTick, latestSpectrum } from "../lib/liveBus";
import { useTelemetry, stateToCode } from "../lib/useTelemetry";
import { formatMs, parseTimeMs } from "../lib/timecode";
import fixture from "./contract.json";

afterEach(() => { cleanup(); clearMocks(); });

it("loads once on demand, supports retry and keeps drafts after close", async () => {
  const load = vi.fn().mockRejectedValueOnce(Error("offline")).mockResolvedValue(() => <input aria-label="draft" />);
  const View = deferred(load);
  const page = render(<View enabled={false} />);
  expect(load).not.toHaveBeenCalled();
  page.rerender(<StrictMode><View enabled /></StrictMode>);
  fireEvent.click(await screen.findByText("重试"));
  const field = await screen.findByLabelText("draft");
  page.rerender(<StrictMode><View enabled={false} /></StrictMode>);
  expect(screen.getByLabelText("draft")).toBe(field);
  expect(load).toHaveBeenCalledTimes(2);
});

it("shares state and preference wire values with Rust", () => {
  const states: Record<PlaybackState, number> = { idle: 0, buffering: 1, playing: 2, paused: 3, error: 4 };
  const prefs: Record<AudioQualityPref, boolean> = { auto_max: true, lossless_only_fallback_hq: true, high_aac: true, data_saver: true };
  expect(Object.keys(states)).toEqual(fixture.states);
  expect(Object.keys(prefs)).toEqual(fixture.quality);
  expect(fixture.states.map(stateToCode)).toEqual(Object.values(states));
});

it("reads LE frames with offsets, acknowledges batches and discards late frames", async () => {
  const frames = new Map<string, { onmessage: (v: unknown) => void }>();
  const calls: string[] = [];
  mockIPC((cmd, args) => {
    calls.push(cmd);
    if (cmd.startsWith("subscribe")) frames.set(cmd, (args as {channel: { onmessage: (v: unknown) => void }}).channel);
  });
  const stop = startPlaybackTickStream();
  const stopFFT = startSpectrumStream();
  const tick = frames.get("subscribe_playback_tick")!;
  const fft = frames.get("subscribe_spectrum")!;
  tick.onmessage([1]);
  for (let i = 0; i < 7; i++) tick.onmessage(new Uint8Array([0, ...fixture.tick]).subarray(1));
  expect(latestTick).toEqual({ positionMs: 0x100000201, bufferedMs: 0x20304050607, state: 2 });
  expect(calls.filter(c => c === "stream_ack")).toHaveLength(1);
  fft.onmessage(fixture.bands);
  expect([...latestSpectrum]).toEqual(Array.from({length: 32}, (_, i) => i / 32));
  stop(); stop(); stopFFT();
  tick.onmessage(new Uint8Array(17));
  expect(latestTick.state).toBe(2);
  await waitFor(() => expect(calls.filter(c => c === "unsubscribe_stream")).toHaveLength(2));
});

it("stops FFT when the stage closes and stops ticks while hidden", async () => {
  const calls: string[] = [];
  mockIPC(cmd => { calls.push(cmd); });
  const hook = renderHook(([hidden, open]) => useTelemetry(hidden, open), {initialProps: [false, false]});
  expect(calls).toEqual(["subscribe_playback_tick"]);
  hook.rerender([false, true]);
  hook.rerender([false, false]);
  hook.rerender([true, false]);
  await waitFor(() => expect(calls).toEqual(["subscribe_playback_tick", "subscribe_spectrum", "unsubscribe_stream", "unsubscribe_stream"]));
  hook.rerender([false, false]);
  expect(calls.at(-1)).toBe("subscribe_playback_tick");
  hook.unmount();
  await waitFor(() => expect(calls.at(-1)).toBe("unsubscribe_stream"));
});

it("does not delete selected history when cancelled", async () => {
  const calls: string[] = [];
  mockIPC(cmd => {
    calls.push(cmd);
    return { entries: [{id: 4, title: "Track", played_at: 1}], total: 1, tracks: 1, owners: 1 };
  });
  render(<HistoryPanel onPlay={vi.fn()} />);
  fireEvent.click(await screen.findByLabelText("选择 Track"));
  fireEvent.click(screen.getByText("删除所选 (1)"));
  fireEvent.click(screen.getByText("取消"));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(calls).toHaveLength(1);
});

it("round trips tenths across hour boundaries and rejects malformed inputs", () => {
  for (const t of [0, 59900, 60000, 3600100]) expect(parseTimeMs(formatMs(t))).toBe(t);
  for (const t of ["", "-1", "1::2", "x", "1:2:3:4"]) expect(parseTimeMs(t)).toBeNull();
});
