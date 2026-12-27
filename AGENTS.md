# Sonora — AI Agent Handoff Guide (`AGENTS.md`)

> Quick-start engineering reference for AI coding agents and human contributors working on **Sonora** (`d:\workspace\Sonora`).

For the full development roadmap, implementation notes, tests and local Antigravity CLI handoff, see [docs/development/README.md](docs/development/README.md). Track task status in [TASKS.md](docs/development/TASKS.md) and evidence in [PROGRESS.md](docs/development/PROGRESS.md).

## 1. Project Overview & Tech Stack
- **Product**: Desktop Bilibili audio player featuring streaming fMP4 playback, timecode clipping, default/custom music libraries, lyrics (CC subtitles + LRCLIB/Netease + manual editor), WebGL2 mesh backdrop, custom Liquid Glass tray popup, and a floating performance monitor.
- **Stack**:
  - **Shell / IPC**: Tauri v2 (`apps/desktop/src-tauri`)
  - **Core Backend**: Rust 2021 workspace with 5 pure crates (`crates/*`)
  - **UI**: React 19 + TypeScript + Vite 6 + Tailwind CSS v4 + Motion v12 + Zustand + `@tanstack/react-virtual` (`apps/desktop/ui`)

## 2. Repository Layout & Crate Responsibilities
```text
d:\workspace\Sonora\
├── Cargo.toml                       # Workspace manifest
├── rust-toolchain.toml              # Pins stable-x86_64-pc-windows-gnullvm
├── .cargo/config.toml               # USTC crates.io sparse mirror (China network)
├── crates/
│   ├── sonora-shared/               # Pure DTOs, theme schema/builtins, error types, lock-free NET_RX_BYTES counter, clip normalizer
│   ├── sonora-bili/                 # Bilibili HTTP client, WBI signing, QR auth, fav/season APIs, playurl, lyrics/CC
│   ├── sonora-store/                # SQLite WAL (sqlx), OS Keychain (keyring), artwork WebP + OKLCH palette, LRU cache, theme persistence
│   ├── sonora-audio/                # 64KB Range HTTP source, Symphonia fMP4 decoder, DSP/EQ/R128, RealFFT, cpal+rtrb, engine
│   └── sonora-os/                   # Window vibrancy (Mica/Acrylic), SMTC (souvlaki), global hotkeys
├── themes/                          # Open community theme registry (`registry.json`) & `.sonora-theme.json` packs
├── docs/assets/                     # Editorial README showcase artwork
└── apps/desktop/
    ├── src-tauri/                   # Tauri v2 host: commands, theme plugin fetcher, binary IPC channels, sonora-img://, metrics
    │   ├── capabilities/default.json
    │   └── src/{lib,commands,channels,metrics,protocol,themes}.rs
    └── ui/src/                      # Thin React UI (zero direct Bilibili/theme-registry HTTP / secrets / SQLite)
        ├── lib/{ipc,liveBus,motion,themeRuntime}.ts
        ├── store/{authStore,libraryStore,playerStore,themeStore,uiStore}.ts
        └── components/
            ├── Sidebar.tsx          # Pinned default library + custom sub-libraries + Theme Studio trigger
            ├── ImportModal.tsx      # Paged title-first / lazy-cover folder & season import + BV/search
            ├── TrackTable.tsx       # Virtualized track list, multi-P, buffering indicator, clip button, batch select
            ├── PlayerDock.tsx       # Detached capsule dock, DOM-ref 20Hz bar, clip highlights, buffering spinner
            ├── ClipEditorModal.tsx  # Per-track multi-segment timecode editor with live bypass & DOM-ref playhead
            ├── ThemeStudioModal.tsx # Installed themes, live customizer studio & community plugin marketplace
            ├── TrayMenuApp.tsx      # Custom Liquid Glass tray popup (`index.html#tray`)
            └── PerfMonitorApp.tsx   # Full-surface draggable & 8-dir resizable monitor (`index.html#perf`)
```

## 3. Hard Architectural Invariants & User Constraints
1. **Strict Thin-UI Rule**: NEVER put `api.bilibili.com` HTTP calls, `SESSDATA`, `bili_jct`, `refresh_token`, SQLite access, or audio decoding inside `apps/desktop/ui/src/`.
2. **Core Crate Isolation**: NEVER add `tauri` as a dependency in any `crates/*/Cargo.toml`.
3. **Terminology Rule**: User explicitly forbade audiophile "H*F*" marketing labels anywhere in the app (`apps/` and `crates/`). Keep the `HIFI_HITS=0` static audit green.
4. **Realtime Audio Safety**: Zero heap allocations and zero mutex locks inside the `cpal` audio output callback (`crates/sonora-audio/src/output.rs`).
5. **High-Frequency Telemetry**: 20Hz playback ticks (`positionMs`, `bufferedMs`, `state`) and 60Hz FFT frames (32 floats) MUST flow through `liveBus.ts` into direct DOM / Canvas / WebGL refs — never per-tick React `setState`. (Only `LyricsStage.tsx` triggers a discrete `setActiveIdx` when the lyric line index actually changes.)
6. **Audio Quality Priority**: `30251 (FLAC) > 30280 (HQ AAC) > 30232 > 30216`; ALWAYS exclude `30250` (`ec-3`).

## 4. Windows & China Network Development Playbook
- **Rust toolchain**: `rust-toolchain.toml` pins `stable-x86_64-pc-windows-gnullvm` to match the installed LLVM-MinGW UCRT toolchain. Do NOT switch to `x86_64-pc-windows-gnu` (crashes with `0xc0000005` on `raw-dylib`/`windows-link`).
- **Mirrors**:
  - Rust crates use `.cargo/config.toml` pointing at USTC sparse mirror (`sparse+https://mirrors.ustc.edu.cn/crates.io-index/`).
  - Node installs use `--registry=https://registry.npmmirror.com`.
- **PowerShell 5.1 syntax**:
  - ExecutionPolicy blocks `npm.ps1` → **always use `npm.cmd` / `npx.cmd`**.
  - Do NOT use `&&` or `||` — use `;` and check `$LASTEXITCODE`.
  - Stop any running `sonora-desktop.exe` before `cargo build --release -p sonora-desktop` to avoid Windows file locks.
- **Packaging**:
  - `apps/desktop/src-tauri/Cargo.toml` sets `crate-type = ["rlib"]` (avoids Windows DLL >65535 exported symbols link error) and `default = ["custom-protocol"]` (embeds `apps/desktop/ui/dist` in release builds).

## 5. Key Subsystems & Recent Design Decisions
- **Multi-window architecture**:
  - `main`: primary frameless window.
  - `tray-menu` (`index.html#tray`): hidden Liquid Glass popup replacing the native Win32 tray menu.
  - `perf-monitor` (`index.html#perf`): always-on-top floating window; full-surface drag via `startDragging()` + 8-direction frameless resize hit-zones via `startResizeDragging(dir)`. Both `tray-menu` and `perf-monitor` are denylisted in `tauri-plugin-window-state`.
  - Capabilities live in `apps/desktop/src-tauri/capabilities/default.json`.
- **Accurate Memory Metrics (`metrics.rs`)**:
  - Uses Windows `K32GetProcessMemoryInfo` with `PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize` across the Sonora process tree so reported memory matches Windows Task Manager instead of double-counting shared WebView2 DLL pages.
- **Default Master Library & Fast Import**:
  - `default_library` (**自建曲库**) is auto-created, pinned first in `Sidebar.tsx`, and undeletable. Users organize custom sub-libraries on top of it (batch select + picker modal).
  - `fav_preview_remote_folder_page` streams one page at a time (metadata only, zero cover downloads during streaming); collected UGC seasons (`type == 21`) use `/x/space/fav/season/list`; `ImportModal` virtualizes rows and enables lazy covers after streaming completes (or via manual toggle).
- **Per-Track Timecode Clipping**:
  - Stored in SQLite `track_clips` (`track_key`, `bvid`, `cid`, `segments_json`, `updated_at`), with `cid=0` fallback.
  - `AudioEngine` runs `evaluate_clip_position` to skip intros/outros and middle non-music gaps automatically, and updates the 15s gapless prewarm trigger accordingly.
  - `ClipEditorModal` enables `SetClipBypass(true)` while open so users can scrub the full original video, and restores `false` on save/close.
- **Instant Track Switching & Buffering Feedback**:
  - Frontend calls `setOptimisticBuffering(track)` + `publishTick(0, 0, 1)` synchronously on click (0ms feedback).
  - `AudioEngine` immediately stops old audio, sets `PlaybackState::Buffering`, and publishes a snapshot carrying the **new** track across `LoadAndPlay`, `PlayQueue`, `JumpQueue`, `Next`, and `Prev`.
- **Theme Studio & Community Plugin Ecosystem**:
  - `.sonora-theme.json` schema v1 + 5 curated built-in themes (`crates/sonora-shared/src/theme.rs`, including light-mode `nordic-frost`), persisted in SQLite `installed_themes` & `theme_sources`.
  - All remote plugin registry fetches run in Rust (`apps/desktop/src-tauri/src/themes.rs`) with jsDelivr ↔ Raw GitHub mirror fallback, 512 KB cap, SSRF blocking, and CSS/wallpaper sanitization.
  - Changes broadcast via `SyncEvent::ThemeChanged` and cached via `localStorage` so `main`, `tray-menu`, and `perf-monitor` windows stay visually synchronized.
  - `NowPlaying` stage carries `.sonora-stage-dark` so light themes keep crisp dark album-palette lyrics & controls.
- **Bilibili API Hardening**:
  - Envelope-first JSON parsing (`client.rs`), `null_default` deserializers across API structs, separate camelCase/snake_case fields in `playurl.rs`, `bv_id` fallback in `fav.rs`, and async `sonora-img://` cover protocol with SQLite `get_cover_url_by_hash` fallback.

## 6. Build, Test & Static Audit Commands (PowerShell 5.1)
```powershell
# 1. Frontend typecheck + Vite build
Set-Location d:\workspace\Sonora\apps\desktop\ui; npm.cmd run build

# 2. Full Rust workspace unit tests
Set-Location d:\workspace\Sonora; cargo test --workspace

# 3. Optional live Bilibili playurl + Symphonia decode test (requires network)
Set-Location d:\workspace\Sonora; cargo test -p sonora-desktop --lib live_bilibili_playurl_and_symphonia_decode -- --ignored --nocapture

# 4. Static compliance audits (all 3 must print 0)
Set-Location d:\workspace\Sonora
(Get-ChildItem -Recurse apps/desktop/ui/src, apps/desktop/src-tauri/src, crates -Include *.ts,*.tsx,*.rs,*.css | Select-String -Pattern 'hi-?fi' -AllMatches).Count
(Get-ChildItem -Recurse apps/desktop/ui/src -Include *.ts,*.tsx | Select-String -Pattern 'api\.bilibili\.com|SESSDATA|bili_jct|refresh_token' -AllMatches).Count
(Get-ChildItem -Recurse crates -Filter Cargo.toml | Select-String -Pattern '\btauri\b' -AllMatches).Count

# 5. Release build (stop running app first to avoid file lock)
Stop-Process -Name sonora-desktop -ErrorAction SilentlyContinue
Set-Location d:\workspace\Sonora; cargo build --release -p sonora-desktop
# Output: d:\workspace\Sonora\target\release\sonora-desktop.exe
```
