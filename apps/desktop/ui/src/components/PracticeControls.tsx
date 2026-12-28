import { seekFromControl } from "../lib/transport";
import { useEffect, useRef, useState } from "react";
import { Timer } from "lucide-react";
import { ipcPracticeLoop, ipcSleepTimer } from "../lib/ipc";
import { latestTick } from "../lib/liveBus";
import { formatMs } from "../lib/timecode";
import type { timeline } from "../lib/timeline";
import { usePlayerStore } from "../store/playerStore";
import { errMsg } from "../lib/format";

export function PracticeControls({ clock, clipped, toggle }: {
  clock: ReturnType<typeof timeline>; clipped: boolean; toggle: () => void;
}) {
  const track = usePlayerStore(s => s.currentTrack);
  const playing = usePlayerStore(s => s.state === "playing");
  const [open, setOpen] = useState(false);
  const [a, setA] = useState<number | null>(null);
  const [b, setB] = useState<number | null>(null);
  const [until, setUntil] = useState<number | null>(null);
  const [error, setError] = useState("");
  const box = useRef<HTMLDivElement>(null);
  const key = JSON.stringify([track?.bvid,track?.cid,track?.clip_segments]);
  useEffect(() => {
    const reset = () => { setA(null); setB(null); setOpen(false); };
    window.addEventListener("sonora:editing-clips", reset);
    return () => window.removeEventListener("sonora:editing-clips", reset);
  }, []);
  useEffect(() => { setA(null); setB(null); setError(""); }, [key]);
  useEffect(() => {
    if (!until) return;
    const id = window.setTimeout(() => setUntil(null), Math.max(0, until-Date.now()));
    return () => window.clearTimeout(id);
  }, [until]);
  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => { if (!box.current?.contains(e.target as Node)) setOpen(false); };
    const escape = (e: KeyboardEvent) => { if (e.key === "Escape") setOpen(false); };
    window.addEventListener("pointerdown", outside);
    window.addEventListener("keydown", escape);
    return () => { window.removeEventListener("pointerdown", outside); window.removeEventListener("keydown", escape); };
  }, [open]);
  async function mark() {
    if (!track) return;
    const ms = latestTick.positionMs;
    setError("");
    try {
      if (b !== null) {
        await ipcPracticeLoop(track, null);
        setA(null); setB(null);
      } else if (!clock.valid(ms)) setError("请在保留片段内标记");
      else if (a === null) setA(ms);
      else if (clock.elapsed(ms) - clock.elapsed(a) < 500) setError("B 点需在 A 点至少半秒之后");
      else {
        await ipcPracticeLoop(track, [a,ms]);
        setB(ms);
      }
    } catch (e) { setError(errMsg(e)); }
  }
  const button = "rounded-lg px-2 py-1.5 hover:bg-white/10 disabled:opacity-40";
  return <div ref={box} className="relative">
    <button type="button" aria-expanded={open} title="循环与睡眠定时" aria-label="循环与睡眠定时"
      className={button + (a !== null || until ? " text-indigo-300" : " text-white/65")} onClick={() => setOpen(!open)}>
      <Timer size={15}/>
    </button>
    {open && <section className="sonora-stage-dark glass-dock absolute bottom-11 left-1/2 z-40 w-64 -translate-x-1/2 rounded-2xl bg-slate-950/95 p-3 text-xs text-white shadow-xl">
      <div className="flex justify-between">
        {[-10,10].map(delta => <button key={delta} className={button} disabled={!track}
          onClick={() => seekFromControl(clock.skip(latestTick.positionMs, delta*1000))}>
          {delta < 0 ? "后退" : "快进"} 10 秒</button>)}
      </div>
      {!!track?.clip_segments?.length && !track.bvid.startsWith("seg_") && <button className={button} onClick={toggle}>
        时间轴 · {clipped ? "剪辑时长" : "原始时长"}（切换）</button>}
      <div className="mt-2 border-t border-white/15 pt-2">
        <div className="px-2 text-white/70">A {a === null ? "—" : formatMs(a)} · B {b === null ? "—" : formatMs(b)}</div>
        <button className={button} disabled={!playing && b === null} onClick={() => void mark()}>
          {a === null ? "标记 A 点" : b === null ? "标记 B 点并循环" : "关闭 A-B 循环"}</button>
        {a !== null && b === null && <button className={button} onClick={() => { setA(null); setError(""); }}>重置</button>}
      </div>
      <div className="mt-2 border-t border-white/15 pt-2">
        <div className="px-2 text-white/70">{until ? new Date(until).toLocaleTimeString() + " 暂停" : "睡眠定时 · 分钟"}</div>
        {[15,30,45,60,0].map(m => <button key={m} className={button}
          onClick={() => void ipcSleepTimer(m || null).then(() => {
            setUntil(m ? Date.now()+60000*m : null); setError("");
          }).catch(e => setError(errMsg(e)))}>{m || "关闭"}</button>)}
      </div>
      {error && <p className="p-2 text-rose-200" role="alert">{error}</p>}
    </section>}
  </div>;
}
