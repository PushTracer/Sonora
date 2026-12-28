import {useState} from "react";
import {invoke} from "@tauri-apps/api/core";
import {summary,type Listen} from "../lib/report";
import {errMsg} from "../lib/format";
const duration=(us:number)=>Math.floor(us/60000000)+" 分 "+Math.floor(us/1000000%60)+" 秒";
export function ListeningReport(){
 const [year,setYear]=useState(new Date().getFullYear());
 const [data,setData]=useState<ReturnType<typeof summary>>();
 const [busy,setBusy]=useState(false),[confirm,setConfirm]=useState(false),[error,setError]=useState("");
 async function load(clear=false){
   setBusy(true);setError("");setConfirm(false);
   try{
     const rows=await invoke<Listen[]>("listening_report",{start:new Date(year,0,1).getTime()/1000,end:new Date(year+1,0,1).getTime()/1000,clear});
     setData(summary(rows));
   }catch(e){setError(errMsg(e))}finally{setBusy(false)}
 }
 function download(){
   const blob=new Blob([JSON.stringify({year,timeZone:Intl.DateTimeFormat().resolvedOptions().timeZone,unit:"microseconds",...data},null,2)],{type:"application/json"});
   const link=document.createElement("a");link.href=URL.createObjectURL(blob);link.download="Sonora-"+year+".json";link.click();
   setTimeout(()=>URL.revokeObjectURL(link.href),5000);
 }
 return <details className="shrink-0 rounded-xl bg-white/5 px-3 py-2">
   <summary className="cursor-pointer">年度听歌报告</summary>
   <fieldset disabled={busy} className="mt-2 max-h-56 space-y-2 overflow-auto">
     <div className="flex items-center gap-3"><button onClick={()=>{setYear(year-1);setData(undefined);setConfirm(false)}}>上一年</button>
       {year}<button disabled={year>=new Date().getFullYear()} onClick={()=>{setYear(year+1);setData(undefined);setConfirm(false)}}>下一年</button>
       <button className="text-indigo-200" onClick={()=>void load()}>生成报告</button>
       {data && <><button onClick={download}>导出 JSON</button><button onClick={()=>setConfirm(true)}>清除此年统计</button></>}
     </div>
     {confirm && <div className="flex gap-3">仅删除 {year} 年听歌时长，保留播放历史。<button onClick={()=>void load(true)}>确认清除</button><button onClick={()=>setConfirm(false)}>取消</button></div>}
     {error && <p role="alert">{error}</p>}
     {data && (data.total===0?<p>这一年还没有听歌时长记录。</p>:<>
       <p>共听 {duration(data.total)} · {data.tracks.length} 首 · 最常听歌的时段为 {data.hours.indexOf(Math.max(...data.hours))} 点</p>
       <div className="flex h-16 items-end gap-1">{data.months.map((n,i)=><div className="flex-1 text-center" key={i} title={duration(n)}><div className="mb-1 rounded-t bg-indigo-400" style={{height:42*n/Math.max(...data.months)}}/>{i+1}月</div>)}</div>
       <div className="grid grid-cols-2 gap-4"><div>常听曲目{data.tracks.slice(0,5).map((t,i)=><p className="truncate" key={i}>{duration(t.us)} · {t.title}</p>)}</div>
       <div>歌手 / UP 主{data.artists.slice(0,5).map(([a,n])=><p className="truncate" key={a}>{duration(n)} · {a}</p>)}</div></div>
     </>)}
     <p>按当前时区汇总，从此版本开始统计实际播放时长。</p>
   </fieldset>
 </details>
}
