import {useState,useEffect} from "react";
import { desktopError, readDesktop, saveDesktop, setKeys, showFloating } from "../lib/desktop";
import { errMsg } from "../lib/format";

export function DesktopSettings(){
  const [prefs,setPrefs]=useState(readDesktop);
  const [keys,edit]=useState(prefs.keys);
  const [notice,report]=useState(desktopError);
  const [busy,setBusy]=useState(false);
  useEffect(()=>{
    const sync=()=>setPrefs(readDesktop());
    window.addEventListener("storage",sync);
    window.addEventListener("desktop-change",sync);
    return ()=>{window.removeEventListener("storage",sync);window.removeEventListener("desktop-change",sync);};
  },[]);
  async function apply(field:"mini"|"lyrics"|"locked"|"keys"){
    setBusy(true); report("");
    try {
      if (field==="keys"){
        await setKeys(keys);
        saveDesktop({keys});
        report("快捷键已生效");
      } else {
        const next={...prefs,[field]:!prefs[field]};
        const kind=field==="mini"?"mini":"lyrics";
        await showFloating(kind,next[kind],next.locked);
        saveDesktop({[field]:next[field]});
      }
    } catch(e){report(errMsg(e));}
    finally{setBusy(false);}
  }
  return <details className="glass-card rounded-xl p-3 text-xs">
    <summary className="cursor-pointer text-sm font-medium">桌面浮窗与快捷键</summary>
    <div className="my-3 flex flex-wrap gap-2">
      {(["mini","lyrics","locked"] as const).map((field,i)=>
        <button className="rounded-lg border border-white/20 px-3 py-2 aria-pressed:bg-indigo-500/40 disabled:opacity-40" key={field}
          aria-pressed={prefs[field]} disabled={busy || (field==="locked"&&!prefs.lyrics)}
          onClick={()=>void apply(field)}>{["迷你播放器","桌面歌词","锁定并穿透"][i]}</button>)}
    </div>
    <p className="mb-3 text-white/70">锁定后请在这里解锁。快捷键可输入 Ctrl+Alt+P 等组合，留空取消绑定。</p>
    {["显示或隐藏主窗口","播放或暂停","上一首","下一首"].map((label,i)=>
      <label key={label} className="mb-1.5 flex items-center justify-between">{label}
        <input value={keys[i]} maxLength={50} className="w-40 rounded-md bg-black/25 px-2 py-1"
          onChange={e=>edit(keys.map((s,j)=>j===i?e.target.value:s))}/></label>)}
    <button disabled={busy} className="mt-1 rounded-lg bg-indigo-600 px-3 py-2 text-white" onClick={()=>void apply("keys")}>保存快捷键</button>
    {notice && <p role="status" className="mt-2">{notice}</p>}
  </details>;
}
