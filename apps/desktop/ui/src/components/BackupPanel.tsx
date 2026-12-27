import { useRef, useState } from "react";
import { Archive, ChevronDown, Download, Upload } from "lucide-react";
import {
  ipcBackupExport, ipcBackupImport, ipcBackupPreview,
  type BackupSection, type BackupPreview, type ImportPolicy,
} from "../lib/ipc";

const labels: Record<BackupSection, string> = {
  library: "曲库", lyrics: "歌词", clips: "剪辑", themes: "主题", settings: "设置",
};
const sections = Object.keys(labels) as BackupSection[];
const strategies: Record<ImportPolicy, [string, string]> = {
  merge: ["合并", "同 ID 曲库只追加缺少的曲目。保留已有曲目信息和同键数据，补充缺少的歌词版本。"],
  skip: ["跳过冲突", "跳过整个同 ID 曲库或同键记录，仅导入未冲突的数据。新装已有的自建曲库也会跳过。"],
  replace: ["替换冲突", "同 ID 曲库的原曲目列表将被替换。同键的歌词、剪辑、主题及设置以备份为准，保留其他曲库和歌词历史。"],
};

function describe(err: unknown) {
  return err && typeof err === "object" && "message" in err ? String(err.message) : String(err);
}

function saveFile(text: string) {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([text], { type: "application/json" }));
  a.download = "Sonora-" + new Date().toISOString().slice(0, 19).replace(/:/g, "-") + ".sonora-backup.json";
  a.click();
  window.setTimeout(() => URL.revokeObjectURL(a.href), 10000);
}

export function BackupPanel() {
  const [mode, setMode] = useState<"export" | "import">("export");
  const [scope, setScope] = useState(sections);
  const [policy, setPolicy] = useState<ImportPolicy>("merge");
  const [file, setFile] = useState<{ name: string; text: string; preview: BackupPreview } | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [confirming, setConfirming] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  function reset() {
    setMessage("");
    setError("");
    setConfirming(false);
  }

  async function run(fn: () => Promise<void>) {
    if (busy) return;
    reset();
    setBusy(true);
    try { await fn(); }
    catch (e) { setError(describe(e)); }
    finally { setBusy(false); }
  }

  async function readFile(source: File) {
    setFile(null);
    setScope([]);
    if (!source.size || source.size > 32 * 1024 * 1024) throw new Error("请选择非空且不超过 32 MiB 的备份文件");
    const text = new TextDecoder("utf-8", { fatal: true }).decode(await source.arrayBuffer());
    const preview = await ipcBackupPreview(text);
    setFile({ name: source.name, text, preview });
    setScope(preview.sections.map((s) => s.section));
    setPolicy("merge");
  }

  const exporting = mode === "export";
  const options = exporting ? sections : file?.preview.sections.map((s) => s.section) ?? [];
  const selected = file?.preview.sections.filter((s) => scope.includes(s.section)) ?? [];
  const conflicts = selected.reduce((count, s) => count + s.conflicts, 0);

  function submit() {
    if (exporting) {
      void run(async () => {
        saveFile(await ipcBackupExport(scope));
        setMessage("已请求下载，请在下载目录中确认备份文件。");
      });
    } else if (file && !confirming) {
      setConfirming(true);
    } else if (file) {
      void run(async () => {
        const result = await ipcBackupImport(file.text, file.preview.token, scope, policy);
        setMessage(result.written ? "导入完成，正在重启…" : "没有需要写入的记录，已保留本机数据。");
      });
    }
  }

  return (
    <details className="group mb-4 rounded-2xl border border-white/10 bg-white/[0.035] text-xs text-white/80">
      <summary className="flex cursor-pointer list-none items-center gap-3 px-4 py-3">
        <Archive size={17} className="text-sky-200" />
        <span className="flex-1 font-semibold">数据备份与恢复</span>
        <ChevronDown size={15} className="transition-transform group-open:rotate-180" />
      </summary>
      <fieldset disabled={busy} className="min-w-0 space-y-3 border-t border-white/10 p-4">
        <div className="flex gap-2">
          {(["export", "import"] as const).map((tab) => (
            <button key={tab} type="button" aria-pressed={mode === tab}
              className="rounded-lg px-3 py-1.5 text-white/65 hover:bg-white/10 aria-pressed:bg-sky-400/15 aria-pressed:text-sky-100"
              onClick={() => {
                if (mode === tab) return;
                reset();
                setMode(tab);
                setFile(null);
                setScope(tab === "export" ? sections : []);
              }}>
              {tab === "export" ? "导出备份" : "从文件恢复"}
            </button>
          ))}
        </div>
        <p className="leading-relaxed text-white/60">
          {exporting
            ? "可单独勾选或整包导出。备份包含所选的本地内容，不含账号、历史、播放地址及音频缓存。文件未加密，请妥善保管。"
            : "仅打开可信来源的 Sonora 备份（最多 32 MiB）。预览不会写入数据。输出设备和远程爱心同步沿用本机设置。"}
        </p>
        {!exporting && (
          <div className="flex items-center gap-3">
            <input ref={input} type="file" accept=".json,application/json" className="hidden"
              onChange={(event) => {
                const source = event.target.files?.[0];
                event.target.value = "";
                if (source) void run(() => readFile(source));
              }} />
            <button type="button" onClick={() => input.current?.click()}
              className="inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-white/15 px-3 py-2 hover:bg-white/10">
              <Upload size={13} />选择文件
            </button>
            {file && <span className="min-w-0 truncate">{file.name} · v{file.preview.app_version} · {new Date(file.preview.created_at * 1000).toLocaleString()}</span>}
          </div>
        )}
        {!!options.length && (
          <div className="flex flex-wrap gap-3">
            {options.map((key) => (
              <label key={key} className="inline-flex cursor-pointer items-center gap-1.5">
                <input type="checkbox" checked={scope.includes(key)}
                  onChange={(event) => {
                    reset();
                    setScope(event.target.checked ? [...scope, key] : scope.filter((s) => s !== key));
                  }} />
                {labels[key]}
              </label>
            ))}
            <button type="button" className="ml-auto text-sky-200 hover:underline"
              onClick={() => { reset(); setScope(scope.length === options.length ? [] : options); }}>
              {scope.length === options.length ? "清空选择" : "全选"}
            </button>
          </div>
        )}
        {file && selected.length > 0 && (
          <div className="space-y-2 rounded-xl bg-black/15 p-3">
            {selected.map((s) => (
              <div key={s.section} className="space-y-1 border-b border-white/10 pb-2">
                <div className="flex justify-between font-medium">
                  <span>{labels[s.section]}</span>
                  <span className={s.conflicts ? "text-amber-200" : "text-white/50"}>{s.conflicts} 项冲突</span>
                </div>
                <p className="leading-relaxed text-white/65">{s.details}</p>
                {s.examples.length > 0 && <p className="break-all text-amber-100/80">冲突项包括 {s.examples.join("、")}</p>}
              </div>
            ))}
            {conflicts > 0 && <>
              <div className="flex flex-wrap gap-4 py-1">
                {(Object.keys(strategies) as ImportPolicy[]).map((key) => (
                  <label key={key} className="inline-flex items-center gap-1.5">
                    <input type="radio" name="restore-strategy" checked={policy === key}
                      onChange={() => { reset(); setPolicy(key); }} />
                    {strategies[key][0]}
                  </label>
                ))}
              </div>
              <p className="leading-relaxed text-white/70">{strategies[policy][1]}</p>
            </>}
          </div>
        )}
        {confirming && (
          <p className="leading-relaxed text-amber-100">
            即将导入{scope.map((s) => labels[s]).join("、")}。写入前会在应用数据目录的 backups 文件夹保存数据库副本。写入成功后播放器将重启，播放会中断。
          </p>
        )}
        {error && <p role="alert" className="break-words text-rose-200">{error}</p>}
        {message && <p role="status" className="text-sky-100">{message}</p>}
        {(exporting || file || busy) && (
          <div className="flex items-center justify-end gap-2">
            {confirming && <button type="button" className="px-3 py-2" onClick={reset}>取消</button>}
            <button type="button" disabled={!scope.length || busy} onClick={submit}
              className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3 py-2 font-medium text-white hover:bg-indigo-400 disabled:opacity-40">
              {exporting && <Download size={13} />}
              {busy ? "正在处理…" : exporting ? "导出所选数据" : confirming ? "确认导入并重启" : "核对导入"}
            </button>
          </div>
        )}
      </fieldset>
    </details>
  );
}
