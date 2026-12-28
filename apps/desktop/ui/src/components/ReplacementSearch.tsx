import {useEffect,useState} from "react";
import {ipcSearchBili,ipcSearchCancel,ipcPlayerPlayTrack,type Track} from "../lib/ipc";

export function ReplacementSearch({old,pick,report}:{old:{title:string;bvid:string;duration_sec?:number;owner_name?:string};pick:(s:string)=>void;report:(e:unknown)=>void}){
 const [matches,setMatches]=useState<Track[]|null>(null);
 useEffect(()=>{
   let active=true;
   void ipcSearchBili(old.title,1,"replacement").then(page=>{
     if(active)setMatches(page.items.filter(t=>!t.is_invalid && t.bvid!==old.bvid));
   }).catch(()=>{if(active)setMatches([])});
   return ()=>{active=false;void ipcSearchCancel("replacement")};
 },[old.title,old.bvid]);
 const score=(t:Track)=>(old.title===t.title?100:0)+(old.owner_name===t.owner_name?30:0)-Math.min(90,Math.abs(t.duration_sec-(old.duration_sec??t.duration_sec)));
 if(!matches?.length)return <p className="text-xs">{matches?"未取得候选，可手动填写来源":"正在按歌名查找…"}</p>;
 return <div className="max-h-40 overflow-auto text-xs">{matches.slice().sort((a,b)=>score(b)-score(a)).slice(0,6).map(t=>
 <div key={t.bvid} className="flex items-center gap-3 py-1">
   <span className="min-w-0 flex-1 truncate">{t.title} · {t.owner_name}<br/>
   {t.title===old.title?"同名":"标题搜索"}{t.owner_name===old.owner_name?" · 同 UP 主":""}
   {old.duration_sec?` · 时长差 ${t.duration_sec-old.duration_sec} 秒`:` · ${t.duration_sec} 秒`}</span>
   <button onClick={()=>void ipcPlayerPlayTrack({...t,cid:0,part_title:null,clip_segments:[]}).catch(report)}>试听</button>
   <button onClick={()=>pick(t.bvid)}>选用并对比</button>
 </div>)}</div>;
}
