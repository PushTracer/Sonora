# 验收与交付

## 本机检查

从仓库根目录开始。前端依赖缺失时在 ui 目录执行 `npm.cmd ci --registry=https://registry.npmmirror.com`。宿主会嵌入 dist，先构建前端。新增依赖后审查锁文件变化再做锁定测试。

```powershell
npm.cmd --prefix apps/desktop/ui run build
if ($LASTEXITCODE -ne 0) { throw 'UI build failed' }
cargo test --workspace --locked
if ($LASTEXITCODE -ne 0) { throw 'Workspace tests failed' }
$src = Get-ChildItem -Recurse apps/desktop/ui/src,apps/desktop/src-tauri/src,crates -Include *.ts,*.tsx,*.rs,*.css
$labels = ($src | Select-String -Pattern 'hi-?fi').Count
$ui = (Get-ChildItem -Recurse apps/desktop/ui/src -Include *.ts,*.tsx | Select-String -Pattern 'api\.bilibili\.com|SESSDATA|bili_jct|refresh_token').Count
$core = (Get-ChildItem -Recurse crates -Filter Cargo.toml | Select-String -Pattern '\btauri\b').Count
"HIFI_HITS=$labels UI_HITS=$ui TAURI_HITS=$core"
if ($labels + $ui + $core -ne 0) { throw 'Architecture audit failed' }
git diff --check
if ($LASTEXITCODE -ne 0) { throw 'Diff check failed' }
```

F06 和 R01 建立相应脚本和工具后，追加 `npm.cmd --prefix apps/desktop/ui run test`、`npm.cmd --prefix apps/desktop/ui run lint`、`cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`。CI 覆盖宿主和 OS crate，严格按锁文件安装。主题校验检查必填字段、唯一 ID、路径、Schema 版本、实际包与索引元数据，运行 Rust 规范化测试。

可选联网冒烟用 `cargo test -p sonora-desktop --lib live_bilibili_playurl_and_symphonia_decode -- --ignored --nocapture`。离线测试使用本机模拟服务器、虚拟时钟、临时库和假音频设备。不要依赖真实账号或公开服务作为 CI 唯一判据。

## 端到端矩阵

| 路径 | 验收 |
|---|---|
| 安装和应用更新 | 执行 [U01 矩阵](UPDATES.md)，旧设置、空库、手动检查、断网、恢复、关闭后重启 |
| 登录和导入 | 扫码过期重试、关闭后无轮询、收藏与合集分页、失败续传、按链接分 P、离线重开 |
| 播放 | 四种播放模式、连点切歌、剪辑旁路、Seek、静音、预热、混音、尾帧、拔插设备 |
| 编辑与恢复 | 歌词修订和偏移、不同分 P 隔离、并发追加、删除撤销、旧库升级和备份导入 |
| 桌面 | 高 DPI、缩放、多屏、快捷键、SMTC、主窗口隐藏恢复、托盘菜单、浮窗八方向缩放、主题切换 |
| 可访问性 | 键盘完成导入和播放、弹窗焦点恢复、减少动效、浅色深色和高对比可辨识 |
| 发布 | Windows 安装与便携版、升级回退、签名失败、卸载数据选择、其他平台原生冒烟 |

## 性能测量

首轮 [Windows 基准结果与复现步骤](PERFORMANCE.md) 涵盖界面、队列、存储和音频。打包前运行 `scripts/package-windows.ps1` 生成便携 ZIP 与校验文件。脚本会拒绝已有同名 ZIP，并检查 x64 标识、EXE 版本、前端资源名及归档内容。

使用相同机器、Release 构建、相同曲库和网络条件。构建前按 AGENTS.md 处理正在运行的桌面程序及文件锁。记录系统、CPU、内存、WebView2、音频设备、采样率、版本与复现命令。冷缓存、热缓存及预热命中分组，至少重复 20 次，列出中位数和 P95。以下是目标，实测值单独记录。

| 项目 | 目标或测量方法 |
|---|---|
| 冷启动 | 进程开始至首帧可交互 <350ms |
| 首音 | 点击到输出首个有效样本，预热 <80ms、冷加载 <400ms。拆分解析、首块、探测、解码、设备等待 |
| 后台 CPU | 隐藏后稳态采样至少 5 分钟，单核等效平均 <1%，区分监控开关 |
| 私有工作集 | Windows 进程树口径，活跃 <120MB、托盘 <45MB。记录隐藏前后和恢复耗时 |
| 帧率 | 60/120Hz 屏幕按刷新率统计帧间隔与掉帧，覆盖歌词舞台和万首滚动 |
| 长时播放 | 连续 2 小时，采样内存、句柄、线程、订阅和缓存空间，不应持续无界增长 |
| 音频 | 回调零分配零锁。按连续欠载事件和累计毫秒报告，区分每帧计数 |
| 曲库与缓存 | 1 万首检索、导入和队列操作记录耗时。按请求和字节分别统计命中率，区分重启复用和内存命中 |

性能未达标时保留数据和原因。未运行的真实设备、联网或发布检查写明待验收，不以构建通过替代。
