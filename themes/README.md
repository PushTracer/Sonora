# Sonora 主题与插件生态规范

Sonora 支持通过 **`.sonora-theme.json`** 文件和 **`registry.json`** 插件源分享、安装与热切换主题，覆盖主窗口、自定义托盘弹窗与性能监控浮窗。

## 安装主题的 3 种方式

1. **官方/社区插件市场**：打开 Sonora → 左侧「主题工坊 & 插件」→「主题插件市场」，一键安装并应用。
2. **添加第三方插件源**：输入任意以下格式，Rust 后端会自动尝试镜像回退（jsDelivr / Raw GitHub）：
   - GitHub 仓库简写：`owner/repo`
   - 完整 GitHub 仓库地址：`https://github.com/owner/repo`
   - 任意 `registry.json` 或单文件 `.sonora-theme.json` 的 HTTPS 地址
3. **本地导入 / 投放目录**：点击「导入本地文件」或「打开主题目录」，将 `*.sonora-theme.json` 放入 `<app_data_dir>/themes/` 即可自动识别。

## `.sonora-theme.json` Schema (v1)

```json
{
  "schema_version": 1,
  "id": "my-theme",
  "name": "我的主题",
  "author": "Your Name",
  "version": "1.0.0",
  "description": "一句话描述你的美学风格",
  "appearance": "dark",
  "preview_colors": ["#0e0f16", "#6c8bff", "#38bdf8"],
  "tokens": {
    "accent": "#6c8bff",
    "accent_secondary": "#38bdf8",
    "surface_window": "rgba(14, 15, 22, 0.68)",
    "surface_sidebar": "rgba(24, 26, 36, 0.50)",
    "surface_card": "rgba(255, 255, 255, 0.055)",
    "surface_card_hover": "rgba(255, 255, 255, 0.095)",
    "surface_dock": "rgba(22, 24, 34, 0.72)",
    "surface_modal": "rgba(20, 22, 32, 0.90)",
    "text_primary": "rgba(255, 255, 255, 0.94)",
    "text_secondary": "rgba(255, 255, 255, 0.64)",
    "text_muted": "rgba(255, 255, 255, 0.42)",
    "rim_inner": "rgba(255, 255, 255, 0.12)",
    "rim_subtle": "rgba(255, 255, 255, 0.07)",
    "glass_blur_px": 28,
    "border_radius_px": 14
  },
  "wallpaper": {
    "kind": "gradient",
    "value": "linear-gradient(135deg, #0b0d14 0%, #111524 100%)",
    "opacity": 0.9,
    "blur_px": 0
  },
  "custom_css": ".glass-dock { border-radius: 24px; }",
  "tags": ["暗色", "极简"]
}
```

> 安全说明：为遵守内容安全策略，Sonora 会自动过滤 `custom_css` 中的 `@import`、远程 `url(http...)`、`expression(` 与 `javascript:`；图片壁纸仅接受本地导入的 `data:image/`（≤ 3 MB）。

## 如何投稿主题

1. Fork 本仓库。
2. 在 `themes/packs/` 下新增 `<theme-id>.sonora-theme.json`。
3. 在 `themes/registry.json` 的 `themes` 数组里登记一条索引。
4. 发起 Pull Request，合并后所有 Sonora 用户即可在「主题插件市场」一键获取。
