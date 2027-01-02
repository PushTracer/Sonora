<div align="center">

<img src="docs/assets/hero-banner.png" alt="Sonora — Liquid Glass Bilibili Desktop Audio Player" width="100%" />

<br />

<h1>S O N O R A</h1>

<p><strong>以 Rust 原生引擎驱动的 B 站桌面液态玻璃音频播放器</strong></p>
<p>流式解码 · 时间码片段截取 · 景深歌词舞台 · 可扩展主题插件生态</p>

<p>
  <a href="https://pushtracer.github.io/Sonora/"><img src="https://img.shields.io/badge/Website-Sonora-0071e3?style=flat-square" alt="Website" /></a>
  <a href="https://github.com/PushTracer/Sonora/releases/latest"><img src="https://img.shields.io/github/v/release/PushTracer/Sonora?style=flat-square&label=Release&color=6c8bff" alt="Release" /></a>
  <a href="https://github.com/PushTracer/Sonora/actions"><img src="https://img.shields.io/github/actions/workflow/status/PushTracer/Sonora/ci.yml?style=flat-square&label=CI&color=10b981" alt="CI" /></a>
  <img src="https://img.shields.io/badge/Rust-2021-6c8bff?style=flat-square&logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/Tauri-v2-38bdf8?style=flat-square&logo=tauri&logoColor=white" alt="Tauri v2" />
  <img src="https://img.shields.io/badge/React-19-818cf8?style=flat-square&logo=react&logoColor=white" alt="React 19" />
  <a href="themes/registry.json"><img src="https://img.shields.io/badge/Themes-Plugin%20Ready-f472b6?style=flat-square" alt="Themes" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-e2e8f0?style=flat-square" alt="MIT License" /></a>
</p>

<p>
  <a href="https://pushtracer.github.io/Sonora/">官方网站</a> ·
  <a href="#视觉画廊">视觉画廊</a> ·
  <a href="#核心特性">核心特性</a> ·
  <a href="#主题与插件生态">主题与插件</a> ·
  <a href="#系统架构">系统架构</a> ·
  <a href="#快速构建">快速构建</a> ·
  <a href="CONTRIBUTING.md">参与贡献</a>
</p>

</div>

---

> *“让声音回到它本来的质感，让界面退隐为光与玻璃。”*

**Sonora** 是一款专为桌面聆听打造的开源 B 站音频播放器。它采用 **Tauri v2 + Pure Rust 5-Crate Core + React 19** 架构，将音频流解析、Range 缓存、fMP4 解码、DSP 均衡器与系统集成全部下沉到零开销的原生 Rust 内核，同时以克制的 **Liquid Glass** 液态玻璃美学呈现每一次播放。

---

## 视觉画廊

### 沉浸歌词舞台 · Luminous Silk Timeline

基于封面实时提取的 **OKLCH** 调色盘驱动 WebGL2 流体渐变天幕，配合 **60Hz** 频谱律动、流光丝绸时间轴与景深高斯模糊歌词。

<p align="center">
  <img src="docs/assets/stage-showcase.png" alt="Sonora Immersive Lyrics Stage" width="100%" />
</p>

---

### 多维主题系统 · Obsidian / Frost / Sakura / Vinyl

内置 5 套暗色与亮色精选玻璃主题，所有色彩、毛玻璃模糊度、圆角、背景渐变/壁纸与安全自定义 CSS 均可实时预览，并同步至**主窗口、自定义托盘弹窗与实时性能监控浮窗**。

<p align="center">
  <img src="docs/assets/themes-gallery.png" alt="Sonora Multi-Theme Showcase" width="100%" />
</p>

---

## 核心特性

| 维度 | 特性亮点 |
| :--- | :--- |
| **原生流式音频** | 64KB Range HTTP 分块拉流 + Symphonia 原生 fMP4 解码（FLAC / AAC 优先，自动跳过冗余视频轨）+ `cpal` + `rtrb` 实时无锁输出 |
| **瞬时响应与零卡顿** | 点击曲目即刻切换缓冲反馈；20Hz 进度与 60Hz FFT 通过二进制 IPC 直连 DOM / Canvas，零逐帧 React 重渲染 |
| **音频时间码截取** | 为任意 B 站视频自定义多段保留区间，拖拽白线与修剪手柄微调，保存后自动跳过片头、片尾与非音乐过场 |
| **精选曲库管理** | 默认常驻「自建曲库」，支持分页流式预览导入 B 站收藏夹与 UGC 合集、按 BV/链接直达、批量整理自定义分类曲库 |
| **多源歌词系统** | 优先复用 B 站 CC 字幕，无缝补充 LRCLIB / 网易云歌词检索、本地 `.lrc` 导入、手动编辑与毫秒级偏移微调 |
| **音效控制台** | 10 段参量均衡器（PEQ）、EBU R128 响度归一化、等功率交叉淡入淡出（Crossfade）与多级 LRU 磁盘缓存管理 |
| **主题工坊 & 插件** | 内置主题工坊实时调色、本地壁纸导入、一键导出 `.sonora-theme.json`，以及支持 GitHub 仓库与第三方 `registry.json` 的主题插件市场 |
| **轻量系统体验** | 托盘右键直接显示或隐藏桌面歌词，主窗口最小化和隐藏时可用。支持全表面可拖拽 8 向缩放的实时性能监控浮窗（CPU / 精确私有工作集内存 / 网速 / 缓存），最小化自动释放空闲内存 |

---

## 主题与插件生态

Sonora 将主题设计为开放的 JSON 插件规范（`.sonora-theme.json` + `registry.json`）：

- **一键获取社区主题**：左侧打开 **「主题工坊 & 插件」 → 「主题插件市场」**，即可从官方或社区源安装主题（Rust 后端自动支持 **jsDelivr / Raw GitHub** 双镜像回退）。
- **接入第三方主题源**：支持填入 GitHub 简写 `owner/repo`、仓库 URL、任意 `registry.json` 或单文件 `.sonora-theme.json` 直链。
- **本地开发与投放**：将自定义 `.sonora-theme.json` 拖入 `<app_data_dir>/themes/` 即可自动发现。
- **官方社区主题包（已内置索引）**：
  - `赛博霓虹` (`cyber-neon`) · `京都和纸` (`kyoto-paper`) · `午夜鸢尾` (`midnight-violet`) · `宇治晨雾` (`matcha-mist`) · `落日余晖` (`sunset-synth`)

详细规范与投稿方式请参阅 [themes/README.md](themes/README.md)。

<p align="center">
  <img src="docs/assets/theme-studio.png" alt="Sonora Theme Studio and Plugin Hub" width="100%" />
</p>

---

## 系统架构

Sonora 坚持严格的 **Thin-UI** 分层设计：前端零 B 站 API 请求、零凭证接触、零 SQLite、零远程主题下载。

```mermaid
flowchart LR
    subgraph UI["Thin UI (React 19 + WebGL2 + Motion)"]
        Main["主窗口 & 主题工坊"]
        Stage["NowPlaying 歌词舞台"]
        Float["托盘弹窗 & 性能浮窗"]
    end

    subgraph IPC["Tauri v2 Host (apps/desktop/src-tauri)"]
        Cmd["IPC Commands & ThemeManager"]
        Ch["Binary Channels (20Hz / 60Hz)"]
        Proto["sonora-img:// 封面协议"]
    end

    subgraph Core["Pure Rust Workspace (crates/*)"]
        Bili["sonora-bili (WBI / 扫码 / 收藏夹 / 字幕)"]
        Audio["sonora-audio (Range / Symphonia / DSP / cpal)"]
        Store["sonora-store (SQLite WAL / Keychain / OKLCH)"]
        OS["sonora-os (Vibrancy / SMTC / Hotkeys)"]
        Shared["sonora-shared (DTO / Theme Schema)"]
    end

    UI <--> IPC
    IPC <--> Core
    Core --> Shared
```

---

## 快速构建

### 环境要求

- **Rust**: 稳定版工具链（Windows 默认支持 MSVC，若使用 LLVM-MinGW 可自行在本地配置 `rust-toolchain.toml` 锁定 `gnullvm`）
- **Node.js**: 20+ 与 npm
- **平台依赖**: Windows 11 / 10 WebView2 Runtime（macOS / Linux 需对应 Tauri v2 系统依赖）

### 本地开发与测试

```powershell
# 1. 安装前端依赖并构建
cd apps/desktop/ui
npm.cmd ci
npm.cmd run build
npm.cmd run lint
npm.cmd test
node scripts/verify-release.mjs

# 2. 运行 Rust Workspace 单元测试
cd ../../..
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

# 3. 编译 Release 桌面端可执行文件
cargo build --release --locked -p sonora-desktop
```

> **中国大陆网络提示**：可自行在本地创建 `.cargo/config.toml` 配置 USTC crates.io 镜像，前端安装可附带 `--registry=https://registry.npmmirror.com`。

### 架构合规检查

```powershell
# 确保核心 crates 不依赖 tauri
(Get-ChildItem -Recurse crates -Filter Cargo.toml | Select-String -Pattern '\btauri\b' -AllMatches).Count

# 确保前端零直接 B 站请求与敏感凭证
(Get-ChildItem -Recurse apps/desktop/ui/src -Include *.ts,*.tsx | Select-String -Pattern 'api\.bilibili\.com|SESSDATA|bili_jct|refresh_token' -AllMatches).Count
```

---

## 隐私与安全

- 所有 B 站登录凭证（`SESSDATA` / `bili_jct` / `refresh_token`）仅保存在 **操作系统钥匙串** 中，永不写入 SQLite 或暴露给前端 JS。
- 主题自定义 CSS 与壁纸均经过后端严格校验与净化（拦截 `@import`、远程 `url(...)`、`expression(` 与 `javascript:`）。
- 远程主题插件源由 Rust 后端拉取并限制响应体积与协议，拒绝本地回环 SSRF 地址。

---

## 路线图

详细计划见[开发手册](docs/development/README.md)和[分阶段任务清单](docs/development/TASKS.md)。其中包含更新检查、播放可靠性、曲库保护、性能验收与发布流程。

- [x] 原生 Range 流式 fMP4 播放与时间码多段截取
- [x] 精选自建曲库与分页收藏夹/合集导入
- [x] B 站 CC 字幕 + LRCLIB / 网易云歌词 + 手动编辑
- [x] 液态玻璃主题工坊与社区主题插件市场
- [x] 分轨专辑、剪辑分享、替换撤销、本地音频与年度统计
- [x] 迷你播放器、桌面歌词、主题定时切换与可选歌词来源
- [x] 默认检查新版，设置中可关闭。Windows x64 安装版支持应用内验签，下载和安装分别确认。其他平台和便携版请从 [Releases](https://github.com/PushTracer/Sonora/releases/latest) 手动更新。
- [ ] 各平台真实音频设备与网络组合长期验收、系统受信代码签名。见[发布检查](docs/development/DISTRIBUTION.md)

---

## 参与贡献 & 开源协议

非常欢迎提交 Bug 报告、功能 PR，或在 [themes/](themes/) 中投稿你的原创主题！详情请查看 [CONTRIBUTING.md](CONTRIBUTING.md) 与 [AGENTS.md](AGENTS.md)。

本项目基于 [MIT License](LICENSE) 开源。

<div align="center">
  <br />
  <sub>Crafted with Rust, Glass, and Quiet Sound · Made by <a href="https://github.com/PushTracer">PushTracer</a></sub>
</div>
