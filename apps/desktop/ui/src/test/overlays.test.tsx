import { afterEach, expect, it } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { publishTick } from "../lib/liveBus";
import { readDesktop, saveDesktop } from "../lib/desktop";
import { TrayMenuApp } from "../components/TrayMenuApp";
import type { SyncEvent } from "../lib/ipc";

afterEach(() => {
  cleanup();
  clearMocks();
  localStorage.clear();
  location.hash = "";
});

it("queries native visibility, preserves lock and responds to an external close", async () => {
  let visible = true;
  let events!: {onmessage: (value: unknown) => void};
  const changes: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "subscribe_sync_events") events = (args as {channel: typeof events}).channel;
    if (cmd === "desktop_lyrics_visible") return visible;
    if (cmd === "configure_floating") {
      changes.push(args);
      visible = (args as {open:boolean}).open;
    }
  });
  saveDesktop({lyrics:false, locked:true});
  render(<TrayMenuApp />);
  fireEvent.click(await screen.findByText("隐藏桌面歌词"));
  fireEvent.click(await screen.findByText("显示桌面歌词"));
  await screen.findByText("隐藏桌面歌词");
  expect(changes).toEqual([false,true].map(open=>({kind:"lyrics",open,locked:true})));
  expect(readDesktop().lyrics).toBe(true);
  act(()=>events.onmessage({kind:"floating_changed",kind_name:"lyrics",open:false}));
  expect(screen.getByText("显示桌面歌词")).toBeTruthy();
  expect(screen.getByText("打开 Sonora")).toBeTruthy();
  expect(screen.getByText("彻底退出")).toBeTruthy();
});

it("uses the device tick through pause, buffering, offset changes, seeks and stale lyric responses", async () => {
  location.hash = "#lyrics";
  const {FloatingPlayer} = await import("../components/FloatingPlayer");
  let events!: {onmessage: (value: unknown) => void};
  const snapshot = (key: string) => ({
    track_key:key, current_track:{title:key}, position_ms:0, buffered_ms:0, state:"buffering"
  });
  let entry = {track_key:"A", content:"[00:01]First\n[00:02]Second", offset_ms:0};
  let resolveLate!: (v: typeof entry) => void;
  mockIPC((cmd,args) => {
    if (cmd === "subscribe_sync_events") events = (args as {channel: typeof events}).channel;
    if (cmd === "player_get_snapshot") return snapshot("A");
    if (cmd === "current_desktop_lyrics") {
      if (entry.track_key==="B") return new Promise<typeof entry>(r=>{resolveLate=r;});
      return entry;
    }
  });
  render(<FloatingPlayer />);
  await screen.findByText("A");
  await waitFor(()=>{publishTick(1100,9000,2);expect(screen.getByText("First")).toBeTruthy();});
  publishTick(1100,9999,3);
  publishTick(1100,9999,1);
  expect(screen.getByText("First")).toBeTruthy();
  entry = {...entry,offset_ms:900};
  act(()=>events.onmessage({kind:"lyrics_changed",track_key:"A"} satisfies SyncEvent));
  await screen.findByText("Second");
  publishTick(100,9999,3);
  expect(screen.getByText("First")).toBeTruthy();
  publishTick(2200,9999,2);
  expect(screen.getByText("Second")).toBeTruthy();
  entry = {...entry,track_key:"B"};
  act(()=>events.onmessage({kind:"playback_changed", snapshot:snapshot("B")}));
  await screen.findByText("B");
  entry = {track_key:"C",content:"[00:00]Current",offset_ms:0};
  act(()=>events.onmessage({kind:"playback_changed", snapshot:snapshot("C")}));
  await screen.findByText("Current");
  await act(async()=>resolveLate({track_key:"B",content:"[00:00]Stale",offset_ms:0}));
  publishTick(4000,0,2);
  expect(screen.getByText("Current")).toBeTruthy();
  expect(screen.queryByText("Stale")).toBeNull();
});
