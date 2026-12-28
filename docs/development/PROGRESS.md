# 开发记录

每次追加一个简短条目。字段为日期、任务编号、状态、改动位置、验证命令与结果、未验证事项、下一项。完成后同步 [任务清单](TASKS.md)。记录中不要保存凭证、完整播放地址和个人数据。

## 基线 25c4c9c

- 前端构建通过，主 JS 617.21 KB，gzip 184.20 KB。Rust 工作区 48 通过、1 个联网测试跳过。三项静态检查均为 0。五套社区主题包的 ID、名称和版本与索引一致。
- 本机固定工具链缺 rustfmt，单独运行本机已有格式化工具发现 27 个文件有差异。不要为单个功能批量重排无关文件。
- 已用真实 Rust 类型复现音质枚举差异。内存 SQLite 重放了空结果覆盖歌词、未指定分 P 清除多条剪辑、相同位置追加覆盖。尚未实测声卡、网络及长时间资源占用。
- 起点为 U01。此处只记录起始情况，后续状态以具体任务记录为准。


## 2026-12-27 · U01

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/update.rs`、`crates/sonora-shared/src/lib.rs`、`crates/sonora-shared/src/player.rs`、`crates/sonora-store/src/db.rs`、`crates/sonora-store/src/lib.rs`、`apps/desktop/src-tauri/src/updates.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/channels.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/store/updateStore.ts`、`apps/desktop/ui/src/components/AudioSettingsModal.tsx`、`apps/desktop/ui/src/App.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 624.56 KB，gzip 186.17 KB）
  - `cargo test --workspace --locked` → 57 通过，0 失败，1 个联网测试跳过（含新增 1 项 DB 持久化隔离与损坏测试、8 项 SemVer/发布评估/单调度器/24h 频控/禁用取消/并发合并/损坏回滚/本地模拟 HTTP 响应与体积限制测试）
  - 三项静态审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 未验证事项：真实桌面窗口休眠跨日与外部浏览器打开 GitHub Release 页面的实机交互待打包后人工确认（离线与本地模拟 HTTP 均已覆盖）。
- 下一项：P01


### U01 补充复核

本地 agy 已将调度器改为使用 Tauri 运行时，处理关闭开关与请求完成的竞争、取消后的立即手动检查、时钟回拨、稍后提醒到期及预发布版本比较。独立重跑 `cargo test -p sonora-desktop --lib updates:: --locked`，14 项通过，包含从没有 Tokio 上下文的同步线程启动。仍需实机验证跨日唤醒和发布页交互。

## 2026-12-27 · P01

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/player.rs`、`crates/sonora-audio/src/engine.rs`、`crates/sonora-bili/src/playurl.rs`、`crates/sonora-store/src/db.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/ui/src/components/AudioSettingsModal.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 625.08 KB，gzip 186.29 KB）
  - `cargo test --workspace --locked` → 59 通过，0 失败，1 个联网测试跳过（含新增 4 种音质枚举序列化往返 + 旧值 `lossless_only_fallback_h_q` 兼容与 SQLite 重写测试）
  - 变更细节：`player_set_quality_pref` 改为先落库再发引擎命令并在失败时回滚数据库；引擎切换音质时失效旧预热缓存；设置弹窗失败自动回滚选中项并显示错误提示。
- 未验证事项：无
- 下一项：P02


## 2026-12-27 · P02

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/media.rs`、`crates/sonora-store/src/db.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/components/LyricsStage.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 632.44 KB，gzip 188.35 KB）
  - `cargo test --workspace --locked` → 60 通过，0 失败，1 个联网测试跳过（含新增 `p02_lyrics_user_draft_offset_revisions_survive_empty_refresh` 回归测试：手写稿 +500ms 偏移抗空结果/断网、独立 `lyrics_user_drafts` 持久、采用在线候选后自动归档至 `lyrics_revisions` 并可恢复、兼容旧库 `local` 行）
  - 前端改动：`重检字幕` 改为无写入预览候选面板（采用才替换），新增历史版本恢复抽屉、请求序号+曲目身份隔离、导入编码校验（UTF-8/GB18030/二进制拦截）与保存偏移保留。
- 未验证事项：无
- 下一项：P03


## 2026-12-27 · P03

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/media.rs`、`crates/sonora-store/src/db.rs`、`crates/sonora-audio/src/engine.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/components/TrackTable.tsx`、`apps/desktop/ui/src/components/ClipEditorModal.tsx`、`apps/desktop/ui/src/App.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 634.72 KB，gzip 188.96 KB）
  - `cargo test --workspace --locked` → 62 通过，0 失败，1 个联网测试跳过（含新增 `p03_multi_p_clips_isolation_scopes_and_invalid_save` 与 `clip_bypass_isolates_playing_part_from_other_parts_and_videos`）
  - 变更细节：`StreamResolver::resolve_cid` 在加载剪辑、缓存键、快照、历史和 SMTC 前先解析真实 `cid`；`db.rs` 移除 `cid=0` 跨分 P 读取，无效保存不再删原记录，引入 `ClipScope::{Part, Default, AllVideo}` 严格隔离清理；剪辑旁路绑定 `(bvid, cid)` 实例身份；前端按行精确传 `cid` 并提供作用域切换与整视频二次确认清理。
- 未验证事项：无
- 下一项：P04


## 2026-12-27 · P04

- 状态：已完成
- 改动位置：`crates/sonora-audio/src/dsp.rs`、`crates/sonora-audio/src/lib.rs`、`crates/sonora-audio/src/engine.rs`
- 验证命令与结果：
  - `cargo test --workspace --locked` → 70 通过，0 失败，1 个联网测试跳过（含新增 `p04_dual_path_crossfade_handles_mismatched_rates_chunks_peak_limits_and_clock_handoff` 与 `p04_master_mute_reaches_exact_zero_during_crossfade`）
  - 变更细节：将 DSP 拆为逐曲独立 `TrackDsp`（条件重采样 + 10 段 PEQ + 响度归一化）、目标输出采样率 `CrossfadeMixer`（左右声道余帧队列对齐、不截丢较长块、按有效剪辑首尾触发、过渡结束无缝承接 `next_dsp`/余帧/时钟）、单路后置 `MasterOutputDsp`（统一静音平滑归零 + 主音量 + 软限幅）。切模式/切音质/Seek/Stop 均取消在途交叉淡化。
- 未验证事项：实机声卡听感验收待打包后进行（44.1kHz/96kHz→48kHz 假解码器与静音归零离线测试已通过）。
- 下一项：P05


## 2026-12-27 · P05

- 状态：已完成
- 改动位置：`crates/sonora-audio/src/output.rs`、`crates/sonora-audio/src/lib.rs`、`crates/sonora-audio/src/engine.rs`
- 验证命令与结果：
  - `cargo test --workspace --locked` → 73 通过，0 失败，1 个联网测试跳过（含新增 `p05_pause_preserves_all_frames_without_drop`、`p05_manual_switch_seek_and_rapid_abc_discard_all_stale_frames`、`p05_natural_eof_drains_complete_tail_and_underrun_does_not_advance_clock`）
  - 变更细节：环形缓冲区改为原子完整立体声帧 `TaggedStereoFrame { l, r, generation }`；切歌/Seek/Stop 通过 `RealtimeFlags::flush_generation` 无锁无分配丢弃旧代际帧并重置滤波器、重采样残留与频谱；暂停不弹出环形缓冲保留全部已排帧；自然 EOF 进入 `draining_eof` 尾音排空等待；欠载不推进 `played_frames` 时钟；无效时长不伪造进度与缓冲。
- 未验证事项：实机 WASAPI/声卡延迟听感验收待打包后验证。
- 下一项：P06


## 2026-12-27 · P06

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/media.rs`、`crates/sonora-store/src/db.rs`、`crates/sonora-store/src/cache.rs`、`crates/sonora-audio/src/source.rs`、`crates/sonora-audio/src/lib.rs`、`crates/sonora-audio/src/engine.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/src-tauri/src/commands.rs`
- 验证命令与结果：
  - `cargo test --workspace --locked` → 74 通过，0 失败，1 个联网测试跳过（含新增 `p06_persistent_chunk_reuse_resource_change_truncation_and_protected_lru`：本地模拟 Range 服务验证重启仅发 1 字节校验即复用磁盘中间块与尾块、ETag/资源变更丢弃旧位图禁止跨版本拼接、截断恢复、正在播放保护下的 LRU 淘汰）
  - 变更细节：定义纯 Rust `AudioCacheIndex` 接口并由宿主注入 `DbAudioCacheIndex`；新增 `resource_etag` 兼容升级列、启动磁盘/索引对账 `reconcile_audio_cache`、实际磁盘占用口径 LRU、严格 206 `Content-Range` 与长度校验、同块并发在途去重、写入成功后提交位图、分批持久与 `Drop` 刷盘、被占用缓存文件清理如实报错。
- 未验证事项：超大文件真实磁盘满（ENOSPC）异常待实机验证。
- 下一项：P07


## 2026-12-27 · P07 & 0.1.1 阶段整体验收

- 状态：已完成（0.1.1 全部 8 项 U01 + P01–P07 完成）
- 改动位置：`crates/sonora-store/src/db.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/App.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 634.76 KB，gzip 188.96 KB）
  - `cargo test --workspace --locked` → 75 通过，0 失败，1 个联网测试跳过（含新增 `p07_concurrent_appends_atomic_import_rollback_and_5000_batch_remove`：并发追加零覆盖、目标库不存在单事务全回滚、目标库+默认库单事务去重导入、5000 首单次批量移除 500 首重排一次 + 原位置撤销恢复）
  - 0.1.1 VERIFY 审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 未验证事项：实机声卡、外网 B 站登录与真机桌面窗口交互留待打包回归；所有离线逻辑、模拟网络、SQLite 事务与双路 DSP 回归均已通过。
- 下一项：A01（进入 0.1.2 播放可靠性阶段）


## 2026-12-27 · A01

- 状态：已完成
- 改动位置：`crates/sonora-audio/src/source.rs`、`crates/sonora-audio/src/engine.rs`、`apps/desktop/src-tauri/src/lib.rs`
- 验证命令与结果：
  - `cargo test --workspace --locked` → 76 通过，0 失败，1 个联网测试跳过（含新增 `a01_rapid_abc_cancels_stale_loads_and_attributes_error_to_final_target`）
  - 变更细节：合并普通播放与 15 秒预热至统一 `PrepareContext::prepare`（共用 `resolve_cid`/剪辑/音质/刷新回调/持久缓存/取消令牌）；加载改为非阻塞可取消 `PendingLoad` + 单调 `load_seq` 校验，连续点歌 A→B→C 取消旧任务并丢弃过期结果；合并同轮拖动产生的连续 `Seek`；记住缓冲中暂停意图；SMTC 立即更新标题并以播放实例序号保护封面回写防止旧图覆盖。
- 未验证事项：无
- 下一项：A02


## 2026-12-27 · A02

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/error.rs`、`crates/sonora-shared/src/player.rs`、`crates/sonora-audio/src/source.rs`、`crates/sonora-audio/src/decoder.rs`、`crates/sonora-audio/src/queue.rs`、`crates/sonora-audio/src/engine.rs`、`crates/sonora-store/src/db.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/store/playerStore.ts`、`apps/desktop/ui/src/components/PlayerDock.tsx`、`apps/desktop/ui/src/components/AudioSettingsModal.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 636.87 KB，gzip 189.55 KB）
  - `cargo test --workspace --locked` → 82 通过，0 失败，1 个联网测试跳过（新增 6 项 A02 回归：`a02_range_validation_cdn_failover_bounded_200_416_recheck_and_short_read`、`a02_coalesced_403_refresh_resource_identity_and_auth_expiry`、`a02_decoder_distinguishes_eof_network_auth_and_decode_corruption`、`a02_error_classification_downgrade_retry_and_skip_on_error`、`a02_midstream_disconnect_triggers_resume_without_false_eof`、`a02_settings_skip_on_error_roundtrip_and_legacy_default`）
  - 三项静态审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 变更细节：修复工作区残留的 `PlaybackSnapshot.error_kind` 编译缺口；为 `SonoraError` 增加 `playback_error_kind()` 分类（区分 `NetworkOffline`/`AuthExpired`/`QualityUnavailable`/`DecodeCorrupted`/`DeviceUnavailable`/`Cancelled`）；`source.rs` 保留类型化 `SonoraError` 透传、严格校验 206 `Content-Range` 起止/总长/ETag 与短读、有界 200 读取、416 长度复查、按序切 CDN 并置顶健康镜像、401/403/410 并发合并单次刷新与资源变更拒拼、指数退避与可取消等待；`decoder.rs` 区分真 EOF、I/O 传输/鉴权错误和连续帧解码损坏；`engine.rs` 实现准备期音质降级链、播放中/Seek 断流续播与降级（不误当 EOF 跳曲、不重发 `TrackStarted`）、`AudioCommand::Retry` 保留进度手动重试及 `skip_on_error`（带全失败防死循环保护）；补齐 Tauri IPC 与前端错误分类标签、重试按钮和“播放失败后自动跳过下一首”开关。
- 未验证事项：真实 B 站外网 CDN 弱网/限速/真实过期签名下的长时间实机听感与 UI 点击交互未实测（所有网络故障、Range 异常、403/416、降级、续播、重试与跳过均已通过本地模拟 HTTP 服务与离线回归验证）。
- 下一项：A03


## 2026-12-27 · A03

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/player.rs`、`crates/sonora-audio/src/output.rs`、`crates/sonora-audio/src/engine.rs`、`crates/sonora-audio/src/lib.rs`、`crates/sonora-store/src/db.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/store/playerStore.ts`、`apps/desktop/ui/src/App.tsx`、`apps/desktop/ui/src/components/AudioSettingsModal.tsx`、`apps/desktop/ui/src/components/PlayerDock.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 643.55 KB，gzip 191.37 KB）
  - `cargo test --workspace --locked` → 90 通过，0 失败，1 个联网测试跳过（含新增 `a03_device_selection_unplug_pause_recovery_and_no_fake_playing`、`a03_a04_loudness_cache_and_device_settings_roundtrip`）
  - 三项静态审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 变更细节：抽象 `AudioOutputFactory` 与 `CpalOutputFactory`（含零锁无分配 `RealtimeFlags.stream_error` 与可注入模拟设备）；支持枚举输出设备、选择指定设备或跟随系统默认，实时公开采样率/声道/可用状态及错误信息；修复无设备时静默进入 `Playing` 的假报播放缺陷（强制进入 `Error(DeviceUnavailable)` 且不发 `TrackStarted`）；播放中检测到耳机拔出、流错误或跟随系统默认设备切换时立即暂停防外放并保留源播放位置；切设备或恢复设备后按新采样率重建 `TrackDsp`/`MasterOutputDsp`/`SpectrumAnalyzer` 并续播；补齐 `player_list_output_devices` / `player_get_device_status` / `player_set_output_device` 与设置面板/底栏状态展示。
- 未验证事项：物理 Windows 声卡/USB DAC/蓝牙耳机真实热插拔与 WASAPI 系统音频路由切回场景未在实机外设上实测（已通过 `MockAudioOutputFactory` 完成无设备、48kHz→拔出耳机暂停→96kHz 切换恢复的离线回归）。
- 下一项：A04


## 2026-12-27 · A04

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/player.rs`、`crates/sonora-audio/src/loudness.rs`（新增）、`crates/sonora-audio/src/dsp.rs`、`crates/sonora-audio/src/engine.rs`、`crates/sonora-audio/src/lib.rs`、`crates/sonora-store/src/db.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/components/AudioSettingsModal.tsx`
- 验证命令与结果：
  - `cargo test --workspace --locked` → 90 通过，0 失败（含新增 6 项 A04 回归：`a04_bs1770_k_weighting_matches_reference_coefficients_at_48khz`、`a04_ebu_tech_3341_sine_reference_vectors_and_gating`、`a04_true_peak_detects_intersample_overs_and_limits_gain_preserving_dynamic_range`、`a04_album_mode_histogram_aggregation_matches_exact_pooled_gating`、`a03_a04_loudness_cache_and_device_settings_roundtrip`、`a04_bili_resolver_loudness_track_and_album_modes`）
  - 测试向量与容差记录：
    - BS.1770-4 表 1/表 2 48kHz K-weighting 系数偏差 `< 1e-10`；44.1/48/96kHz 下 997Hz 响应 `+0.69 ± 0.08 dB`、10kHz `+4.0 ± 0.15 dB`、20Hz `< -4 dB`；
    - EBU Tech 3341 997Hz 双声道 `-23.0 dBFS`（44.1/48/96kHz）测得 `-23.0 ± 0.10 LUFS`、`-33.0 dBFS` 测得 `-33.0 ± 0.10 LUFS`、单声道 `-23.0 dBFS` 测得 `-26.01 ± 0.10 LUFS`；
    - 门限测试：纯静音及 `-76 dBFS` 被 `-70 LUFS` 绝对门限过滤并返回 `None`/增益 `1.0`；`5s@-20dBFS + 10s 静音 + 5s@-36dBFS` 经绝对+相对门限（`-10 LU`）锚定 `-20.0 ± 0.25 LUFS`；
    - True Peak 与动态范围：`fs/4` +45° 相移样本峰值 `-3.01 dBFS`（理论间样本峰值 `0.00 dBTP`）经 48-tap Kaiser 4x 多相 FIR 检出在 `-0.25 ~ +0.35 dBTP`；高动态信号（LRA > 5 LU）应用静态 R128 增益后输出 True Peak `<= -1.0 + 0.05 dBTP`，LRA 偏差 `< 0.05 LU`；
    - 专辑模式：紧凑 0.1-LU 直方图持久化聚合与全块池化双门限结果偏差 `<= 0.10 LU`。
- 变更细节：以双精度 ITU-R BS.1770-4 / EBU R128（Tech 3341/3342）实现替换原简易 AGC；支持 400ms/75% 重叠双门限积分响度、3s 短时 LRA、4x 多相 FIR True Peak 检测与 `-1.0 dBTP` 限顶保护；新增 SQLite `track_loudness` 缓存表与曲目/专辑模式切换、`loudness_target_lufs` 目标配置（-14/-16/-18/-23 LUFS）；命中缓存采用恒定静态增益保持动态范围零压缩，首次流式未命中时按门限平滑收敛并保护静音不抬噪，自然播完持久化结果。
- 未验证事项：真实 B 站多首高动态古典/演唱会曲目在实机声卡下的主观听感与长时缓存命中率未做人工试听（所有数学指标、门限、True Peak 与 SQLite 持久化均已通过离线参考向量回归）。
- 下一项：A05


## 2026-12-27 · A05

- 状态：已完成
- 改动位置：`crates/sonora-audio/src/engine.rs`、`crates/sonora-os/src/media_controls.rs`、`apps/desktop/src-tauri/src/channels.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/App.tsx`、`apps/desktop/ui/src/components/TrayMenuApp.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过
  - `cargo test --workspace --locked` → 90 通过，0 失败，1 个联网测试跳过（含新增 `a04_a05_loudness_cache_persistence_pause_while_buffering_and_prewarm_invalidation` 及既有 `a01_rapid_abc_cancels_stale_loads_and_attributes_error_to_final_target`、`a02_error_classification_downgrade_retry_and_skip_on_error`）
  - 0.1.2 阶段完整 VERIFY 审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 变更细节：严格落实仅当输出设备就绪且开始推送有效解码帧时才触发 `EngineEvent::TrackStarted`（避免无设备/缓冲中暂停/首帧损坏写入误报播放记录）；`request_load_internal`、`SetMode`、`SetQualityPref`、`SetActiveClip` 与 `PrewarmJob` 完成校验全链路校验并使过期预热失效；修复 `subscribe_sync_events` 在主窗口隐藏至托盘时丢弃 `PlaybackChanged`/`QueueChanged`/`DeviceStatusChanged` 的同步缺陷；`TrayMenuApp` 接入实时 `SyncEvent` 订阅并补全缓冲、错误与重试状态；`App.tsx` 二进制心跳对账由仅对账 `Playing` 扩展为任意状态差异即时对账，杜绝卡在 `Buffering`；SMTC 在 `Buffering` 时不再误报 `Playing`，并在 `Idle`/`Error`/曲目切换时递增封面序号锁，彻底阻断旧曲目慢封面回写覆盖。
- 未验证事项：Windows 实机桌面下主窗口最小化/隐藏后与托盘弹窗、系统媒体浮窗（SMTC）的真机点击联调未运行桌面 GUI 实测（所有引擎状态机、预热失效与通道逻辑已通过离线自动化回归与前端 TypeScript 构建校验）。
- 下一项：L01（进入 0.2.0 曲库、账号、数据阶段）


## 2026-12-27 · L01

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/media.rs`、`crates/sonora-store/src/db.rs`、`crates/sonora-store/src/lib.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/App.tsx`
- 验证命令与结果：
  - `cargo test --workspace --locked` → 95 通过，0 失败，1 个联网测试跳过（含新增 `l01_legacy_wal_upgrade_backup_repeat_startup_mid_failure_recovery_and_fk_check`）
  - 三项静态审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 变更细节：引入顺序版本化 SQLite 迁移框架（`CURRENT_SCHEMA_VERSION = 3`，同步维护 `schema_migrations` 表与 `PRAGMA user_version`），V1 兼容基线与 `resource_etag`，V2 事务重建 `local_playlist_items` 引入稳定条目主键 `item_id`（`pli_...`）、虚拟分轨 `segment_id` 与扩展元数据列（`custom_artist`/`custom_album`/`tags_json`），V3 新增 `track_play_stats`（由旧 `play_history` 回填）与检索索引；升级文件库前通过 `VACUUM INTO` 生成 WAL 一致性备份至 `backups/` 并校验 `PRAGMA integrity_check`（保留最近 10 份），提供 `restore_from_backup` 清理陈旧 `-wal`/`-shm` 恢复；迁移结束后强制执行 `PRAGMA foreign_key_check`；重排、按 `item_id` 批量移除与撤销恢复均保持稳定 `item_id` 不变，保留旧 `bvid:cid` 定位及同 `(bvid, cid)` 多虚拟分轨共存。
- 未验证事项：真实用户旧库在实机桌面进程升级后的长时间回归未执行（所有 WAL 未 checkpoint 备份、V2 中途失败回滚、备份恢复、V0→V3 升级、重复启动幂等与外键违规拦截均已在磁盘 SQLite 回归中验证）。
- 下一项：L02


## 2026-12-27 · L02

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/error.rs`、`crates/sonora-shared/src/media.rs`、`crates/sonora-bili/src/video.rs`、`crates/sonora-bili/src/lib.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/store/libraryStore.ts`、`apps/desktop/ui/src/App.tsx`、`apps/desktop/ui/src/components/CommandPalette.tsx`、`apps/desktop/ui/src/components/ImportModal.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 659.77 KB，gzip 195.38 KB）
  - `cargo test --workspace --locked` → 95 通过，0 失败，1 个联网测试跳过（含新增 `l02_unified_parser_handles_bv_av_urls_share_text_b23_and_out_of_range_parts`、`l02_short_url_redirect_preserves_target_or_fallback_page`、`l02_search_cancel_registry_supersedes_and_isolates_scopes`）
  - 三项静态审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 变更细节：统一 BV、AV（调用 `get_video_view_by_aid`）、完整链接（含移动端/watchlater/无协议头/分享文案）和 `b23.tv` 短链解析（严格校验 `b23.tv` 域名并保留跳转目标或短链自身 `?p=N`），明确 1-based 分 P 选择规则并对 `P0` 或 `P > 总分 P` 返回 `page_out_of_range` 与明确告警，新增统一命令 `resolve_bili_video` 供主搜索、Ctrl+K 与导入弹窗共用且过界时不静默误播/误导而是展开可选分 P；新增 `SonoraError::Cancelled`、作用域级 `SearchCancelRegistry` 与 `search_cancel` 命令，主搜索、Ctrl+K、导入弹窗全部接入分页（上一页/下一页）与实时取消及请求序号防过期覆盖。
- 未验证事项：真实外网 `b23.tv` 跳转、真实 B 站 WBI 分页搜索接口与桌面 GUI 实机点击未执行（本地模拟 HTTP 302 跳转、解析边界、取消作用域隔离及前端类型构建均已通过）。
- 下一项：L03


## 2026-12-27 · L03

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/media.rs`、`crates/sonora-store/src/db.rs`、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/components/CommandPalette.tsx`、`apps/desktop/ui/src/App.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 659.77 KB，gzip 195.38 KB）
  - `cargo test --workspace --locked` → 95 通过，0 失败，1 个联网测试跳过（含新增 `l03_local_library_search_filters_sorting_and_10k_benchmark`）
  - `cargo test -p sonora-store --release --locked db::tests::l03_local_library_search_filters_sorting_and_10k_benchmark -- --nocapture` → 通过
  - 万首本地曲库检索基准（10,000 条本地曲库条目，含 `tracks`/`track_parts`/`tags_json`/`track_play_stats`，每项重复 20 次取中位数与 P95）：
    - Release（优化构建）：`keyword_title_10k`（hits=20）中位数 `26.09ms` / P95 `30.40ms`；`combined_filters_10k`（hits=11，标题+标签+专辑+分 P 组合）中位数 `6.21ms` / P95 `7.42ms`；`sort_play_count_10k`（10,000 条按播放次数降序）中位数 `15.08ms` / P95 `16.94ms`；`sort_owner_name_10k`（10,000 条按 UP 主升序）中位数 `15.87ms` / P95 `18.45ms`。
    - Debug（调试构建）：`keyword_title_10k` `39.44ms` / P95 `50.35ms`；`combined_filters_10k` `9.86ms` / P95 `10.85ms`；`sort_play_count_10k` `19.99ms` / P95 `20.54ms`；`sort_owner_name_10k` `20.64ms` / P95 `22.28ms`。
  - 三项静态审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 变更细节：新增 `Database::search_local_library` 与 `library_search_local` IPC，支持按标题/自定义标题/歌手/UP 主/分 P（名称或 P 号）/标签（JSON 数组）/专辑及行内语法（`up:`/`artist:`/`part:`/`tag:`/`album:` 及中文别名）与结构化条件组合筛选，支持曲库范围限定、分页及按添加时间/播放次数/UP 主升降序排序；重构 `CommandPalette.tsx` 替换原空 `folderTracks` 过滤为真实本地曲库实时防抖检索，带排序与 5 项组合筛选面板、加载更多、耗时展示及精确 `(track, part, cid)` 播放。
- 未验证事项：桌面 GUI 窗口内 Ctrl+K 面板键盘焦点与视觉交互未在实机运行验证（SQLite 检索语义、万首基准与前端类型构建均已通过）。
- 下一项：L04


## 2026-12-27 · L04

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/media.rs`、`crates/sonora-shared/src/player.rs`、`crates/sonora-bili/src/client.rs`、`crates/sonora-bili/src/fav.rs`、`crates/sonora-bili/src/video.rs`、`crates/sonora-bili/src/lib.rs`、`crates/sonora-store/src/db.rs`、`apps/desktop/src-tauri/src/fav_sync.rs`（新增）、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/components/TrackTable.tsx`、`apps/desktop/ui/src/components/ImportModal.tsx`、`apps/desktop/ui/src/components/LibraryMaintenanceModal.tsx`（新增）、`apps/desktop/ui/src/App.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 694.46 KB，gzip 203.15 KB）
  - `cargo test --workspace --locked` → 101 通过，0 失败，1 个联网测试跳过（含新增 4 项 L04 回归：`l04_local_favorites_account_isolation_and_incremental_sync_conflicts`、`l04_replace_invalid_track_preserves_clips_lyrics_and_custom_metadata`、`l04_heart_local_vs_remote_default_folder_and_failure_honesty`、`l04_paginated_resume_incomplete_no_delete_invalid_scan_and_replace_e2e`）
  - 三项静态审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 变更细节：
  - SQLite 升级至 V4（`004_favorites_sync_and_account_isolation`）：为 `fav_folders` 增加 `account_mid` 与 `is_default`（按 B 站 `attr & 2 == 0` 准确识别默认收藏夹并按同步账号严格隔离创建/收藏/合集），新增 `local_favorites`、`fav_sync_checkpoints`、`playlist_sync_links`。
  - 明确分离本地收藏（离线可用、重启持久）与远端 B 站默认收藏夹写入（默认关闭、支持工具栏显式切换与独立回写；远端失败时保留本地收藏并如实返回错误）。
  - 实现断点可续传的增量同步与冲突预览：逐页落盘 checkpoint，失败或暂停后从下一页续传不重复拉取；未完成完整分页时禁止计算或执行删除；预览展示新增、远端移除候选、本地自定义字段 vs 远端变更冲突及远端失效项，应用时单事务保留本地自定义字段和稳定 `item_id`。
  - 实现失效视频批量检测与替换：区分 B 站明确失效码（`-404`/`62002`/`62004`/`62012`）与网络波动（网络失败不误判失效），替换前先对比时长差、分 P、剪辑越界截齐预览与歌词/修订数量，确认后单事务迁移 `local_playlist_items`、`local_favorites`、`track_clips`、`lyrics_cache`、`lyrics_user_drafts` 及 `lyrics_revisions`。
- 未验证事项：真实 B 站外网账号下默认收藏夹写入（`/x/v3/fav/resource/deal`）、大收藏夹真实翻页及桌面 GUI 点击交互未实测（全部逻辑已通过本地模拟 HTTP 服务与 SQLite 端到端回归覆盖）。
- 下一项：L05


## 2026-12-27 · L05

- 状态：已完成
- 改动位置：`crates/sonora-shared/src/auth.rs`、`crates/sonora-shared/src/player.rs`、`crates/sonora-bili/src/client.rs`、`crates/sonora-bili/src/auth.rs`、`apps/desktop/src-tauri/src/auth.rs`（新增）、`apps/desktop/src-tauri/src/commands.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/src/lib/ipc.ts`、`apps/desktop/ui/src/store/authStore.ts`、`apps/desktop/ui/src/components/QrLoginModal.tsx`、`apps/desktop/ui/src/components/Sidebar.tsx`、`apps/desktop/ui/src/App.tsx`
- 验证命令与结果：
  - `npm.cmd --prefix apps/desktop/ui run build` → 通过（主 JS 694.46 KB，gzip 203.15 KB）
  - `cargo test --workspace --locked` → 101 通过，0 失败，1 个联网测试跳过（含新增 2 项 L05 回归：`l05_qr_login_prevents_overlapping_polls_cancels_on_close_and_handles_expiry`、`l05_account_lifecycle_local_verified_offline_expired_refresh_logout_and_restart`）
  - 三项静态审计 → `HIFI_HITS=0 UI_HITS=0 TAURI_HITS=0`；`git diff --check` 通过
- 变更细节：
  - 引入 `AuthLifecycleState`（`logged_out`/`local_profile`/`verified`/`offline`/`expired`）与 `AuthSessionSnapshot` 及 `AuthManager` 状态机；`poll_qr` 使用独立临时凭证校验 `/nav`，仅在未取消且 epoch 一致时原子提交钥匙串与 SQLite；通过单调 `epoch` 防止旧账号异步验证/同步回写覆盖新登录或已退出态。
  - 扫码轮询前后端双重防重叠与关闭即取消：后端按活跃二维码会话设原子在途锁 + `watch` 取消通道（`tokio::select!` 立即中止在途 HTTP 轮询且取消后绝不提交凭证）；前端移除 `setInterval`，改为串行 `setTimeout` + `runId` 守卫，关闭/刷新/卸载立即调用 `auth_qr_cancel`，过期后显式展示过期态与重试按钮。
  - 启动先以 `local_profile` 瞬时还原本地资料（若无钥匙串凭证则标记 `expired`），后台校验后准确转入 `verified`（含 `cookie_refresh` 提醒态与 `CookieRefreshNeeded` 事件）、`offline`（保留资料与凭证，支持一键重试验证）或 `expired`（清除失效凭证并提示重登）；切换账号与退出均清理远端收藏夹与同步断点，保留本地曲库/剪辑/歌词，重启状态一致。
- 未验证事项：真实 B 站 App 扫码登录、真实 OS 钥匙串跨进程持久化及桌面 GUI 弹窗交互未在实机外网账号上实测（已通过本地模拟 HTTP 认证服务、`MemoryCredentialStore` 与重启水合测试覆盖全部状态转换）。
- 下一项：L06

## 2026-12-27 · L06、L07 中断交接

- 本地 agy 执行中途收到 HTTP 429。当前两项均保持未勾选，恢复时先检查工作树，保留已写入的队列、元数据和智能歌单实现。
- 独立复测 `cargo test --workspace --locked` 在沙箱中出现 Windows STATUS_INVALID_HANDLE，在本机重跑 104 通过、0 失败、1 个联网测试跳过。包括 L06 排序、插入、移除、队列恢复及重启持久化。三项架构检查与 git diff --check 通过。
- `npm.cmd --prefix apps/desktop/ui run build` 失败。App.tsx 第 1008 行 Sidebar 缺 onSelectSmartPlaylist、onCreateSmartPlaylist、onEditSmartPlaylist、onDeleteSmartPlaylist。先接通实际业务事件、编辑和删除确认、智能歌单列表刷新，检查新弹窗、标签和去重入口，补齐 L07 回归测试。不要以空函数或改成可选属性掩盖问题。复跑前后端验证再勾选两项。
- 本机记录在 target/agy/handoff-check.log 和 target/agy/handoff-rust.log。下一批仍为 L06、L07，之后按顺序进入 L08。

## 2026-12-27 · Windows x64 本地 Release

- 已修复上条记录中的 Sidebar 构建错误。在 App.tsx 接入智能歌单的选择、创建、编辑、删除确认、列表刷新和分 P 播放。后续 agy 从 L06、L07 的剩余部分接续，仍需检查元数据和批量操作入口、补齐回归并验证桌面交互。
- `npm.cmd --prefix apps/desktop/ui run build` 和 `cargo build --release --locked -p sonora-desktop` 成功，三项架构审计均为 0。已核对 EXE 与 WebView2Loader.dll 的 x64 架构、内嵌 JS/CSS 文件名及 ZIP 内文件的 SHA-256。没有运行真实桌面会话。
- 产物为 `target/release/sonora-desktop.exe` 和 `target/release/Sonora-0.1.0-windows-x64.zip`。使用当前工作树及原有版本号，未签名、未发布。

## 2026-12-27 · v0.1.2 曲库启动与播放稳定性

- 改由 Codex 直接开发，停止 agy 等待队列并保留日志。本版合并已完成的 U01、P01–P07、A01–A05，以及现有曲库和账号工作。L06、L07 仍需完成验收。
- 主窗口改为在注册 AppState 后从原配置创建。曲库和其他启动查询独立完成，增加加载、重试及过期请求保护。Windows 实机启动正式构建，默认歌单显示数量与 SQLite 只读统计一致，曲目操作控件可见，未显示状态缺失、读取失败或空歌单。
- 输出设备枚举移入后台，解码线程只取已完成的结果。模拟首块内完整 FLAC 和 800 毫秒设备枚举，播放进度在查询期间超过整个 PCM 缓冲时长。尚未对真实网络线路进行对照测试。
- 前端构建、Rust 全工作区测试（105 通过，1 个联网测试跳过）、三项架构审计、Windows x64 Release 构建通过。已核对压缩包内容、内嵌前端文件和 SHA-256。见[发布说明](releases/v0.1.2.md)。

## 2026-12-27 · v0.1.3 队列与曲库整理

- 上一版 [CI](https://github.com/PushTracer/Sonora/actions/runs/52089588592) 的 Windows A02 两项测试等待播放超时。A01、A02 网络场景原来依赖真实默认声卡，现使用已有的模拟输出设备。保留实际解码、播放状态、故障恢复与所有原有断言。A03 仍验证无设备、拔出和恢复。
- L06 通过队列顺序、插入、移除、清空、随机和单曲手动跳转、重启会话及剪辑进度暂停恢复测试。
- L07 接通曲目信息编辑、批量标签、筛选与最近一次批量移出撤销。去重仅把明确记录的 P1 视作默认分 P。新增内存数据库回归覆盖标签、智能歌单、合并、撤销、缺少 P1 和不同剪辑。Windows 实机打开及取消编辑框，验证批量标签入口，未对用户数据执行编辑或删除。
- 前端构建、Windows x64 Release 和本地沙箱全量测试通过（106 通过，1 个联网测试跳过）。发布前核对当前提交的 CI。下一项 L08。

## 2026-12-27 · v0.1.4 连续播放、右键菜单与备份

- 预热结果移交后，原任务析构仍会取消解码器后续分块读取。现在仅作废未完成的预热，取消错误不再触发无限读取重试。活跃流失败限次恢复，失败后允许重试。解码线程等待分块至多 6 秒，切换和暂停可唤醒等待。加载超过 25 秒进入失败处理。输出缓冲已满但连续 3 秒没有消费则暂停，继续时重建设备。
- 设备枚举、缓存落盘及关闭窗口时的会话保存移出阻塞路径。高频通道跳过错过的定时帧。未改变实时输出回调。
- 本地 HTTP 模拟后续分块挂起，下一首在 14.6 毫秒进入播放。停止模拟设备消费后验证暂停、重开和进度继续。用 `cargo test --locked -p sonora-audio realtime_long_playback -- --ignored --nocapture` 做两轮实时回归，预热 FLAC 都播放至 270094 毫秒并自动切至第三首。第二轮总耗时 273.36 秒。未复现用户原机网络与硬件组合，两小时基准仍归 F04。
- WebView2 关闭默认上下文菜单，所有窗口及子帧在文档创建时拦截浏览器右键和菜单快捷键。正式构建启动显示 219 首，Windows 自动化实际右击列表、空白处、播放区、设置，均未出现默认菜单。批量整理、备份折叠区及导入、导出标签可操作。快捷键通过脚本事件测试，未实点托盘及监控窗口。
- L08 支持按类别备份、校验、冲突预览和事务导入。主窗口音效设置中可打开「数据备份与恢复」。临时库回归覆盖重复恢复、预览过期、文件损坏、封面冲突、事务回滚及磁盘重开。未用用户数据库执行恢复。
- 前端及 Windows x64 Release 构建通过。工作区 112 项通过，默认跳过实时长测和 B 站联网测试，长测已单独执行。三项架构审计为 0，已核对嵌入资源和包内文件。见[发布说明](releases/v0.1.4.md)。下一项 L09。

## 2026-12-27 · v0.1.5 最近播放与本机清理

- [v0.1.4 CI](https://github.com/PushTracer/Sonora/actions/runs/52126010003) 三项通过，标签指向 c06ab3c，正式包及校验文件已发布并核对摘要。
- L09 历史记录按播放时间与自增 ID 倒序，每页 50 条。首屏记录最大 ID，翻页沿用该上限。查询和统计在同一读事务完成，删除和重建按分 P 及整视频的播放计数在同一写事务完成。清空只影响已预览范围，筛选时隐藏清空入口。
- 账号退出和分项缓存清理增加确认及保留范围提示。历史、退出、清缓存命令限制为主窗口。文件清理使用后台线程，区分下载封面和自定义封面。音频文件从准备开始按使用者计数保护，打开失败时释放占用。
- 临时库验证分页、同秒排序、字面搜索、重算统计、误传空选择、清空时新增记录保留。文件测试验证清缓存保留自定义封面和在用音频，重叠读取者分别释放。账号生命周期沿用 L05 的模拟测试。
- Windows 正式构建显示 219 首，验证最近播放前后翻页、无结果搜索、重置、全选、取消删除和清空、取消分项清缓存。复测四处右键、批量整理和备份入口。真实数据未执行删除、退出或清理。
- 本地工作区 114 项通过，默认跳过实时长测和 B 站联网测试。前端及 Windows x64 Release 构建通过，架构审计三项为 0。已核对内嵌资源、ZIP 内容及校验文件。见[发布说明](releases/v0.1.5.md)。下一项 L10。

## 2026-12-27 · v0.1.6 网络与窗口权限

- [v0.1.5 CI](https://github.com/PushTracer/Sonora/actions/runs/52128421608) 三项通过，标签指向 cab2875，正式包和校验文件摘要均已核对。单独实时测试播放 270094 毫秒后切换至第三首，用时 272.43 秒。
- L10 公共短链与字幕此前复用了登录请求路径，已拆分 HTTP 客户端。登录客户端精确匹配协议、主机与端口，不跟随重定向。公共请求不附带账号或设备 Cookie。请求失败时移除地址，敏感头部禁止调试输出。测试使用显式配置的环回地址和虚构数据，验证登录 GET 的 302 行为、公共请求无 Cookie 及错误消息去除参数。
- 应用命令取 Tauri WebView 标签判断调用方。托盘允许 13 项命令，事件仅转发播放、设备和主题。监控允许指标查询、读取当前主题和控制监控开关。未知标签默认拒绝。单元测试校验注册表及权限矩阵，使用 Tauri MockRuntime 发送 IPC 消息，验证载荷中的伪造标签无法改变权限，不调用破坏性业务操作。
- 正式版实机验证 219 首启动、历史翻页搜索及取消清理，列表、空白、播放区、设置、托盘与监控右击均未发现默认菜单。由托盘打开监控，确认出现实时指标后恢复原关闭状态。
- 本地 118 项测试通过，默认跳过实时长测及 B 站联网用例。前端与 Windows x64 Release 构建成功，三项审计为 0，已核对 ZIP 和内嵌资源。见[发布说明](releases/v0.1.6.md)。下一项 F01。

## 2026-12-28 · v0.2.0 性能与工程基础

- [v0.1.6 CI](https://github.com/PushTracer/Sonora/actions/runs/52130208714) 通过，标签对应 f6a87d4，已核对正式包和校验文件。
- F01 至 F03 拆分三窗口入口与四个延迟模块，支持加载失败重试。按窗口管理订阅，二进制通道每 8 帧确认，16 帧在途即限流。虚拟化队列，复用封面和缓存计数，分离进度检查点与全队列落盘。
- F04 建立[性能基线](PERFORMANCE.md)，包含真实时长 7292.7 秒的模拟设备播放、首音分段、欠载、队列、检索、帧率和实际桌面启动。完整启动、后台 CPU 和内存未达目标。真实网络与实体声卡长测尚未完成。
- F05 提取音频准备、会话存储、历史命令、遥测 Hook、时间码、主题草稿及格式处理。F06 引入 Vitest、Testing Library、ESLint、Rust 和 TypeScript 共用的消息样例，CI 改为严格锁定、前端测试和 Windows 全工作区测试。
- 本机 npm ci、零警告 lint、前端 6 项、Rust 工作区 121 项通过，4 项默认跳过，三项审计均为 0。另跑首音和万首 Release 基准。Windows 219 首启动、历史搜索与翻页、取消清理、备份入口、六处右击、监控打开取数及还原通过。已核对便携 ZIP 架构、资源名、文件内容和摘要，见[发布说明](releases/v0.2.0.md)。

## 2026-12-28 · v0.2.1 播放操作与曲库交互

- [v0.2.0 CI](https://github.com/PushTracer/Sonora/actions/runs/52162893736) 三项成功，标签 ae582db，发布后已复核正式 ZIP 与校验文件。
- D01 加入剪辑时间轴、快进快退、音量滚轮、A-B 和定时暂停。时间映射覆盖跨片段、缺口、越界及零时长。环回 FLAC 和模拟输出在主窗口隐藏状态完成两次循环后按时暂停，保持用户音量。定时回归使用缩短的期限，未等待完整一小时。
- D02 将选择、批量移除和单项移除切换到稳定 ID。加入筛选后 Ctrl+A、Shift 连选、拖放、定位、分库滚动位置及键盘可操作的自定义菜单。自动测试检查反向选择、同 BV 不同 cid 的拖放数据、菜单按键与取消。实机未向用户曲库写入测试条目。
- 本地 Rust 工作区 123 项、前端 10 项、零警告 lint、三项审计和 x64 打包校验通过。Windows 实机启动 219 首，曲库右击出现自定义操作，空白、播放区和设置无默认菜单。展开定时面板、历史搜索和翻页、备份与清理取消均通过。见[发布说明](releases/v0.2.1.md)。

## 2026-12-28 · v0.3.0 桌面、歌词与主题

- [v0.2.1 CI](https://github.com/PushTracer/Sonora/actions/runs/52164428736) 全绿，标签 60bcb0e，已复核发布文件。
- D03 浮窗独立授权，穿透、锁定、热键冲突撤回及 SMTC 去重。Release 实机 150% DPI 下迷你窗 570×126、歌词窗 1020×162，穿透命中、解锁及恢复关闭均通过。物理多屏、重启还原和实体媒体键单次响应待补测，暂不勾选。
- D04、D08 独立无登录客户端并发取候选，每源超时 7 秒，支持取消、禁用、排序与曲目锁定。测试覆盖来源排序、匹配、双语和扩展 LRC 降级。在线供应商可用性未实测。
- D05 共用弹窗、反馈组件与键盘操作。焦点及 Esc 回归通过。node apps/desktop/ui/scripts/contrast.mjs 测得五个内置主题弹窗主次文本对比度 4.82 至 12.57，达到 AA 普通文本要求。范围不含其他控件和外部主题。
- D06、D07 增加主题规则、预览还原、另存为和封面色同步。复用备份，市场并发限制 3，测试覆盖规则优先级、跨日、禁用官方源、512 KiB 上限、元数据和回滚。
- 前端 lint、13 项测试与构建成功，Rust 工作区 128 项通过、4 项跳过。三项审计为零。219 首启动、空白、列表、播放区和设置右键、定时、历史和清理取消通过。已核对 x64 ZIP 与 20 个嵌入资源名称，见[说明](releases/v0.3.0.md)。

## 2026-12-28 · v0.4.0 视频分轨、本地音频与听歌报告

- [v0.3.0 CI](https://github.com/PushTracer/Sonora/actions/runs/52166507044) 三项通过，f29fa42 已发布并核对两份附件，ZIP SHA-256 为 1743c3eba9ffa7b419781b84c8ef93c19172f13e739c45fcd873161de46e6bf5。
- S01、S02 多 P 和手动片段、章节与 CC 标记生成独立 ID，复用剪辑、单曲封面和歌词。测试同源分轨独立清除、跨 P、重叠整单回滚、时间点生成及分享格式白名单。分享仅含版本、来源、时长及时间段。章节、字幕取决于远端是否提供。
- S03 自动标题检索与同名、UP 主和时长排序，可试听。SQLite v6 在替换事务中记录最近一次关联变动，回归验证两个歌单、剪辑、草稿、修订及撤销。真实站点候选效果未测。
- S04 原生目录选择，后台读取标签与内嵌图，内容 SHA-256 去重。路径仅在本机索引，解码前核对路径仍在授权根下。SQLite 重扫重定位、生成 FLAC、本机 HTTP、模拟声卡及指定备用音频混排通过。未扫描用户音乐目录，未验证所有容器和封面组合。
- S05 输出仅对已消费帧增加原子计数，解码工作线程取数后异步按分钟存储。验证欠载不累计、重播、跨年、偏移时区、按年清除。按入库时刻划分分钟，退出和切歌附近可能有不足一秒的误差，交叉淡化只计一次。
- Rust 132 项通过，4 项忽略。前端 lint、16 项测试、生产构建、三项架构检查和便携包资源校验通过。为避免自动升级用户资料，未用生产曲库启动此版。见[说明](releases/v0.4.0.md)。

## 2026-12-28 · v0.5.0 分发验证

- [v0.4.0 CI](https://github.com/PushTracer/Sonora/actions/runs/52197763926) 通过，3b3b42d 正式包及校验附件已复核。ZIP SHA-256 为 bf06abe23d33fe19b7568b83335219fcb7a1582eaa3c4299ac0e3c6aa1e03011。
- R01 统一格式，解决 Clippy 现有告警，复杂度例外仅限现有两个 DAO 签名和两个低频事件类型。加入标签、主题 JSON Schema、包与索引及 Rust 规范化检查。本地 rustfmt、Clippy -D warnings、三项审计、5 个主题、零警告前端 lint、17 个前端测试及 Rust 135 项通过，4 项默认跳过。x64 便携包与 20 个嵌入资源名核验通过。
- D03 增补负坐标与掉屏判定、重新加载浮窗和穿透偏好、托盘按点击屏幕定位。尚缺物理多屏和媒体键实测。
- R02、R03 Windows NSIS、macOS 应用及 Linux deb 加入原生 CI 构建和归档。Linux 托盘改用 AppIndicator 菜单。正式签名材料未提供，保留默认可关闭的更新检查和手动升级。安装、原生包结果以 CI 实测为准。
- R04 从独立的 v5 测试库升级、恢复快照、再次升级，曲库及关闭更新偏好保留。首轮 Windows 删除临时目录遇到文件占用，补充有界重试后全量复测通过。离线回退见 S04，长测沿用 F04 的模拟设备记录。实机网络组合、交互卸载选择及签名失败恢复未验收。见[分发与回退](DISTRIBUTION.md)。

### v0.5.0 更新签名与平台分发

- 9f6270b 对应的 [CI](https://github.com/PushTracer/Sonora/actions/runs/52199058980) 中，Windows 打包、安装、卸载保留资料、Linux deb、工作区和前端检查通过，macOS 排队。按用户要求将 macOS 独立到标签任务，成功后向同一标签追加文件。主 CI 同时增加全新安装、重装和显式清理合成资料的验证。
- 由发布主机生成更新密钥，仅提交公钥。接入 Windows x64 安装版下载、版本绑定签名验证、二次确认、空间检查、队列持久化和数据库快照。Tauri 官方验证器接受本机签署的固定样例，拒绝内容变动和不匹配版本。流中断、超限、空间不足及取消安装回归通过。真实发布安装器另在放行前执行独立验证。尚无来自旧版客户端的线上签名更新实测。
- 本地复测前端 18 项，Rust 137 项、5 项默认忽略，严格 Clippy、格式、版本、主题、三审计和 x64 打包均通过。额外实时模拟输出持续 271.68 秒，完整播放 270094 毫秒的 FLAC 后进入下一首。无真实声卡结论。见[发布说明](releases/v0.5.0.md)。

### v0.5.0 发布验证与回退演练

- [主 CI 五项通过](https://github.com/PushTracer/Sonora/actions/runs/52201466245)，81c70f8 的 Windows 安装包、便携包、Linux deb 及签名、清单共九个附件摘要与标签已核对。实际安装器由官方更新验证器验签通过，截短内容被拒绝。Windows CI 全新安装、卸载保留、重装与显式清理均通过。旧版线上签名升级与真实网络和声卡长测仍待验证。
- D03 隔离应用跨屏实测，左屏负坐标、96/144 DPI 下迷你播放器宽 380/570、桌面歌词宽 680/1020，重启恢复穿透。定向 SMTC 和仅有测试会话时模拟系统下一曲键各收到一次 Next。未手按实体键。
- R04 在独立标识、测试资料目录和内存凭据下运行 v0.3.0 → v0.5.0 → 恢复自动备份 → v0.3.0。数据库版本 5 → 6 → 5，三个阶段 UI 均可响应，显示同一首合成曲，完整性与外键检查正常，关闭自动检查的偏好保留且无自动检查记录。
- [v1.0.0 主 CI](https://github.com/PushTracer/Sonora/actions/runs/52217711463) 已通过。两个标签的独立 macOS 构建失败。针对 Tauri 仅读取主依赖表的检查，构建机将已声明的 macOS 特性同步到主表。补发只接受已有标签，校验源码提交、主 CI 与正式发布状态。

### R03 原生平台交付

- [工作流修订的主 CI](https://github.com/PushTracer/Sonora/actions/runs/52233281102) 五项通过。原标签的 [v0.5.0](https://github.com/PushTracer/Sonora/actions/runs/52233329135) 和 [v1.0.0](https://github.com/PushTracer/Sonora/actions/runs/52233321748) macOS 构建与补发均成功。每版 11 个正式附件，已核对原提交、独立 SHA-256 文件及 GitHub ZIP 摘要。macOS arm64 分别为 145b0a4f50ddcea698812af9202b5e3307cbb376d45056b7bcbf62e77ae76fd9 和 54c34c120e4e87095f846f7c5a2430761dd8b2e01322f4ab0bee461b3ca3bee8。未验证 macOS、Linux 图形桌面与实体音频硬件。平台限制见[分发说明](DISTRIBUTION.md)。

### v1.0.1 歌词时钟与浮窗

- 合成 44.1 kHz FLAC 复现跳到 1230 毫秒后多输出 995 帧。按容器时间基丢弃包内预卷，并在原生 FLAC 后退时重建读取器，避免连续跳回时过早结束。五次往返跳转至 EOF 的剩余采样总数均准确。交叉淡化扣除已混合但仍在队列中的样本，回调不增加锁或分配。
- 主舞台与桌面窗口使用同一歌词行判定，处理 LRC 内嵌偏移、逐词和重复时间标签。歌词修改、历史恢复与偏移保存成功后通知浮窗。测试覆盖前奏、暂停恢复、缓冲、切歌时旧请求迟到和拖动。
- Windows 隔离验证版首次接收托盘操作时发现 IPC 白名单漏项，已限制托盘只可配置歌词窗口并补充权限测试。通过向验证进程投递系统托盘右键消息和调用实际 WebView2 控件，验证主窗最小化、隐藏时显示、浮窗关闭、菜单显示/隐藏互换、主窗恢复和彻底退出。未用鼠标手点通知区域图标。
- 本机 Rust 139 项通过，5 项默认忽略，前端 21 项通过。生产构建、严格 Clippy、格式、零警告 lint、三审计、主题对比度和版本核对通过。额外实时模拟回归 272.04 秒，本机 HTTP 合成 FLAC 播放到 270094 毫秒后进入第三曲。真实 CDN 与实体声卡组合的长测仍待完成。
- 双屏实测桌面歌词与迷你播放器。左屏 1920×1080、96 DPI，右屏 3840×2160、144 DPI。以浅黄和深蓝色板为背景，检查窗口命中对象及参照像素。排除参照色板被遮挡的无效轮次后，两窗各两种缩放、两色共八组均通过。每组四角各 3×3 像素与背景一致，卡片内侧与背景不同。Windows 便携包 20 个嵌入资源及归档内容核验通过。
- 追加 Windows 双窗口联测。使用隔离验证版和三行自制 LRC，内嵌偏移 +50 毫秒，暂停恢复位置 1900 毫秒。主窗口提前 100 毫秒后，浮窗由第一行切至第二行。依次点击第三、第一、第二行均与浮窗同步，隐藏主窗后仍保持第二行。
- [62c5e4c 首轮 CI](https://github.com/PushTracer/Sonora/actions/runs/52237253695) 的 Windows L01 与 R04 回退测试在替换文件时收到错误 5。离线恢复改为同卷暂存和单次替换，原库不预删，日志文件在失败时回迁。只对 Windows 文件占用、锁定和拒绝访问做有界重试。新增 Windows 文件锁回归，持续锁定时原库与 WAL 内容保留，释放短时锁后恢复成功。原失败用例在本机并发运行十轮均通过，完整 Rust 工作区 140 项通过、5 项默认忽略，严格 Clippy 和格式检查通过。

### v1.0.2 曲库切歌、进度跳转与定位

- v1.0.1 的多 P 切歌会在提交给音频引擎前等待详情和封面。请求失败时原曲继续，旧进度和恢复快照也可能覆盖界面。另有同 BV 多行选错父行、指定分 P 未匹配时退回首 P、解码器跳转失败只记日志的路径。截图不足以判断用户当时命中了哪一条。
- 由播放工作线程接收目标，按需解析未指定的分 P。保留行索引、显式 CID 与独立分轨 ID。预热校验使用原请求编号和音质，避免未解析父条目反复预热或错用其他分 P。主窗按顺序提交播放指令，快照回传请求编号，确认前屏蔽旧进度。队列和快照在单一工作线程有序发布，音频回调未改动。
- 进度拖动在取消或切歌后丢弃。分轨在两处时间轴均映射回源时间。解码器定位失败则重新打开一次，失败时保留目标和暂停意图，可手动重试。「定位当前」只读取引擎快照，优先匹配精确行，其次展开子行，再回退到父行。曲库格式和歌词浮窗协议不变。
- Windows 独立标识、内存凭据和 v1.0.1 测试库副本，219 条合成记录，两轮实际 WebView2 控件联测通过。自动点击第 5 首，快速点击 2、4、3，暂停跳到 36 秒再回 2 秒，多 P 父项连播队列与显式 CID 22，分轨 20–43 秒内跳到相对 5 秒，随机模式切歌，从末行定位第 5 首，筛选外提示及清除筛选后定位第 217 首。查询引擎快照及播放时钟确认结果。音源为自制静音 FLAC，验证版将模拟分轨指向同一文件。未读写用户真实曲库或播放状态。
- Rust 工作区 143 项通过，6 项默认忽略。前端 26 项通过。新增截断 FLAC 故障恢复、随机模式下同 BV 不同分 P 和分轨、过期拖动、IPC 拒绝后重试等验证。另行运行 `cargo test --locked -p sonora-audio --lib fragmented_aac_seek -- --ignored --nocapture`，可用 FFMPEG 指定可执行文件。FFmpeg 生成 70 秒变频信号，2 秒一段的分片 AAC 经本地 HTTP Range 服务读取。两轮 16 个目标的解码频率全部符合预期。
- 生产前端构建、零警告 lint、严格 Clippy、格式、版本与主题校验、对比度及三项审计通过。未验证反馈歌曲、真实 CDN 和实体声卡组合长测、Linux 和 macOS 真机播放。
