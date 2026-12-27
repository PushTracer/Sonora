import { useLibraryStore } from "../store/libraryStore";
import type { ThemeManifest } from "../lib/ipc";
import type { Rules } from "../lib/themeRules";

export function ThemeSchedule({themes,rules,change}:{themes:ThemeManifest[];rules:Rules;change:(r:Rules)=>void}){
  const id=useLibraryStore(s=>s.viewMode==="playlist"?s.selectedPlaylistId:null);
  const options=themes.map(t=><option key={t.id} value={t.id}>{t.name}</option>);
  return <details className="mb-4 rounded-xl border border-white/15 p-3 text-xs">
    <summary className="cursor-pointer">自动切换与曲库主题</summary>
    <div className="mt-3 flex flex-wrap items-center gap-3 [&_select]:max-w-36 [&_select]:rounded [&_select]:bg-slate-800 [&_select]:p-1 [&_select]:text-white">
      <label>模式 <select value={rules.mode} onChange={e=>change({...rules,mode:e.target.value as Rules["mode"]})}>
        <option value="manual">手动</option><option value="system">跟随系统</option><option value="clock">定时</option>
      </select></label>
      {rules.mode!=="manual" && <>
        <label>日间 <select value={rules.day} onChange={e=>change({...rules,day:e.target.value})}>{options}</select></label>
        <label>夜间 <select value={rules.night} onChange={e=>change({...rules,night:e.target.value})}>{options}</select></label>
      </>}
      {rules.mode==="clock" && <>
        <label>日间开始 <input type="time" required value={rules.start} onChange={e=>e.target.value&&change({...rules,start:e.target.value})}/></label>
        <label>夜间开始 <input type="time" required value={rules.end} onChange={e=>e.target.value&&change({...rules,end:e.target.value})}/></label>
      </>}
      {id && <label>当前曲库优先 <select value={rules.library[id]||""} onChange={e=>change({...rules,library:{...rules.library,[id]:e.target.value}})}>
        <option value="">不指定</option>{options}
      </select></label>}
    </div>
  </details>;
}
