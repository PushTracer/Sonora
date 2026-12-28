# 分发与回退

## 安装选择

| 平台 | 文件 | 运行条件与限制 |
| --- | --- | --- |
| Windows x64 | 便携 ZIP 或 NSIS 安装器 | 需要 WebView2。便携包包含加载器，解压到可写目录。安装器由 Windows CI 在独立用户下验证。两者使用相同的应用资料目录。 |
| Linux x86_64 | Debian 包 | 基于 Ubuntu 24.04。需要 WebKitGTK 4.1、ALSA、D-Bus 和 Secret Service，桌面托盘通过 AppIndicator 的打开、桌面歌词与退出菜单操作。窗口无 Windows 材质，Wayland 下快捷键和置顶受桌面权限影响。 |
| macOS | 以附件文件名标注的架构为准，ZIP 内含 .app | 使用系统钥匙串、Now Playing 和原生窗口材质。透明窗口依赖 Tauri 私有 API，仅供独立分发，未做 Developer ID 签名或公证。 |

从 [GitHub Releases](https://github.com/PushTracer/Sonora/releases) 选择同一标签的包和摘要。Windows 用 `Get-FileHash -Algorithm SHA256 文件名`，macOS 用 `shasum -a 256 文件名`，Linux 用 `sha256sum 文件名`。摘要用于检查下载完整性，无法代替开发者签名。系统拦截未签名应用时请保留安全设置。Windows 安装版从 v0.5.0 起用 Sonora 公钥验证更新，需用户分别触发下载和安装。便携包及其他平台保留手动下载。不要将私钥、证书密码或访问令牌写进版本库。

## 构建与放行

1. 按根 README 安装锁定依赖并运行检查。跨平台构建统一先完成前端构建、在 macOS 的临时构建目录按 [.github/workflows/macos.yml](../../.github/workflows/macos.yml) 同步 Tauri 主依赖表与目标特性，再执行 `cargo build --release --locked -p sonora-desktop`。在 apps/desktop/src-tauri 下执行 `node ../ui/node_modules/@tauri-apps/cli/tauri.js bundle --bundles 类型`，类型分别为 nsis、deb 或 app。Windows 便携版另用根目录的 scripts/package-windows.ps1。
2. 运行 `node apps/desktop/ui/scripts/verify-release.mjs v版本号` 核对六个 Rust 包、npm、Tauri、变更说明和主题索引。GitHub Actions 以对应 main 推送的完整提交为准。主 CI 的前端、架构、Rust、NSIS、deb 五项全部通过后再打标签。Windows、Linux 原生包须来自同一主工作流和同一提交。macOS 由标签独立触发，构建完成后检查版本、标签提交和已发布状态，再补发应用 ZIP 和摘要。首发汇总文件只包含 Windows 和 Linux，macOS 校验使用 ZIP 对应的 .sha256。若标签任务失败，在 main 上手动运行 macOS release 并指定原始标签。工作流会检出该标签并核对相同提交的主 CI，不移动已发布的标签或覆盖原附件。
3. 在发布主机上将验证过的 CI 安装器保存为 target/release/Sonora-版本号-windows-x64-setup.exe 并生成同名 .sha256。用 `./scripts/sign-update.ps1` 在本机签名，再运行 `cargo test --locked -p sonora-desktop --lib verify_release_signature -- --ignored` 实测安装器与 latest.json。仅在通过后发布安装器、.sig 和 latest.json。签名覆盖内容和版本。手动下载需核对 SHA-256。
4. 对每个平台核对安装文件名、架构、包内容和 SHA-256，先上传发布草稿。核对 GitHub 附件摘要再正式发布。打标签还会独立检查版本。签名更新另见 [UPDATES](UPDATES.md)。

## 资料保护

- Windows 资料位于 `%APPDATA%\com.sonora.desktop`。使用「设置 → 数据备份与恢复」导出需要的曲库等资料。音乐源文件需自行保留。登录凭据在系统钥匙串中，迁移时重新登录。
- v0.4.0 起数据库为 v6。首次从 v5 升级前，程序把一致性快照写入资料目录的 backups 子目录。切回旧版前，先完全退出含托盘的应用，另存整个当前资料目录。把当前 sonora.db 及同名 -wal、-shm 文件移到单独目录，复制升级前的 sonora.v5_to_v6.*.bak.sqlite 到原位置并命名为 sonora.db，再启动匹配的旧版。保留原始快照。升级后的新编辑不会自动合并回旧库。
- 便携版删除程序文件不会同步清除资料。卸载时要保留曲库，请不要勾选删除应用数据。需要清理凭据时请先在应用内退出账号。本机媒体索引仅保存授权路径，不随备份转移，换设备后重新扫描。
- 执行记录、未测硬件和当前签名状态见 [PROGRESS](PROGRESS.md)。