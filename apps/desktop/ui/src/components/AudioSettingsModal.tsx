import { Dialog } from "./Dialog";
import { DesktopSettings } from "./DesktopSettings";
import { useCallback, useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  ExternalLink,
  HardDrive,
  Headphones,
  Palette,
  RefreshCw,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import {
  ipcCacheClear,
  ipcCacheGetStats,
  ipcPerfMonitorSetOpen,
  ipcPlayerGetDeviceStatus,
  ipcPlayerListOutputDevices,
  ipcPlayerSetCrossfade,
  ipcPlayerSetEq,
  ipcPlayerSetLoudnessConfig,
  ipcPlayerSetOutputDevice,
  ipcPlayerSetQualityPref,
  ipcPlayerSetSkipOnError,
  ipcSettingsGetAll,
  ipcSettingsUpdate,
  type AppSettings,
  type AudioDeviceInfo,
  type AudioDeviceStatus,
  type AudioQualityPref,
  type CacheStats,
  type EqSettings,
  type LoudnessMode,
} from "../lib/ipc";
import { SPRING_FLUID } from "../lib/motion";
import { usePlayerStore } from "../store/playerStore";
import { useThemeStore } from "../store/themeStore";
import {SignedUpdate} from "./SignedUpdate";
import { useUpdateStore } from "../store/updateStore";
import { BackupPanel } from "./BackupPanel";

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

const LOUDNESS_TARGET_PRESETS: Array<{ lufs: number; label: string }> = [
  { lufs: -14, label: "-14 LUFS (流媒体)" },
  { lufs: -16, label: "-16 LUFS (耳机)" },
  { lufs: -18, label: "-18 LUFS (ReplayGain)" },
  { lufs: -23, label: "-23 LUFS (EBU R128)" },
];

function fmtBytes(b: number): string {
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`;
  return `${(b / (1024 * 1024)).toFixed(1)} MB`;
}

function fmtTimestamp(unixSec: number | null): string {
  if (!unixSec) return "尚未成功检查";
  try {
    return new Date(unixSec * 1000).toLocaleString("zh-CN", {
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return String(unixSec);
  }
}

export function AudioSettingsModal() {
  const open = usePlayerStore((s) => s.settingsOpen);
  const setOpen = usePlayerStore((s) => s.setSettingsOpen);
  const storeDeviceStatus = usePlayerStore((s) => s.deviceStatus);
  const setStoreDeviceStatus = usePlayerStore((s) => s.setDeviceStatus);
  const setThemeStudioOpen = useThemeStore((s) => s.setThemeStudioOpen);
  const activeTheme = useThemeStore((s) => s.activeTheme);
  const updateStatus = useUpdateStore((s) => s.status);
  const savingUpdateToggle = useUpdateStore((s) => s.savingToggle);
  const updateActionError = useUpdateStore((s) => s.actionError);
  const hydrateUpdate = useUpdateStore((s) => s.hydrate);
  const setUpdateEnabled = useUpdateStore((s) => s.setEnabled);
  const checkUpdateNow = useUpdateStore((s) => s.checkNow);
  const openReleasePage = useUpdateStore((s) => s.openReleasePage);

  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [cache, setCache] = useState<CacheStats | null>(null);
  const [clearTarget, setClearTarget] = useState<"covers" | "audio" | null>(null);
  const [clearing, setClearing] = useState(false);
  const [cacheNotice, setCacheNotice] = useState("");
  useEffect(() => {
    if (!open) { setClearTarget(null); setCacheNotice(""); }
  }, [open]);
  const [devices, setDevices] = useState<AudioDeviceInfo[]>([]);
  const [deviceStatus, setDeviceStatus] = useState<AudioDeviceStatus | null>(null);
  const [deviceBusy, setDeviceBusy] = useState(false);
  const [qualityError, setQualityError] = useState<string | null>(null);
  const [savingQuality, setSavingQuality] = useState(false);
  const [skipOnErrorBusy, setSkipOnErrorBusy] = useState(false);
  const [loudnessBusy, setLoudnessBusy] = useState(false);

  const refreshDevices = useCallback(async () => {
    try {
      const [list, st] = await Promise.all([
        ipcPlayerListOutputDevices(),
        ipcPlayerGetDeviceStatus(),
      ]);
      setDevices(list);
      if (st) {
        setDeviceStatus(st);
        setStoreDeviceStatus(st);
      }
    } catch {
      // ignore in browser preview
    }
  }, [setStoreDeviceStatus]);

  useEffect(() => {
    if (!open) return;
    setQualityError(null);
    void hydrateUpdate();
    void refreshDevices();
    void Promise.all([ipcSettingsGetAll(), ipcCacheGetStats()]).then(([s, c]) => {
      setSettings(s);
      setCache(c);
    });
  }, [open, hydrateUpdate, refreshDevices]);

  useEffect(() => {
    if (storeDeviceStatus) {
      setDeviceStatus(storeDeviceStatus);
    }
  }, [storeDeviceStatus]);

  const updateEq = (eq: EqSettings) => {
    if (!settings) return;
    setSettings({ ...settings, eq });
    void ipcPlayerSetEq(eq);
  };

  const handleSelectQualityPref = async (nextPref: AudioQualityPref) => {
    if (!settings || savingQuality || settings.quality_pref === nextPref) return;
    const prevPref = settings.quality_pref;
    setQualityError(null);
    setSavingQuality(true);
    setSettings({ ...settings, quality_pref: nextPref });
    try {
      await ipcPlayerSetQualityPref(nextPref);
    } catch (err) {
      setSettings((cur) => (cur ? { ...cur, quality_pref: prevPref } : cur));
      const msg =
        typeof err === "object" && err !== null && "message" in err
          ? String((err as { message: string }).message)
          : String(err);
      setQualityError(`保存音质偏好失败，已恢复原选项：${msg}`);
    } finally {
      setSavingQuality(false);
    }
  };

  const handleToggleSkipOnError = async (enabled: boolean) => {
    if (!settings || skipOnErrorBusy) return;
    const prev = Boolean(settings.skip_on_error);
    setQualityError(null);
    setSkipOnErrorBusy(true);
    setSettings({ ...settings, skip_on_error: enabled });
    try {
      await ipcPlayerSetSkipOnError(enabled);
    } catch (err) {
      setSettings((cur) => (cur ? { ...cur, skip_on_error: prev } : cur));
      const msg =
        typeof err === "object" && err !== null && "message" in err
          ? String((err as { message: string }).message)
          : String(err);
      setQualityError(`保存失败后跳过设置失败，已恢复原选项：${msg}`);
    } finally {
      setSkipOnErrorBusy(false);
    }
  };

  const handleSelectOutputDevice = async (nextDevice: string | null) => {
    if (!settings || deviceBusy) return;
    const prevDevice = settings.output_device_name ?? null;
    setQualityError(null);
    setDeviceBusy(true);
    setSettings({ ...settings, output_device_name: nextDevice });
    try {
      const nextStatus = await ipcPlayerSetOutputDevice(nextDevice);
      setDeviceStatus(nextStatus);
      setStoreDeviceStatus(nextStatus);
    } catch (err) {
      setSettings((cur) => (cur ? { ...cur, output_device_name: prevDevice } : cur));
      const msg =
        typeof err === "object" && err !== null && "message" in err
          ? String((err as { message: string }).message)
          : String(err);
      setQualityError(`切换输出设备失败：${msg}`);
    } finally {
      setDeviceBusy(false);
    }
  };

  const handleUpdateLoudness = async (
    enabled: boolean,
    targetLufs: number,
    mode: LoudnessMode,
  ) => {
    if (!settings || loudnessBusy) return;
    const prev = {
      loudness_norm: settings.loudness_norm,
      loudness_target_lufs: settings.loudness_target_lufs ?? -14,
      loudness_mode: settings.loudness_mode ?? "track",
    };
    setQualityError(null);
    setLoudnessBusy(true);
    setSettings({
      ...settings,
      loudness_norm: enabled,
      loudness_target_lufs: targetLufs,
      loudness_mode: mode,
    });
    try {
      await ipcPlayerSetLoudnessConfig(enabled, targetLufs, mode);
    } catch (err) {
      setSettings((cur) => (cur ? { ...cur, ...prev } : cur));
      const msg =
        typeof err === "object" && err !== null && "message" in err
          ? String((err as { message: string }).message)
          : String(err);
      setQualityError(`更新响度归一化配置失败，已恢复原设置：${msg}`);
    } finally {
      setLoudnessBusy(false);
    }
  };

  const handleClearCache = async () => {
    if (!clearTarget || clearing) return;
    setClearing(true);
    try {
      const next = await ipcCacheClear(clearTarget === "covers", clearTarget === "audio");
      setCache(next);
      setCacheNotice(clearTarget === "audio" ? "已清理闲置音频缓存，保留播放和预热中的文件。" : "已清理下载的封面，自定义封面已保留。");
    } catch (err) {
      setCacheNotice(err && typeof err === "object" && "message" in err ? String(err.message) : String(err));
      await ipcCacheGetStats().then(setCache).catch(() => {});
    } finally {
      setClearing(false);
      setClearTarget(null);
    }
  };

  return (
    <AnimatePresence>
      {open && settings && (
        <Dialog label="播放设置"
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
              <button aria-label="关闭"
                type="button"
                onClick={() => setOpen(false)}
                className="rounded-full p-1.5 text-white/55 hover:bg-white/10 hover:text-white"
              >
                <X size={16} />
              </button>
            </div>

            <DesktopSettings />
            <BackupPanel />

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
                      disabled={savingQuality}
                      onClick={() => void handleSelectQualityPref(opt.value)}
                      className={`rounded-xl border px-3 py-2.5 text-left transition disabled:opacity-60 ${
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
              {qualityError && (
                <div className="mt-2 rounded-xl border border-rose-400/35 bg-rose-500/15 px-3 py-2 text-[11px] text-rose-100">
                  {qualityError}
                </div>
              )}
            </section>

            {/* Output Device Management (A03) */}
            <section className="mb-5 rounded-2xl border border-white/10 bg-white/[0.03] p-4 text-xs">
              <div className="mb-2.5 flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Headphones size={14} className="text-indigo-300" />
                  <h3 className="text-xs font-semibold uppercase tracking-wider text-white/75">
                    音频输出设备
                  </h3>
                </div>
                <button
                  type="button"
                  disabled={deviceBusy}
                  onClick={() => void refreshDevices()}
                  className="inline-flex items-center gap-1 rounded-lg border border-white/12 px-2 py-1 text-[11px] text-white/70 transition hover:bg-white/10 hover:text-white disabled:opacity-50"
                >
                  <RefreshCw size={11} />
                  刷新设备
                </button>
              </div>

              <select
                disabled={deviceBusy}
                value={settings.output_device_name ?? ""}
                onChange={(e) => {
                  const val = e.target.value.trim();
                  void handleSelectOutputDevice(val ? val : null);
                }}
                className="w-full rounded-xl border border-white/12 bg-black/35 px-3 py-2 text-xs text-white outline-none focus:border-indigo-400/60"
              >
                <option value="">跟随系统默认输出</option>
                {devices.map((dev) => (
                  <option key={dev.id} value={dev.id}>
                    {dev.name}
                    {dev.is_default ? " (系统默认)" : ""}
                    {dev.sample_rate ? ` · ${dev.sample_rate} Hz` : ""}
                    {dev.channels ? ` · ${dev.channels}ch` : ""}
                  </option>
                ))}
              </select>

              {deviceStatus && (
                <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-white/10 bg-white/[0.03] px-3 py-2 text-[11px]">
                  <div className="flex items-center gap-2 text-white/75">
                    <span
                      className={`h-2 w-2 rounded-full ${
                        deviceStatus.available ? "bg-emerald-400" : "bg-rose-400"
                      }`}
                    />
                    <span>
                      {deviceStatus.available
                        ? deviceStatus.active_device_name || "系统默认设备"
                        : deviceStatus.error_message || "无可用音频输出设备"}
                    </span>
                  </div>
                  <div className="text-white/50 tabular-nums">
                    {deviceStatus.sample_rate ? `${deviceStatus.sample_rate} Hz` : "—"}
                    {" · "}
                    {deviceStatus.channels ? `${deviceStatus.channels} 声道` : "—"}
                    {" · "}
                    {deviceStatus.available ? "就绪" : "不可用"}
                  </div>
                </div>
              )}
            </section>

            {/* Playback DSP & EBU R128 Loudness (A04) */}
            <section className="mb-5 rounded-2xl border border-white/10 bg-white/[0.03] p-4 text-xs">
              <label className="flex items-center justify-between">
                <div>
                  <div className="font-semibold text-white/90">
                    BS.1770 / EBU R128 响度归一化
                  </div>
                  <div className="mt-0.5 text-[11px] text-white/45">
                    双门限 (-70 LUFS / -10 LU) · -1.0 dBTP True Peak 保护 · 静态缓存保真动态范围
                  </div>
                </div>
                <input
                  type="checkbox"
                  disabled={loudnessBusy}
                  checked={settings.loudness_norm}
                  onChange={(e) =>
                    void handleUpdateLoudness(
                      e.target.checked,
                      settings.loudness_target_lufs ?? -14,
                      settings.loudness_mode ?? "track",
                    )
                  }
                  className="accent-indigo-400"
                />
              </label>

              {settings.loudness_norm && (
                <div className="mt-3 space-y-2.5 border-t border-white/10 pt-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-[11px] text-white/65">归一化模式</span>
                    <div className="flex gap-1.5">
                      {(["track", "album"] as LoudnessMode[]).map((m) => {
                        const active = (settings.loudness_mode ?? "track") === m;
                        return (
                          <button
                            key={m}
                            type="button"
                            disabled={loudnessBusy}
                            onClick={() =>
                              void handleUpdateLoudness(
                                true,
                                settings.loudness_target_lufs ?? -14,
                                m,
                              )
                            }
                            className={`rounded-lg border px-2.5 py-1 text-[11px] transition ${
                              active
                                ? "border-indigo-400/60 bg-indigo-500/25 text-white"
                                : "border-white/10 bg-white/[0.04] text-white/65 hover:bg-white/10"
                            }`}
                          >
                            {m === "track" ? "曲目模式 (Track)" : "专辑/合集模式 (Album)"}
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-[11px] text-white/65">目标响度</span>
                    <div className="flex flex-wrap gap-1.5">
                      {LOUDNESS_TARGET_PRESETS.map((p) => {
                        const active =
                          Math.round(settings.loudness_target_lufs ?? -14) === p.lufs;
                        return (
                          <button
                            key={p.lufs}
                            type="button"
                            disabled={loudnessBusy}
                            onClick={() =>
                              void handleUpdateLoudness(
                                true,
                                p.lufs,
                                settings.loudness_mode ?? "track",
                              )
                            }
                            className={`rounded-lg border px-2 py-1 text-[11px] tabular-nums transition ${
                              active
                                ? "border-indigo-400/60 bg-indigo-500/25 text-white"
                                : "border-white/10 bg-white/[0.04] text-white/65 hover:bg-white/10"
                            }`}
                          >
                            {p.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </div>
              )}
            </section>

            {/* Playback options */}
            <section className="mb-5 grid grid-cols-1 gap-3 sm:grid-cols-2">
              <label className="flex items-center justify-between rounded-xl border border-white/10 bg-white/[0.04] px-3 py-2.5 text-xs">
                <span className="text-white/80">关闭窗口最小化至托盘</span>
                <input
                  type="checkbox"
                  checked={settings.close_to_tray}
                  onChange={(e) => {
                    const next = { ...settings, close_to_tray: e.target.checked };
                    setSettings(next);
                    void ipcSettingsGetAll().then(latest=>ipcSettingsUpdate({...next,lyric_sources:latest?.lyric_sources,lyric_locks:latest?.lyric_locks}));
                  }}
                  className="accent-indigo-400"
                />
              </label>

              <label className="flex items-center justify-between rounded-xl border border-white/10 bg-white/[0.04] px-3 py-2.5 text-xs">
                <div>
                  <div className="text-white/80">播放失败后自动跳过下一首</div>
                  <div className="mt-0.5 text-[10px] text-white/45">
                    关闭时停留在错误状态以便手动重试
                  </div>
                </div>
                <input
                  type="checkbox"
                  disabled={skipOnErrorBusy}
                  checked={Boolean(settings.skip_on_error)}
                  onChange={(e) => void handleToggleSkipOnError(e.target.checked)}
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
                    disabled={clearing}
                    onClick={() => { setClearTarget("covers"); setCacheNotice(""); }}
                    className="inline-flex items-center gap-1 rounded-lg border border-white/12 px-2.5 py-1 text-white/75 hover:bg-white/10"
                  >
                    <Trash2 size={12} />
                    清封面
                  </button>
                  <button
                    type="button"
                    disabled={clearing}
                    onClick={() => { setClearTarget("audio"); setCacheNotice(""); }}
                    className="inline-flex items-center gap-1 rounded-lg border border-rose-400/30 bg-rose-500/15 px-2.5 py-1 text-rose-200 hover:bg-rose-500/25"
                  >
                    <Trash2 size={12} />
                    清音频缓存
                  </button>
                </div>
                {clearTarget && <div className="flex w-full items-center gap-3 text-white/70">
                  <span className="flex-1">清理{clearTarget === "audio" ? "闲置音频" : "下载的封面"}缓存？保留曲库、自定义封面、歌词、剪辑和历史。需要时将重新下载。</span>
                  <button disabled={clearing} onClick={() => setClearTarget(null)}>取消清理</button>
                  <button disabled={clearing} className="rounded-lg bg-rose-500/20 px-3 py-2 text-rose-200" onClick={() => void handleClearCache()}>确认清理</button>
                </div>}
                {cacheNotice && <p role="status" className="w-full text-white/75">{cacheNotice}</p>}
              </section>
            )}

            {/* About & App Updates (U01) */}
            {updateStatus && (
              <section className="mt-5 rounded-2xl border border-white/10 bg-white/[0.03] p-4 text-xs">
                <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <h3 className="text-xs font-semibold uppercase tracking-wider text-white/80">
                      关于与更新
                    </h3>
                    <div className="mt-0.5 text-[11px] text-white/50 tabular-nums">
                      当前版本 v{updateStatus.current_version} · 最近成功检查：{fmtTimestamp(updateStatus.last_success_at)}
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      disabled={updateStatus.status === "checking"}
                      onClick={() => void checkUpdateNow()}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.07] px-3 py-1.5 text-[11px] font-medium text-white transition hover:bg-white/14 disabled:opacity-50"
                    >
                      <RefreshCw
                        size={12}
                        className={updateStatus.status === "checking" ? "animate-spin" : ""}
                      />
                      {updateStatus.status === "checking" ? "检查中…" : "立即检查"}
                    </button>
                    <button
                      type="button"
                      onClick={() => void openReleasePage()}
                      className="inline-flex items-center gap-1 rounded-lg border border-white/12 px-2.5 py-1.5 text-[11px] text-white/75 transition hover:bg-white/10 hover:text-white"
                    >
                      <ExternalLink size={12} />
                      发布页
                    </button>
                  </div>
                </div>

                <label className="flex items-center justify-between rounded-xl border border-white/10 bg-white/[0.04] px-3 py-2.5">
                  <div>
                    <div className="text-white/85">启动后自动检查新版本</div>
                    <div className="mt-0.5 text-[11px] text-white/45">
                      默认开启，每 24 小时检查一次官方发布页；关闭后不会发起自动更新请求
                    </div>
                  </div>
                  <input
                    type="checkbox"
                    disabled={savingUpdateToggle}
                    checked={updateStatus.enabled}
                    onChange={(e) => void setUpdateEnabled(e.target.checked)}
                    className="accent-indigo-400"
                  />
                </label>

                {updateStatus.preferences_corrupted && (
                  <div className="mt-2.5 flex items-center justify-between gap-2 rounded-xl border border-amber-400/35 bg-amber-500/12 px-3 py-2 text-[11px] text-amber-100">
                    <span>检测到更新偏好记录损坏，已安全暂停自动检查。</span>
                    <button
                      type="button"
                      onClick={() => void setUpdateEnabled(true)}
                      className="shrink-0 rounded-md bg-amber-400/25 px-2 py-0.5 font-medium text-amber-50 hover:bg-amber-400/35"
                    >
                      恢复默认
                    </button>
                  </div>
                )}

                {updateActionError && (
                  <div className="mt-2.5 rounded-xl border border-rose-400/35 bg-rose-500/15 px-3 py-2 text-[11px] text-rose-100">
                    {updateActionError}
                  </div>
                )}

                {updateStatus.status === "current" && (
                  <div className="mt-2.5 rounded-xl border border-emerald-400/25 bg-emerald-500/10 px-3 py-2 text-[11px] text-emerald-100">
                    已是最新版本 (v{updateStatus.current_version})
                  </div>
                )}

                {updateStatus.status === "available" && updateStatus.latest_version && (
                  <div className="mt-2.5 rounded-xl border border-indigo-400/35 bg-indigo-500/15 p-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5 font-medium text-indigo-100">
                        <Sparkles size={13} className="text-indigo-300" />
                        <span>
                          发现新版本：v{updateStatus.current_version} → v{updateStatus.latest_version}
                        </span>
                      </div>
                      <button
                        type="button"
                        onClick={() => void openReleasePage()}
                        className="inline-flex items-center gap-1 rounded-lg bg-indigo-500/85 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-indigo-500"
                      >
                        <ExternalLink size={11} />
                        查看发布页
                      </button>
                    </div>
                    <SignedUpdate key={updateStatus.latest_version} version={updateStatus.latest_version}/>
                    {updateStatus.notes && (
                      <p className="mt-2 whitespace-pre-line break-words text-[11px] leading-relaxed text-white/75">
                        {updateStatus.notes}
                      </p>
                    )}
                  </div>
                )}

                {updateStatus.status === "unavailable" && (
                  <div className="mt-2.5 rounded-xl border border-white/12 bg-white/[0.04] px-3 py-2 text-[11px] text-white/65">
                    {updateStatus.error_message ?? "当前暂无可用的正式发布版本"}
                  </div>
                )}

                {updateStatus.status === "error" && !updateStatus.preferences_corrupted && (
                  <div className="mt-2.5 flex items-center justify-between gap-2 rounded-xl border border-rose-400/30 bg-rose-500/12 px-3 py-2 text-[11px] text-rose-100">
                    <span>{updateStatus.error_message ?? "检查更新失败，请稍后重试"}</span>
                    <button
                      type="button"
                      onClick={() => void checkUpdateNow()}
                      className="shrink-0 rounded-md bg-white/10 px-2 py-0.5 text-white hover:bg-white/20"
                    >
                      重试
                    </button>
                  </div>
                )}
              </section>
            )}
          </motion.div>
        </Dialog>
      )}
    </AnimatePresence>
  );
}
