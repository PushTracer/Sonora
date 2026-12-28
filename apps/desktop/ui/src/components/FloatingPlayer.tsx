import {useEffect,useRef,useState} from "react";
import {getCurrentWindow} from "@tauri-apps/api/window";
import {invoke} from "@tauri-apps/api/core";
import {Pause, Play, SkipBack, SkipForward, X} from "lucide-react";
import {ipcPlayerGetSnapshot,ipcPlayerNext,ipcPlayerPrev,ipcPlayerTogglePause,ipcWindowShowMain,
  startPlaybackTickStream,startSyncEventStream,type LyricsEntry,type PlaybackSnapshot} from "../lib/ipc";
import {readDesktop,saveDesktop,showFloating} from "../lib/desktop";
import {stateToCode} from "../lib/useTelemetry";
import {latestTick,publishTick,subscribeLiveTick} from "../lib/liveBus";
import {lyricIndexAt,parseLrcClient} from "../lib/lrc";
import {applyThemeToDocument, hydrateCachedTheme} from "../lib/themeRuntime";

const kind=location.hash==="#lyrics"?"lyrics":"mini";
export function FloatingPlayer(){
  const [snap,setSnap]=useState<PlaybackSnapshot|null>(null);
  const [locked,setLocked]=useState(readDesktop().locked);
  const lyric=useRef<HTMLDivElement>(null);
  const key=snap?.track_key;
  const [revision, refresh] = useState(0);
  useEffect(()=>{
    hydrateCachedTheme();
    let active=true;
    let changed=false;
    let currentKey: string | null = null;
    const apply = (snapshot: PlaybackSnapshot | null) => {
      if (snapshot && currentKey !== snapshot.track_key) {
        currentKey = snapshot.track_key;
        publishTick(snapshot.position_ms, snapshot.buffered_ms, stateToCode(snapshot.state));
      }
      setSnap(snapshot);
    };
    const stop=startSyncEventStream(event=>{
      if(event.kind==="playback_changed"){changed=true;apply(event.snapshot);}
      else if (event.kind === "lyrics_changed" && event.track_key === currentKey) refresh(n => n + 1);
      else if(event.kind==="theme_changed")applyThemeToDocument(event.theme,false);
    });
    void ipcPlayerGetSnapshot().then(v=>{if(active&&!changed)apply(v);});
    const sync=()=>setLocked(readDesktop().locked);
    window.addEventListener("storage",sync);
    return ()=>{active=false; stop();window.removeEventListener("storage",sync);};
  },[]);
  useEffect(()=>{
    if (kind === "lyrics") return startPlaybackTickStream();
  }, []);
  const track = snap?.current_track;
  const fallback = track?.title || "等待播放";
  useEffect(() => {
    if (kind !== "lyrics" || !key) return;
    let active = true;
    let unsubscribe = () => {};
    void invoke<LyricsEntry | null>("current_desktop_lyrics").then(entry => {
      if (!active || !entry || entry.track_key !== key) return;
      const lines = parseLrcClient(entry.content);
      let current: number | undefined;
      function update() {
        const i = lyricIndexAt(lines, latestTick.positionMs + (entry?.offset_ms ?? 0));
        if (i === current || !lyric.current) return;
        current = i;
        lyric.current.textContent = i < 0 ? fallback :
          [lines[i].text, lines[i].translation].filter(Boolean).join("\n");
      }
      update();
      unsubscribe = subscribeLiveTick(update);
    }).catch(() => {});
    return () => { active = false; unsubscribe(); };
  }, [key, revision, fallback]);
  const close=async()=>{saveDesktop({[kind]:false});try{await showFloating(kind,false);}catch{saveDesktop({[kind]:true});}};
  return <div className={"sonora-stage-dark flex h-screen select-none items-center gap-2 px-4 text-white " +
      (kind==="lyrics"&&locked?"bg-transparent":"floating-card")}
    onMouseDown={e=>{if(e.button===0 && !(e.target as Element).closest("button"))void getCurrentWindow().startDragging();}}>
    {kind==="mini"?<>
      <div className="min-w-0 flex-1 cursor-grab">
        <button className="block w-full truncate text-left text-sm font-semibold" onClick={()=>void ipcWindowShowMain()}>{track?.title||"打开 Sonora"}</button>
        <div className="mt-1 truncate text-xs text-white/75">{track?.owner_name||"等待播放"}</div>
      </div>
      <button aria-label="上一首" onClick={()=>void ipcPlayerPrev()}><SkipBack size={17}/></button>
      <button className="rounded-full bg-white p-2 text-slate-900" aria-label="播放或暂停" onClick={()=>void ipcPlayerTogglePause()}>
        {snap?.state==="playing"?<Pause size={18}/>:<Play size={18}/>}</button>
      <button aria-label="下一首" onClick={()=>void ipcPlayerNext()}><SkipForward size={17}/></button>
    </>:<div key={key} ref={lyric} className="min-w-0 flex-1 cursor-grab whitespace-pre-line text-center text-2xl font-semibold"
      style={{textShadow:"0 1px 4px black,0 0 9px black"}}>{fallback}</div>}
    {(kind==="mini"||!locked) && <button aria-label="关闭浮窗" className="p-1" onClick={()=>void close()}><X size={16}/></button>}
  </div>;
}
