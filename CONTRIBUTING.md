# 参与贡献 Sonora

感谢你对 Sonora 的关注！无论是修复问题、优化性能、改进视觉动效，还是投稿原创主题插件，我们都非常欢迎。

## 贡献方向

- **原创主题投稿**：参考 [themes/README.md](themes/README.md)，向 `themes/packs/` 新增 `.sonora-theme.json` 并在 `themes/registry.json` 中登记索引。
- **核心引擎优化**：音频缓冲、DSP、B 站 API 兼容性、跨平台 vibrancy/SMTC 适配。
- **UI 与交互打磨**：主题适配细节、动效手感、键盘快捷键与无障碍体验。

## 必须遵守的架构原则

1. **Thin-UI 隔离**：禁止在 `apps/desktop/ui/src/` 中直接请求 B 站 API、远程主题源、读写 SQLite 或接触登录凭证。
2. **Core Crate 纯净**：禁止在 `crates/*/Cargo.toml` 中引入 `tauri` 依赖。
3. **实时音频安全**：`cpal` 输出回调中禁止堆分配与互斥锁。
4. **高频遥测**：20Hz 进度与 60Hz FFT 频谱必须通过 `liveBus.ts` 驱动 DOM / Canvas，避免逐帧 React `setState`。

## 提交前检查

```powershell
# 前端构建
Set-Location apps/desktop/ui; npm run build

# Rust 测试
Set-Location ../../..; cargo test --workspace
```

请在 PR 描述中简要说明改动背景、测试结果以及（若涉及界面）附上截图。
