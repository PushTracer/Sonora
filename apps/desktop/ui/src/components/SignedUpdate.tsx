import {useEffect,useState} from "react";
import {invoke} from "@tauri-apps/api/core";
import {errMsg} from "../lib/format";

export function SignedUpdate({version}:{version:string}){
 const [supported,setSupported]=useState(false);
 const [size,setSize]=useState(0);
 const [busy,setBusy]=useState(false);
 const [error,setError]=useState("");
 useEffect(()=>{
   let active=true;
   void invoke<boolean>("update_supported").then(value=>{if(active)setSupported(value)}).catch(()=>{});
   return ()=>{active=false};
 },[]);
 async function prepare(){
   setBusy(true);setError("");
   try{setSize(await invoke<number>("update_prepare",{version}))}
   catch(e){setError(errMsg(e))}
   finally{setBusy(false)}
 }
 async function finish(confirm:boolean){
   setBusy(true);setError("");
   try{await invoke("update_finish",{version,confirm})}
   catch(e){setError(errMsg(e))}
   finally{setSize(0);setBusy(false)}
 }
 if(!supported)return <p className="mt-2 text-white/75">当前平台或便携版请从发布页下载。</p>;
 return <fieldset className="mt-2 space-y-2" disabled={busy}>
   {!size?<button className="rounded-lg bg-indigo-600 px-3 py-2" onClick={()=>void prepare()}>{busy?"正在下载并校验…":"下载并验证签名"}</button>:
   <><p>已验证 v{version} · {(size/1048576).toFixed(1)} MiB。安装前会保存播放队列并备份数据库，然后退出应用。安装完成后重新启动。</p>
   <div className="flex gap-3">
   <button className="rounded-lg bg-indigo-600 px-3 py-2" onClick={()=>void finish(true)}>确认安装并重启</button>
   <button onClick={()=>void finish(false)}>放弃此包</button></div></>}
   {error && <p role="alert" className="text-rose-200">{error}</p>}
 </fieldset>
}
