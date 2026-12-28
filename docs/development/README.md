# Sonora 开发手册

本手册以 `25c4c9c`、桌面版 0.1.0 为基线。开发范围覆盖 [全部任务](TASKS.md)，包括 [应用更新](UPDATES.md)、[核心实现与回归场景](CORE.md) 和 [验收与交接](VERIFY.md)。版本号用于安排工作顺序，发布时再统一修改。

## 在本机继续

当前由 Codex 直接开发。每个阶段同步 Cargo、Tauri 和前端版本，本地验证通过后推送代码到 GitHub。等待该提交的 GitHub Actions CI 全部通过，再为同一提交打标签，按[分发与回退](DISTRIBUTION.md)发布 Windows x64 便携包、签名更新安装器、Linux deb 与校验文件。macOS 独立构建成功后补发到同一版本。若 CI 失败，修复并重新验证新提交。上传后核对远端标签指向、附件摘要和最新正式版。不要自动启动 agy。

### 旧版 Antigravity 脚本（已停用）

本机已找到 Antigravity CLI 1.6.1。使用新会话时以任务清单和 Git 工作区为准，避免恢复到其他项目。Windows 下使用 [分批执行脚本](run-agy.mjs)，依赖 Node.js 20+、PowerShell 和已登录的 agy.exe。脚本默认只展示未完成批次。

```powershell
Set-Location D:\workspace\Sonora
node docs/development/run-agy.mjs --plan
node docs/development/run-agy.mjs --run
```

每批启动独立的本地 agy 会话。脚本按清单顺序串行调用，每批结束复跑前端构建与 Rust 全工作区测试。每批最多重试一次，网络错误等待 60 秒，明确返回额度重置倒计时则等待到期后再加 90 秒。启动也会读取最后一份批次日志中的额度重置时间。等待期间不调用 agy，写入 STOP 可取消等待。验证失败停止。已完成任务会跳过，未勾选且需要实机环境的验收项保留至下次运行。执行脚本会消耗 Antigravity 账号额度。

- 查看进度用 `Get-Content target/agy/run.log -Tail 10`，追加 `-Wait` 可跟随新记录。时间为 UTC。每两分钟的 running 表示 CLI 子进程仍在运行，包含进程号和本批已用分钟数。start 为开始，exit 0 为 CLI 正常结束，check 为独立复测，paused 为已暂停，stopped 为异常停止，finished pass 后会列出未勾选项。分批回复和 `verify.log` 保存在同一目录，验收结果以 PROGRESS.md 和命令退出码为准。
- 要在当前批次结束后暂停，执行 `New-Item -ItemType File -Path target/agy/STOP`。再次启动前移除该标记。脚本没有注册系统启动任务，机器重启或进程终止后可重新执行。
- `target/agy/runner.pid` 为单实例锁。异常退出后先确认对应 Node 和 agy 进程均已结束，再清理遗留的锁文件。不要在已有批次运行时另开会话修改工作树。

需要直接交互时可用以下命令。

```powershell
agy --mode auto -i "Read AGENTS.md and docs/development/README.md. Execute the Sonora backlog in TASKS.md in order, starting with the first unfinished task. Implement, test and record evidence. Continue to the next task. Report in Chinese."
```

单项工作可将提示改成 `Implement U01 from docs/development/TASKS.md following docs/development/README.md. Test and update the ledger.`。无人值守运行使用 `--print` 代替 `-i`。CLI 使用本机已配置的账号和模型，实际推理、配额和权限由该 CLI 管理。避免多个会话同时编辑同一工作树。

## 每轮工作方式

1. 先读根目录 [AGENTS.md](../../AGENTS.md)，检查 `git status --short`、`git diff --stat`、[任务清单](TASKS.md) 和 [开发记录](PROGRESS.md)。保留已有改动，先核实当前实现，避免重复开发。
2. 按清单从上到下执行，先完成 U01，再做 P0，之后逐阶段推进。每次只加载当前任务需要的文档和源码。任务过大可分小步落地，每步保持能构建。已在做的任务优先恢复。
3. 先写能暴露问题的测试，再改实现。每项跑针对性验证，每阶段跑 [完整检查](VERIFY.md)。失败先定位修复。外部条件缺失时记录具体阻塞和未验收部分，继续独立任务。不要把模拟验证写成实机通过。
4. 更新清单复选框与开发记录，写明变更、测试命令、结果、剩余风险和下一项。按顺序继续开发，不要求用户逐项确认。对需要本人账号、真实签名材料、外部发布授权的步骤保留待办，不伪造结果。
5. 开发在本地工作树内进行。避免修改个人工具链、真实曲库、登录信息，避免覆盖用户改动。未经另行授权不提交、推送、上传构建产物或发布 Release。

## 从需求定位代码

| 职责 | 主要入口 | 约定 |
|---|---|---|
| 数据协议 | [sonora-shared](../../crates/sonora-shared/src) | 序列化名称属于兼容性契约，新增字段须兼容旧数据 |
| B 站和歌词 | [sonora-bili](../../crates/sonora-bili/src) | 封装网络、认证、音质选择、字幕与搜索，UI 只接触业务对象 |
| 持久化 | [sonora-store](../../crates/sonora-store/src) | SQLite WAL、钥匙串、封面和缓存，通过事务维护一致性 |
| 播放 | [sonora-audio](../../crates/sonora-audio/src) | 网络和解码线程可等待，输出回调仅使用预分配缓冲及原子量 |
| 原生集成 | [sonora-os](../../crates/sonora-os/src) | 系统媒体控制、热键、窗口材质，平台差异放在适配层 |
| 桌面宿主 | [src-tauri/src](../../apps/desktop/src-tauri/src) | 组合服务、授权 IPC、管理窗口、主题与更新网络请求 |
| 前端 | [ui/src](../../apps/desktop/ui/src) | React/Zustand 管离散状态，进度和频谱经 liveBus 写入 DOM、Canvas、WebGL |

现有播放链路为曲目列表 → IPC → AudioCommand → 播放工作线程 → Range 音源 → Symphonia → DSP → rtrb → cpal。离散快照经 EngineEvent 和 SyncEvent 回传。二进制进度帧为 17 字节小端数据，依次是两个 u64 和一个 u8。频谱帧为 32 个小端 f32。调整接口时同步检查主窗口、托盘、性能窗口和系统媒体控件。

## 设计边界

- 保持核心五个 crate 与 Tauri 隔离，UI 不直接请求 B 站、主题仓库、版本源，不接触凭证、数据库或解码器。高频事件不进入 React 状态循环。
- 自动音质顺序为 30251 → 30280 → 30232 → 30216。所有路径排除 30250 和 ec-3。切换、预热、恢复执行同一选择规则。
- 自建曲库固定首位且不可删除。区分视频、具体分 P、曲库条目和播放实例。同一首可以有不同剪辑和多个队列位置。
- 以 Windows 10/11 和 WebView2 为首要验收平台。本机使用 gnullvm 工具链、PowerShell 5.1 和 npm.cmd。跨平台构建使用各自原生 CI 环境。
- 以现有设计令牌、浅色主题、深色播放舞台和多窗口同步为基础。首发优先保证旧数据可读、播放不中断、更新可关闭。
