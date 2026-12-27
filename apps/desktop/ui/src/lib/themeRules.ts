import { useEffect } from "react";
import { ipcThemeApply } from "./ipc";
import { useThemeStore } from "../store/themeStore";
import { useLibraryStore } from "../store/libraryStore";

export interface Rules {
  mode:"manual"|"system"|"clock";
  day:string; night:string; start:string; end:string;
  defaultId:string; library:Record<string,string>; favorites:string[];
}
const key="sonora.themeRules.v1";
export function readRules():Rules {
  const defaults:Rules={mode:"manual",day:"nordic-frost",night:"",start:"07:00",end:"19:00",defaultId:"",library:{},favorites:[]};
  try{
    const value={...defaults,...JSON.parse(localStorage.getItem(key)||"{}")};
    return value.library && Array.isArray(value.favorites)?value:defaults;
  }catch{return defaults;}
}
export function saveRules(rules:Rules){
  localStorage.setItem(key,JSON.stringify(rules));
  window.dispatchEvent(new Event("theme-rules"));
}
export function resolveRule(r:Rules, library:string|null,dark:boolean,time:string){
  if(library && r.library[library])return r.library[library];
  if(r.mode==="manual")return r.defaultId;
  const daylight=r.start<=r.end?time>=r.start&&time<r.end:time>=r.start||time<r.end;
  return ((r.mode==="system"?!dark:daylight)?r.day:r.night)||r.defaultId;
}
export function useThemeRules() {
  const id=useLibraryStore(s=>s.viewMode==="playlist"?s.selectedPlaylistId:null);
  const open=useThemeStore(s=>s.themeStudioOpen);
  const list=useThemeStore(s=>s.installedThemes);
  useEffect(()=>{
    if(open||list.length<2)return;
    const media=matchMedia("(prefers-color-scheme: dark)");
    let active=true, pending=false;
    const sync=async()=>{
      if(!active || pending)return;
      const r=readRules();
      const now=new Date();
      const target=resolveRule(r,id,media.matches,[now.getHours(),now.getMinutes()].map(v=>String(v).padStart(2,"0")).join(":"));
      const current=useThemeStore.getState();
      if(!target||current.activeTheme.id===target||!list.some(t=>t.id===target))return;
      pending=true;
      try{
        const applied=await ipcThemeApply(target);
        if(active)current.setActiveTheme(applied);
        else window.dispatchEvent(new Event("theme-rules"));
      }catch{ /* Retry on the next schedule check. */ }
      finally{pending=false;}
    };
    void sync();
    const timer=window.setInterval(sync,30000);
    media.addEventListener("change",sync);
    window.addEventListener("theme-rules",sync);
    return ()=>{active=false;clearInterval(timer);media.removeEventListener("change",sync);window.removeEventListener("theme-rules",sync);};
  },[id,list,open]);
}
