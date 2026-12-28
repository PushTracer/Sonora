import {useState} from "react";
import {invoke} from "@tauri-apps/api/core";
import {ipcPlayerPlayTrack,ipcVideoGetParts,type LocalPlaylist,type PlayableTrack,type TrackClipSegment} from "../lib/ipc";
import {markCuts,readShare,type Cut} from "../lib/cuts";
import {formatMs} from "../lib/timecode";

export function AlbumTools({track,segments,onAlbum,apply,report,locate}:{
  track:PlayableTrack; segments:TrackClipSegment[];onAlbum:(p:LocalPlaylist)=>void;
  apply:(segments:TrackClipSegment[])=>void;report:(e:unknown)=>void;locate:(ms:number)=>Promise<void>;
}){
  const [title,setTitle]=useState(track.title), [cuts,setCuts]=useState<Cut[]>([]);
  const [share,setShare]=useState(""), [review,setReview]=useState<TrackClipSegment[]>([]);
  const [files,setFiles]=useState<[string,string][]>([]);
  const [binding,setBinding]=useState("");
  const [busy,setBusy]=useState(false);
  const {bvid,cid}=track;
  async function run(task:()=>Promise<void>){
    setBusy(true);
    try{await task()}catch(e){report(e)}finally{setBusy(false)}
  }
  async function load(mode:string){
    const {parts}=await ipcVideoGetParts(bvid);
    const p=cid?parts.find(p=>p.cid===cid):parts[0];
    if(!p || p.duration_sec<=0)throw Error("找不到该分 P 的时长");
    const duration=p.duration_sec*1000;
    if(mode==="export" || mode==="review"){
      if(!cid && parts.length>1)throw Error("请在具体分 P 下分享或导入");
      const raw=mode==="export"?JSON.stringify({version:1,bvid,cid:p.cid,duration_ms:duration,segments},null,2):share;
      const verified=readShare(raw,bvid,p.cid,duration);
      if(mode==="export"){setShare(raw);setReview([])}else setReview(verified);
      return;
    }
    let items:Cut[];
    if(mode==="parts") items=parts.map(part=>({cid:part.cid,title:part.part_title||"P"+part.page_num,start_ms:0,end_ms:part.duration_sec*1000}));
    else if(mode==="manual") items=segments.map((s,i)=>({...s,cid:p.cid,title:title+" "+(i+1)}));
    else items=markCuts(await invoke<string>("album_marks",{bvid,cid:p.cid,subtitle:mode==="cc"}),p.cid,duration);
    if(items.length<1 || items.length>500)throw Error("没有可用标记或超过 500 段，请改用手工片段");
    setCuts(items);
  }
  function preview(c:Cut,end:boolean){
    const ms=end?Math.max(c.start_ms,c.end_ms-3000):c.start_ms;
    return c.cid===cid?locate(ms):ipcPlayerPlayTrack({...track,cid:c.cid,clip_segments:[]},ms);
  }
  return <details className="my-3 rounded-xl bg-white/5 p-3 text-xs">
    <summary className="cursor-pointer">拆成专辑 · 分享时间码 · 离线备用</summary>
    <fieldset disabled={busy} className="mt-3 space-y-3 disabled:opacity-60">
      <div className="flex flex-wrap gap-3 text-indigo-200">
        {Object.entries({manual:"使用下方手工片段",parts:"全部分 P",chapter:"读取章节",cc:"读取字幕"}).map(([k,v])=>
          <button key={k} onClick={()=>void run(()=>load(k))}>{v}</button>)}
      </div>
      {cuts.length>0 && <>
        <div className="flex gap-3"><input aria-label="专辑名" className="flex-1 rounded bg-black/20 p-2" value={title} onChange={e=>setTitle(e.target.value)}/>
          <button onClick={()=>setCuts(cuts.map((c,i)=>({...c,title:title+" "+String(i+1).padStart(2,"0")})))}>批量编号</button></div>
        <div className="max-h-44 space-y-1 overflow-y-auto">{cuts.map((c,i)=><div key={i} className="flex items-center gap-2">
          <input aria-label={"曲目 "+(i+1)} className="min-w-0 flex-1 rounded bg-black/20 p-1" value={c.title} onChange={e=>setCuts(cuts.map((a,j)=>i===j?{...a,title:e.target.value}:a))}/>
          <button onClick={()=>void run(()=>preview(c,false))}>试听 {formatMs(c.start_ms)}</button>
          <button onClick={()=>void run(()=>preview(c,true))}>尾段 {formatMs(c.end_ms)}</button>
          <button onClick={()=>setCuts(cuts.filter((_,j)=>j!==i))}>移除</button></div>)}</div>
        <button className="rounded-lg bg-indigo-600 px-3 py-2" onClick={()=>void run(async()=>onAlbum(await invoke<LocalPlaylist>("split_album",{bvid,title,cuts})))}>创建专辑并加入自建曲库 · {cuts.length} 首</button>
      </>}
      <div className="flex flex-wrap items-center gap-2">
        <button onClick={()=>void run(async()=>{
          const list=await invoke<[string,string][]>("offline_choices");
          setFiles(list);setBinding(list.length?"":"请先在导入窗口扫描本地目录");
        })}>设置离线备用音频</button>
        {!!files.length && <select aria-label="离线备用音频" className="max-w-60 bg-slate-900 p-1" value="" onChange={e=>{
          const value=e.target.value;
          void run(async()=>{
            const part=cid || (await ipcVideoGetParts(bvid)).parts[0]?.cid;
            if(!part)throw Error("未能确定分 P");
            await invoke("link_offline",{bvid,cid:part,local:value==="remove"?null:value});
            setBinding(value==="remove"?"已取消备用":"已关联 "+files.find(f=>f[0]===value)?.[1]);
          });
        }}><option value="" disabled>选择同版本本地文件</option><option value="remove">取消关联</option>
        {files.map(([id,name])=><option key={id} value={id}>{name}</option>)}</select>}
        {binding}
      </div>
      <textarea aria-label="分享时间码" placeholder="在这里粘贴分享 JSON，或导出后全选复制" className="block w-full rounded-lg bg-black/20 p-2" value={share} onChange={e=>{setShare(e.target.value);setReview([])}}/>
      <div className="flex gap-4"><button onClick={()=>void run(()=>load("export"))}>导出到文本框</button>
        <button disabled={!share} onClick={()=>void run(()=>load("review"))}>校验并预览</button></div>
      {!!review.length && <><p className="max-h-24 overflow-auto">{review.map(s=>formatMs(s.start_ms)+" → "+formatMs(s.end_ms)).join(" · ")}</p>
        <button onClick={()=>{apply(review);setReview([])}}>应用到草稿，保存后生效</button></>}
    </fieldset>
  </details>
}
