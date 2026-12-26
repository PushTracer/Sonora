import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { HardDrive, Palette, Trash2, X } from "lucide-react";
import {
  ipcCacheClear,
  ipcCacheGetStats,
  ipcPerfMonitorSetOpen,
  ipcPlayerSetCrossfade,
  ipcPlayerSetEq,
  ipcPlayerSetLoudnessNorm,
  ipcPlayerSetQualityPref,
  ipcSettingsGetAll,
  ipcSettingsUpdate,
  type AppSettings,
  type AudioQualityPref,
  type CacheStats,
  type EqSettings,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import { usePlayerStore } from "../store/playerStore";
import { useThemeStore } from "../store/themeStore";

const EQ_PRESETS: Array<{ label: string; gains: number[] }> = [
  { label: "平坦", gains: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
  { label: "低音增强", gains: [5, 4, 3, 1.5, 0, 0, 0, 0, 1, 2] },
  { label: "人声清澈", gains: [-2, -1, 0, 1, 3, 4, 3, 1.5, 0, -1] },
  { label: "微笑曲线", gains: [3.5, 2.5, 1, 0, -1, -0.5, 1, 2.5, 3.5, 4] },
];

const QUALITY_OPTIONS: Array<{ value: AudioQualityPref; label: string; desc: string }> = [
  { value: "auto_max", label: "大会员最高 (推荐)", desc: "30251 Hi-Res FLAC 优先，无则自动降级 30280" },
  { value: "lossless_only_fallback_hq", label: "无损优先 (显式回退提示)", desc: "若无 FLAC 将在音质角标显示琥珀提示点" },
  { value: "high_aac", label: "高码率 AAC (省流)", desc: "锁定 30280 192K–320K AAC" },
  { value: "data_saver", label: "省流模式", desc: "优先 30232 / 30216 标准码率" },
];

function fmtBytes(b: number): string {
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`;
  return `${(b / (1024 * 1024)).toFixed(1)} MB`;
}

export function AudioSettingsModal() {
  const open = usePlayerStore((s) => s.settingsOpen);
  const setOpen = usePlayerStore((s) => s.setSettingsOpen);
  const setThemeStudioOpen = useThemeStore((s) => s.setThemeStudioOpen);
  const activeTheme = useThemeStore((s) => s.activeTheme);

  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [cache, setCache] = useState<CacheStats | null>(null);

  useEffect(() => {
    if (!open) return;
    void Promise.all([ipcSettingsGetAll(), ipcCacheGetStats()]).then(([s, c]) => {
      setSettings(s);
      setCache(c);
    });
  }, [open]);

  const updateEq = (eq: EqSettings) => {
    if (!settings) return;
    setSettings({ ...settings, eq });
    void ipcPlayerSetEq(eq);
  };

  const handleClearCache = async (covers: boolean, audio: boolean) => {
    const next = await ipcCacheClear(covers, audio);
    setCache(next);
  };

  return (
    <AnimatePresence>
      {open && settings && (
        <motion.div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur-md"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          onClick={() => setOpen(false)}
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.94, y: 12 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.95, y: 8 }}
            transition={SPRING_FLUID}
            onClick={(e) => e.stopPropagation()}
            className="glass-dock max-h-[84vh] w-full max-w-2xl overflow-y-auto rounded-3xl p-6"
            style={{ background: "var(--surface-modal)" }}
          >
            <div className="mb-5 flex items-center justify-between">
              <div>
                <h2 className="text-lg font-semibold text-white">音效、音质与缓存控制台</h2>
                <p className="text-xs text-white/45">10 段 biquad 参量 EQ · EBU R128 响度归一化 · 等功率交叉淡入</p>
              </div>
              <button
                type="button"
                onClick={() => setOpen(false)}
                className="rounded-full p-1.5 text-white/55 hover:bg-white/10 hover:text-white"
              >
                <X size={16} />
              </button>
            </div>

            {/* Theme Studio quick link */}
            <button
              type="button"
              onClick={() => {
                setOpen(false);
                setThemeStudioOpen(true);
              }}
              className="mb-5 flex w-full items-center justify-between rounded-2xl border border-white/12 bg-white/[0.04] px-4 py-3 text-left transition hover:bg-white/[0.09]"
            >
              <div className="flex items-center gap-3">
                <div className="sonora-accent-bg sonora-on-accent flex h-8 w-8 items-center justify-center rounded-xl text-white">
                  <Palette size={15} />
                </div>
                <div>
                  <div className="text-xs font-semibold text-white">外观主题与插件市场</div>
                  <div className="text-[11px] text-white/48">
                    当前主题：{activeTheme.name} · 支持自定义色彩、壁纸与社区插件
                  </div>
                </div>
              </div>
              <span className="text-xs text-white/60">打开 →</span>
            </button>

            {/* Quality selector */}
            <section className="mb-5">
              <h3 className="mb-2 text-xs font-semibold uppercase tracking-wider text-white/50">
                音质协商偏好
              </h3>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                {QUALITY_OPTIONS.map((opt) => {
                  const selected = settings.quality_pref === opt.value;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      onClick={() => {
                        setSettings({ ...settings, quality_pref: opt.value });
                        void ipcPlayerSetQualityPref(opt.value);
                      }}
                      className={`rounded-xl border px-3 py-2.5 text-left transition ${
                        selected
                          ? "border-indigo-400/60 bg-indigo-500/20"
                          : "border-white/10 bg-white/[0.04] hover:bg-white/[0.08]"
                      }`}
                    >
                      <div className="text-xs font-medium text-white">{opt.label}</div>
                      <div className="mt-0.5 text-[11px] text-white/45">{opt.desc}</div>
                    </button>
                  );
                })}
              </div>
            </section>

            {/* Playback DSP options */}
            <section className="mb-5 grid grid-cols-1 gap-3 sm:grid-cols-2">
              <label className="flex items-center justify-between rounded-xl border border-white/10 bg-white/[0.04] px-3 py-2.5 text-xs">
                <span className="text-white/80">EBU R128 响度归一化</span>
                <input
                  type="checkbox"
                  checked={settings.loudness_norm}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setSettings({ ...settings, loudness_norm: checked });
                    void ipcPlayerSetLoudnessNorm(checked);
                  }}
                  className="accent-indigo-400"
                />
              </label>

              <label className="flex items-center justify-between rounded-xl border border-white/10 bg-white/[0.04] px-3 py-2.5 text-xs">
                <span className="text-white/80">关闭窗口最小化至托盘</span>
                <input
                  type="checkbox"
                  checked={settings.close_to_tray}
                  onChange={(e) => {
                    const next = { ...settings, close_to_tray: e.target.checked };
                    setSettings(next);
                    void ipcSettingsUpdate(next);
                  }}
                  className="accent-indigo-400"
                />
              </label>

              <label className="flex items-center justify-between rounded-xl border border-emerald-400/25 bg-emerald-500/10 px-3 py-2.5 text-xs">
                <span className="text-emerald-100">实时性能监控悬浮窗 (CPU/内存/网速/缓存)</span>
                <input
                  type="checkbox"
                  checked={Boolean(settings.perf_monitor_enabled)}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setSettings({ ...settings, perf_monitor_enabled: checked });
                    void ipcPerfMonitorSetOpen(checked);
                  }}
                  className="accent-emerald-400"
                />
              </label>

              <div className="rounded-xl border border-white/10 bg-white/[0.04] px-3 py-2 text-xs">
                <div className="flex justify-between text-white/75 tabular-nums">
                  <span>Crossfade 淡入淡出</span>
                  <span>{settings.crossfade_secs.toFixed(1)}s</span>
                </div>
                <input
                  type="range"
                  min={0}
                  max={12}
                  step={0.5}
                  value={settings.crossfade_secs}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    setSettings({ ...settings, crossfade_secs: v });
                    void ipcPlayerSetCrossfade(v);
                  }}
                  className="mt-1 h-1 w-full cursor-pointer accent-indigo-400"
                />
              </div>
            </section>

            {/* 10-band Parametric EQ */}
            <section className="mb-5 rounded-2xl border border-white/10 bg-white/[0.03] p-4">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                <label className="flex items-center gap-2 text-xs font-semibold text-white">
                  <input
                    type="checkbox"
                    checked={settings.eq.enabled}
                    onChange={(e) => updateEq({ ...settings.eq, enabled: e.target.checked })}
                    className="accent-indigo-400"
                  />
                  启用 10 段参量均衡器 (PEQ)
                </label>
                <div className="flex flex-wrap gap-1.5">
                  {EQ_PRESETS.map((p) => (
                    <button
                      key={p.label}
                      type="button"
                      onClick={() =>
                        updateEq({
                          ...settings.eq,
                          enabled: true,
                          bands: settings.eq.bands.map((b, i) => ({
                            ...b,
                            gain_db: p.gains[i] ?? 0,
                          })),
                        })
                      }
                      className="rounded-full border border-white/12 bg-white/[0.06] px-2.5 py-0.5 text-[11px] text-white/75 hover:bg-white/14 hover:text-white"
                    >
                      {p.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="grid grid-cols-10 gap-2 pt-2">
                {settings.eq.bands.map((band, idx) => (
                  <div key={band.freq_hz} className="flex flex-col items-center gap-1.5">
                    <span className="text-[10px] text-white/50 tabular-nums">
                      {band.gain_db > 0 ? `+${band.gain_db.toFixed(0)}` : band.gain_db.toFixed(0)}
                    </span>
                    <input
                      type="range"
                      min={-12}
                      max={12}
                      step={0.5}
                      value={band.gain_db}
                      onChange={(e) => {
                        const val = Number(e.target.value);
                        const nextBands = settings.eq.bands.map((b, i) =>
                          i === idx ? { ...b, gain_db: val } : b,
                        );
                        updateEq({ ...settings.eq, bands: nextBands });
                      }}
                      className="h-24 w-4 cursor-pointer accent-indigo-400 [writing-mode:vertical-lr] [direction:rtl]"
                    />
                    <span className="text-[10px] text-white/45 tabular-nums">
                      {band.freq_hz >= 1000 ? `${band.freq_hz / 1000}k` : band.freq_hz}
                    </span>
                  </div>
                ))}
              </div>
            </section>

            {/* Cache stats & cleanup */}
            {cache && (
              <section className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-white/10 bg-white/[0.03] px-4 py-3 text-xs">
                <div className="flex items-center gap-2 text-white/70 tabular-nums">
                  <HardDrive size={15} className="text-indigo-300" />
                  <span>
                    音频缓存: {fmtBytes(cache.audio_bytes)} ({cache.audio_entries}) · 封面缓存:{" "}
                    {fmtBytes(cache.cover_bytes)} ({cache.cover_entries})
                  </span>
                </div>
                <div className="flex gap-2">
                  <button
                    type="button"
                    onClick={() => void handleClearCache(true, false)}
                    className="inline-flex items-center gap-1 rounded-lg border border-white/12 px-2.5 py-1 text-white/75 hover:bg-white/10"
                  >
                    <Trash2 size={12} />
                    清封面
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleClearCache(false, true)}
                    className="inline-flex items-center gap-1 rounded-lg border border-rose-400/30 bg-rose-500/15 px-2.5 py-1 text-rose-200 hover:bg-rose-500/25"
                  >
                    <Trash2 size={12} />
                    清音频缓存
                  </button>
                </div>
              </section>
            )}
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
