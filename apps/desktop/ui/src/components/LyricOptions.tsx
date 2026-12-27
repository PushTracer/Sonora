import {useEffect,useState} from "react";
import {ipcLyricsPreferences,ipcSettingsGetAll} from "../lib/ipc";
import {errMsg} from "../lib/format";

const names:Record<string,string>={bili_cc:"视频字幕",lrclib:"LRCLIB",netease:"网易云"};
export const initialStyle={size:28,spacing:1.4,blur:3,smooth:true,translation:true,font:"inherit"};
export function loadStyle():typeof initialStyle {
  try{return {...initialStyle,...JSON.parse(localStorage.getItem("sonora.lyricStyle")||"{}")};}
  catch{return initialStyle;}
}

export function LyricOptions({trackKey, source, style, change}:{
  trackKey:string; source:string;style:typeof initialStyle;change:(style:typeof initialStyle)=>void
}){
  const [order,setOrder]=useState<string[]>([]);
  const [lock,setLock]=useState("");
  const [error,report]=useState("");
  const [ready,setReady]=useState(false);
  useEffect(()=>{
    let live=true;
    setReady(false);
    void ipcSettingsGetAll().then(p=>{
      if(!live)return;
      setOrder(p?.lyric_sources??Object.keys(names));
      setLock(p?.lyric_locks?.[trackKey]??"");
      setReady(true);
    }).catch(e=>report(errMsg(e)));
    return ()=>{live=false;};
  },[trackKey]);
  async function save(next:string[],value=lock){
    setReady(false);
    try{
      await ipcLyricsPreferences(next,[trackKey,value]);
      setOrder(next);setLock(value);report("");
    } catch(e){report(errMsg(e));}
    finally{setReady(true);}
  }
  const update=(patch:Partial<typeof style>)=>{
    const next={...style,...patch};change(next);
    localStorage.setItem("sonora.lyricStyle",JSON.stringify(next));
  };
  return <details className="relative text-xs text-white">
    <summary className="cursor-pointer rounded-xl bg-black/50 px-2 py-1">样式与来源{lock?" · 已锁定":""}</summary>
    <div className="absolute right-0 top-8 z-30 grid max-h-[55vh] w-64 gap-2 overflow-auto rounded-xl border border-white/20 bg-slate-950 p-4 shadow-xl">
      <label>字体 <select className="bg-slate-800" value={style.font} onChange={e=>update({font:e.target.value})}>
        <option value="inherit">系统默认</option><option value="Microsoft YaHei">微软雅黑</option><option value="serif">衬线</option><option value="monospace">等宽</option>
      </select></label>
      {(["size","spacing","blur"] as const).map((k,i)=><label key={k} className="flex justify-between">
        {["字号","行距","模糊"][i]} {style[k]}
        <input type="range" min={[16,1,0][i]} max={[48,2.5,6][i]} step={[1,0.1,0.5][i]} value={style[k]} onChange={e=>update({[k]:Number(e.target.value)})}/>
      </label>)}
      <label><input type="checkbox" checked={style.translation} onChange={()=>update({translation:!style.translation})}/> 显示译文</label>
      <label><input type="checkbox" checked={style.smooth} onChange={()=>update({smooth:!style.smooth})}/> 平滑滚动</label>
      <fieldset disabled={!ready} className="grid gap-2 border-t border-white/15 pt-2">
        <p>启用来源 · 同分时按顺序优先</p>
        {[...order,...Object.keys(names).filter(k=>!order.includes(k))].map((key,index)=>
          <div key={key} className="flex justify-between">
            <label><input type="checkbox" checked={order.includes(key)} onChange={()=>void save(order.includes(key)?order.filter(v=>v!==key):[...order,key])}/> {names[key]}</label>
            {index>0 && index<order.length && <button onClick={()=>{
              const next=[...order];next.splice(index,1);next.splice(index-1,0,key);void save(next);
            }}>上移</button>}
          </div>)}
        <button className="rounded-lg bg-indigo-600 p-2 disabled:opacity-50" disabled={!lock && !names[source]}
          onClick={()=>void save(order,lock?"":source)}>{lock?"解锁 "+names[lock]:"锁定本曲当前来源"}</button>
      </fieldset>
      {error && <p role="alert">{error}</p>}
    </div>
  </details>;
}
