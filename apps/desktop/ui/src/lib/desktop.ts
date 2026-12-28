import { invoke } from "@tauri-apps/api/core";
import { isTauriEnv } from "./ipc";

export const desktopKey = "sonora.desktop.v1";
export const defaults = {mini:false, lyrics:false, locked:false, keys:["Ctrl+Alt+Space","","",""]};
export type DesktopPrefs = typeof defaults;
export function readDesktop():DesktopPrefs {
  try {
    const v=JSON.parse(localStorage.getItem(desktopKey) || "{}");
    return {mini:v.mini === true,lyrics:v.lyrics === true,locked:v.locked === true,
      keys:Array.isArray(v.keys) && v.keys.length===4 && v.keys.every((s:unknown)=>typeof s==="string") ? v.keys : defaults.keys};
  } catch {return defaults;}
}
export function showFloating(kind:"mini"|"lyrics", open:boolean, locked=false) {
  return invoke<void>("configure_floating",{kind,open,locked});
}
export const lyricsVisible = () => invoke<boolean>("desktop_lyrics_visible");

export async function toggleDesktopLyrics() {
  const open = !(await lyricsVisible());
  await showFloating("lyrics", open, readDesktop().locked);
  saveDesktop({ lyrics: open });
  return open;
}

export const setKeys = (keys:string[]) => invoke<void>("configure_hotkeys",{keys});
export function saveDesktop(patch:Partial<DesktopPrefs>){
  localStorage.setItem(desktopKey,JSON.stringify({...readDesktop(),...patch}));
  window.dispatchEvent(new Event("desktop-change"));
}
let started=false;
export let desktopError="";
export function restoreDesktop(){
  if (!isTauriEnv() || started) return;
  started=true;
  const prefs=readDesktop();
  const report=(e:unknown)=>{
    desktopError=String((e as {message?:string})?.message ?? e);
    window.dispatchEvent(new Event("desktop-change"));
  };
  void setKeys(prefs.keys).catch(report);
  for (const kind of ["mini","lyrics"] as const) if (prefs[kind])
    void showFloating(kind,true,prefs.locked).catch(e=>{saveDesktop({[kind]:false});report(e);});
}
