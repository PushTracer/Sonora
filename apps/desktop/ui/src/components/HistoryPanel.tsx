import {ListeningReport} from "./ListeningReport";
import { Feedback } from "./Dialog";
import { useEffect, useState } from "react";
import { ChevronLeft, ChevronRight, Play, RefreshCw, Search } from "lucide-react";
import { ipcHistoryPage, ipcHistoryDelete, type HistoryPage, type PlayHistoryEntry } from "../lib/ipc";

const action = "rounded-lg px-2.5 py-1.5 transition hover:bg-white/10 disabled:opacity-35 disabled:cursor-default";
const date = new Intl.DateTimeFormat("zh-CN", { dateStyle: "short", timeStyle: "short" });
import { errMsg as describe } from "../lib/format";

export function HistoryPanel({ onPlay }: { onPlay: (entry: PlayHistoryEntry) => void }) {
  const [term, setTerm] = useState("");
  const [query, setQuery] = useState({ search: "", page: 1, throughId: null as number | null });
  const [data, setData] = useState<HistoryPage | null>(null);
  const [selected, setSelected] = useState<number[]>([]);
  const [confirm, setConfirm] = useState<"selected" | "all" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  function refresh(search = term.trim()) {
    setQuery({ search, page: 1, throughId: null });
  }

  useEffect(() => {
    let active = true;
    setData(null);
    setSelected([]);
    setConfirm(null);
    setError("");
    ipcHistoryPage(query.search, query.page, query.throughId)
      .then((result) => { if (active) setData(result); })
      .catch((e) => { if (active) setError(describe(e)); });
    return () => { active = false; };
  }, [query]);

  async function remove() {
    if (!data || !confirm || busy) return;
    const all = confirm === "all";
    setBusy(true);
    setError("");
    try {
      await ipcHistoryDelete(all ? [] : selected, all, data.through_id);
      setQuery({ ...query, page: all ? 1 : data.page, throughId: null });
    } catch (e) { setError(describe(e)); }
    finally { setBusy(false); setConfirm(null); }
  }

  function go(page: number) {
    if (data) setQuery({ ...query, page, throughId: data.through_id });
  }

  const locked = busy || !!confirm;
  return (
    <section className="flex min-h-0 flex-1 flex-col gap-3 text-xs text-white/75">
      <ListeningReport/>
      <form className="flex flex-wrap items-center gap-2" onSubmit={(e) => {
        e.preventDefault();
        if (!locked) refresh();
      }}>
        <label className="flex min-w-44 flex-1 items-center gap-2 rounded-xl border border-white/10 bg-black/10 px-3 py-2">
          <Search size={14} className="text-indigo-300" />
          <input aria-label="搜索播放历史" placeholder="曲名、UP 主或 BV 号" maxLength={240}
            className="min-w-0 flex-1 bg-transparent outline-none" value={term} disabled={locked}
            onChange={(e) => setTerm(e.target.value)} />
        </label>
        <button className={action} disabled={locked}>搜索历史</button>
        {(term || query.search) && <button type="button" disabled={locked} className={action}
          onClick={() => { setTerm(""); refresh(""); }}>重置</button>}
        <button type="button" aria-label="刷新最近播放" className={action} disabled={locked}
          onClick={() => refresh(query.search)}><RefreshCw size={14} /></button>
      </form>
      {error && <Feedback kind="error" retry={() => refresh(query.search)}>{error}</Feedback>}
      {!data && !error && <Feedback kind="loading">正在读取播放历史…</Feedback>}
      {data && <>
        <div className="flex flex-wrap items-center gap-1">
          <span role="status" className="mr-auto tabular-nums text-white/55">
            {query.search && "匹配 "}{data.total} 次播放 · {data.tracks} 首曲目 · {data.owners} 个 UP 主名称
          </span>
          <button className={action} disabled={locked || !data.total}
            onClick={() => setSelected(selected.length === data.entries.length ? [] : data.entries.map((h) => h.id))}>
            {selected.length && selected.length === data.entries.length ? "取消全选" : "全选本页"}
          </button>
          <button className={action} disabled={locked || !selected.length}
            onClick={() => setConfirm("selected")}>删除所选 ({selected.length})</button>
          {!query.search && <button disabled={locked || !data.total} className={action + " text-rose-200"}
            onClick={() => setConfirm("all")}>清空全部历史</button>}
        </div>
        {confirm && <div role="alert" className="flex flex-wrap items-center gap-2 rounded-xl bg-rose-500/10 p-3 text-rose-100">
          <span className="flex-1 leading-relaxed">将永久删除{confirm === "all" ? "全部 " + data.total : "所选 " + selected.length} 条记录并更新播放次数。曲库、收藏、歌词和剪辑会保留。</span>
          <button disabled={busy} className={action} onClick={() => setConfirm(null)}>取消</button>
          <button disabled={busy} className={action + " bg-rose-500/30"} onClick={() => void remove()}>确认删除</button>
        </div>}
        <div className="min-h-0 flex-1 space-y-1.5 overflow-y-auto pr-1">
          {!data.total && <Feedback kind="empty">{query.search ? "没有匹配的记录" : "暂无播放历史"}</Feedback>}
          {data.entries.map((h) => (
            <div key={h.id} className="glass-card flex items-center gap-3 rounded-xl px-3.5">
              <input type="checkbox" aria-label={"选择 " + h.title} className="accent-indigo-400" disabled={locked}
                checked={selected.includes(h.id)} onChange={(e) => setSelected(e.target.checked
                  ? [...selected, h.id] : selected.filter((id) => id !== h.id))} />
              <button className="flex min-w-0 flex-1 items-center gap-3 py-2.5 text-left" disabled={locked} onClick={() => onPlay(h)}>
                <Play size={12} className="shrink-0 text-indigo-300" />
                <span className="flex-1 truncate font-medium text-white/90">{h.title}</span>
                <span className="max-w-[25%] truncate text-white/55">{h.owner_name}</span>
                <span className="shrink-0 text-[11px] tabular-nums text-white/55">{date.format(h.played_at * 1000)}</span>
              </button>
            </div>
          ))}
        </div>
        {data.pages > 1 && <div className="flex items-center justify-center gap-3 tabular-nums">
          <button aria-label="历史上一页" className={action} disabled={locked || data.page <= 1} onClick={() => go(data.page - 1)}><ChevronLeft size={16} /></button>
          第 {data.page} / {data.pages} 页
          <button aria-label="历史下一页" className={action} disabled={locked || data.page >= data.pages} onClick={() => go(data.page + 1)}><ChevronRight size={16} /></button>
        </div>}
      </>}
    </section>
  );
}
