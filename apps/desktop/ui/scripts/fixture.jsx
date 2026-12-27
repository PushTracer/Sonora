import { createRoot } from "react-dom/client";
import { mockIPC } from "@tauri-apps/api/mocks";
import { QueueDrawer } from "../src/components/QueueDrawer";
import { NowPlaying } from "../src/components/NowPlaying";
import { usePlayerStore } from "../src/store/playerStore";
import { publishTick } from "../src/lib/liveBus";
import "../src/styles/tokens.css";

const items = Array.from({length: 10000}, (_,cid) => ({
  bvid: "BV1TEST", cid, title: "Track "+cid, owner_name: "Artist", cover_hash: null, duration_sec: 240,
}));
mockIPC(cmd => cmd === "lyrics_get" ? {
  source:"manual", offset_ms:0,
  content: Array.from({length:60}, (_,i)=>"[00:"+String(i).padStart(2,"0")+".00]Line "+i).join("\n"),
} : null);
usePlayerStore.setState({
  currentTrack: items[1], state: "playing", durationMs:240000,
  queueOpen:true, queue:{items,current_index:1,mode:"sequential"},
});
window.showStage = () => {
  usePlayerStore.setState({queueOpen:false, nowPlayingOpen:true});
  let time = 0;
  setInterval(() => publishTick(time += 50, 60000, 2), 50);
};
createRoot(document.getElementById("root")).render(<><QueueDrawer/><NowPlaying/></>);
