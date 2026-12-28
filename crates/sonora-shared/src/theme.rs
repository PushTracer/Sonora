use serde::{Deserialize, Serialize};

use crate::SonoraError;

pub const THEME_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_ACTIVE_THEME_ID: &str = "obsidian-glass";
pub const MAX_CUSTOM_CSS_BYTES: usize = 32_768;
pub const MAX_WALLPAPER_DATA_URI_BYTES: usize = 3 * 1024 * 1024;

fn default_schema_version() -> u32 {
    THEME_SCHEMA_VERSION
}

fn default_glass_blur_px() -> u32 {
    28
}

fn default_border_radius_px() -> u32 {
    14
}

fn default_wallpaper_opacity() -> f32 {
    0.45
}

fn default_wallpaper_blur_px() -> u32 {
    0
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemeAppearance {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThemeTokens {
    pub accent: String,
    pub accent_secondary: String,
    pub surface_window: String,
    pub surface_sidebar: String,
    pub surface_card: String,
    pub surface_card_hover: String,
    pub surface_dock: String,
    pub surface_modal: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub text_muted: String,
    pub rim_inner: String,
    pub rim_subtle: String,
    #[serde(default = "default_glass_blur_px")]
    pub glass_blur_px: u32,
    #[serde(default = "default_border_radius_px")]
    pub border_radius_px: u32,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemeWallpaperKind {
    #[default]
    None,
    Gradient,
    Image,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThemeWallpaper {
    #[serde(default)]
    pub kind: ThemeWallpaperKind,
    #[serde(default)]
    pub value: String,
    #[serde(default = "default_wallpaper_opacity")]
    pub opacity: f32,
    #[serde(default = "default_wallpaper_blur_px")]
    pub blur_px: u32,
}

impl Default for ThemeWallpaper {
    fn default() -> Self {
        Self {
            kind: ThemeWallpaperKind::None,
            value: String::new(),
            opacity: default_wallpaper_opacity(),
            blur_px: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThemeManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub appearance: ThemeAppearance,
    pub preview_colors: [String; 3],
    pub tokens: ThemeTokens,
    #[serde(default)]
    pub wallpaper: ThemeWallpaper,
    #[serde(default)]
    pub custom_css: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub is_builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemePluginSource {
    pub id: String,
    pub name: String,
    pub url: String,
    pub enabled: bool,
    pub is_official: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemeRegistryEntry {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub appearance: ThemeAppearance,
    pub preview_colors: [String; 3],
    #[serde(default)]
    pub tags: Vec<String>,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemeRegistryDocument {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub themes: Vec<ThemeRegistryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteThemeCatalogItem {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    pub appearance: ThemeAppearance,
    pub preview_colors: [String; 3],
    pub tags: Vec<String>,
    pub download_url: String,
    pub source_id: String,
    pub source_name: String,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ThemeCatalogResult {
    pub items: Vec<RemoteThemeCatalogItem>,
    pub warnings: Vec<String>,
}

pub fn default_active_theme_id() -> String {
    DEFAULT_ACTIVE_THEME_ID.to_string()
}

/// Normalizes a theme ID to lowercase ASCII `[a-z0-9-_]`, capped at 64 chars.
pub fn sanitize_theme_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '_' {
            out.push(lower);
            last_dash = false;
        } else if (lower == '-' || lower.is_whitespace() || lower == '.')
            && !out.is_empty()
            && !last_dash
        {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 64 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Strips dangerous or external-loading CSS constructs (`@import`, remote `url(...)`,
/// `expression(`, `javascript:`) and truncates safely to `MAX_CUSTOM_CSS_BYTES`.
pub fn sanitize_custom_css(css: &str) -> String {
    let forbidden = [
        "@import",
        "url(http:",
        "url(https:",
        "url(\"http",
        "url('http",
        "url(//",
        "url(\"//",
        "url('//",
        "expression(",
        "javascript:",
    ];
    let mut cleaned_lines: Vec<&str> = Vec::new();
    for line in css.lines() {
        let compact: String = line
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(|c| c.to_lowercase())
            .collect();
        if forbidden.iter().any(|pat| compact.contains(pat)) {
            continue;
        }
        cleaned_lines.push(line);
    }
    let mut joined = cleaned_lines.join("\n");
    if joined.len() > MAX_CUSTOM_CSS_BYTES {
        let mut end = MAX_CUSTOM_CSS_BYTES;
        while end > 0 && !joined.is_char_boundary(end) {
            end -= 1;
        }
        joined.truncate(end);
    }
    joined
}

/// Validates and normalizes a `ThemeManifest` before persistence or application.
pub fn validate_and_normalize_manifest(
    mut manifest: ThemeManifest,
) -> Result<ThemeManifest, SonoraError> {
    manifest.schema_version = THEME_SCHEMA_VERSION;
    manifest.id = sanitize_theme_id(&manifest.id);
    if manifest.id.is_empty() {
        return Err(SonoraError::InvalidInput(
            "主题 ID 不能为空且需包含字母或数字".into(),
        ));
    }
    manifest.name = manifest.name.trim().to_string();
    if manifest.name.is_empty() {
        return Err(SonoraError::InvalidInput("主题名称不能为空".into()));
    }
    if manifest.author.trim().is_empty() {
        manifest.author = "Community".into();
    } else {
        manifest.author = manifest.author.trim().to_string();
    }
    if manifest.version.trim().is_empty() {
        manifest.version = "1.0.0".into();
    } else {
        manifest.version = manifest.version.trim().to_string();
    }
    manifest.description = manifest.description.trim().to_string();

    manifest.tokens.glass_blur_px = manifest.tokens.glass_blur_px.min(64);
    manifest.tokens.border_radius_px = manifest.tokens.border_radius_px.min(28);
    manifest.wallpaper.opacity = if manifest.wallpaper.opacity.is_finite() {
        manifest.wallpaper.opacity.clamp(0.0, 1.0)
    } else {
        default_wallpaper_opacity()
    };
    manifest.wallpaper.blur_px = manifest.wallpaper.blur_px.min(64);

    if manifest.wallpaper.kind == ThemeWallpaperKind::Image {
        let v = manifest.wallpaper.value.trim();
        if !v.starts_with("data:image/") {
            return Err(SonoraError::InvalidInput(
                "自定义图片壁纸仅支持本地导入的 data:image/ 格式".into(),
            ));
        }
        if v.len() > MAX_WALLPAPER_DATA_URI_BYTES {
            return Err(SonoraError::InvalidInput(
                "壁纸图片体积超过 3 MB 上限".into(),
            ));
        }
        manifest.wallpaper.value = v.to_string();
    } else if manifest.wallpaper.kind == ThemeWallpaperKind::Gradient {
        let v = manifest.wallpaper.value.trim();
        let lower = v.to_ascii_lowercase();
        if lower.contains("url(") || lower.contains("javascript:") {
            return Err(SonoraError::InvalidInput(
                "渐变壁纸包含不允许的表达式".into(),
            ));
        }
        manifest.wallpaper.value = v.to_string();
    } else {
        manifest.wallpaper.value.clear();
    }

    manifest.custom_css = manifest.custom_css.and_then(|css| {
        let sanitized = sanitize_custom_css(&css);
        if sanitized.trim().is_empty() {
            None
        } else {
            Some(sanitized)
        }
    });

    manifest.tags = manifest
        .tags
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .take(8)
        .collect();

    Ok(manifest)
}

pub fn builtin_default_theme() -> ThemeManifest {
    ThemeManifest {
        schema_version: THEME_SCHEMA_VERSION,
        id: "obsidian-glass".into(),
        name: "曜石液态玻璃".into(),
        author: "Sonora".into(),
        version: "1.0.0".into(),
        description: "经典暗夜曜石毛玻璃与靛蓝高光，默认沉浸视觉".into(),
        appearance: ThemeAppearance::Dark,
        preview_colors: ["#0e0f16".into(), "#6c8bff".into(), "#38bdf8".into()],
        tokens: ThemeTokens {
            accent: "#6c8bff".into(),
            accent_secondary: "#38bdf8".into(),
            surface_window: "rgba(14, 15, 22, 0.68)".into(),
            surface_sidebar: "rgba(24, 26, 36, 0.50)".into(),
            surface_card: "rgba(255, 255, 255, 0.055)".into(),
            surface_card_hover: "rgba(255, 255, 255, 0.095)".into(),
            surface_dock: "rgba(22, 24, 34, 0.72)".into(),
            surface_modal: "rgba(20, 22, 32, 0.90)".into(),
            text_primary: "rgba(255, 255, 255, 0.94)".into(),
            text_secondary: "rgba(255, 255, 255, 0.64)".into(),
            text_muted: "rgba(255, 255, 255, 0.42)".into(),
            rim_inner: "rgba(255, 255, 255, 0.12)".into(),
            rim_subtle: "rgba(255, 255, 255, 0.07)".into(),
            glass_blur_px: 28,
            border_radius_px: 14,
        },
        wallpaper: ThemeWallpaper {
            kind: ThemeWallpaperKind::Gradient,
            value: "radial-gradient(circle at 18% 12%, rgba(108, 139, 255, 0.22), transparent 46%), radial-gradient(circle at 86% 88%, rgba(56, 189, 248, 0.16), transparent 48%), linear-gradient(135deg, #0b0d14 0%, #111524 100%)".into(),
            opacity: 0.9,
            blur_px: 0,
        },
        custom_css: None,
        source_url: None,
        tags: vec!["默认".into(), "暗色".into(), "毛玻璃".into()],
        is_builtin: true,
    }
}

pub fn builtin_themes() -> Vec<ThemeManifest> {
    vec![
        builtin_default_theme(),
        ThemeManifest {
            schema_version: THEME_SCHEMA_VERSION,
            id: "nordic-frost".into(),
            name: "北欧霜雪".into(),
            author: "Sonora".into(),
            version: "1.0.0".into(),
            description: "通透昼光磨砂白玻璃，柔和灰蓝与冷冽层次感".into(),
            appearance: ThemeAppearance::Light,
            preview_colors: ["#f1f5f9".into(), "#4f46e5".into(), "#0ea5e9".into()],
            tokens: ThemeTokens {
                accent: "#4f46e5".into(),
                accent_secondary: "#0ea5e9".into(),
                surface_window: "rgba(241, 245, 251, 0.88)".into(),
                surface_sidebar: "rgba(255, 255, 255, 0.72)".into(),
                surface_card: "rgba(15, 23, 42, 0.045)".into(),
                surface_card_hover: "rgba(15, 23, 42, 0.085)".into(),
                surface_dock: "rgba(255, 255, 255, 0.82)".into(),
                surface_modal: "rgba(248, 250, 252, 0.95)".into(),
                text_primary: "rgba(15, 23, 42, 0.92)".into(),
                text_secondary: "rgba(30, 41, 59, 0.68)".into(),
                text_muted: "rgba(71, 85, 105, 0.56)".into(),
                rim_inner: "rgba(15, 23, 42, 0.11)".into(),
                rim_subtle: "rgba(15, 23, 42, 0.07)".into(),
                glass_blur_px: 30,
                border_radius_px: 14,
            },
            wallpaper: ThemeWallpaper {
                kind: ThemeWallpaperKind::Gradient,
                value: "radial-gradient(circle at 12% 18%, rgba(79, 70, 229, 0.13), transparent 46%), radial-gradient(circle at 88% 82%, rgba(14, 165, 233, 0.14), transparent 48%), linear-gradient(145deg, #f8fafc 0%, #e7eef8 100%)".into(),
                opacity: 1.0,
                blur_px: 0,
            },
            custom_css: None,
            source_url: None,
            tags: vec!["亮色".into(), "北欧".into(), "极简".into()],
            is_builtin: true,
        },
        ThemeManifest {
            schema_version: THEME_SCHEMA_VERSION,
            id: "sakura-dusk".into(),
            name: "樱落暮色".into(),
            author: "Sonora".into(),
            version: "1.0.0".into(),
            description: "暮紫玻璃底色配樱花粉与淡薰衣草微光".into(),
            appearance: ThemeAppearance::Dark,
            preview_colors: ["#1c1322".into(), "#f472b6".into(), "#c084fc".into()],
            tokens: ThemeTokens {
                accent: "#f472b6".into(),
                accent_secondary: "#c084fc".into(),
                surface_window: "rgba(26, 17, 32, 0.72)".into(),
                surface_sidebar: "rgba(38, 24, 46, 0.52)".into(),
                surface_card: "rgba(255, 220, 240, 0.06)".into(),
                surface_card_hover: "rgba(255, 220, 240, 0.11)".into(),
                surface_dock: "rgba(34, 21, 40, 0.78)".into(),
                surface_modal: "rgba(30, 19, 36, 0.92)".into(),
                text_primary: "rgba(255, 244, 250, 0.94)".into(),
                text_secondary: "rgba(244, 214, 232, 0.68)".into(),
                text_muted: "rgba(224, 184, 210, 0.45)".into(),
                rim_inner: "rgba(255, 200, 230, 0.16)".into(),
                rim_subtle: "rgba(255, 200, 230, 0.09)".into(),
                glass_blur_px: 30,
                border_radius_px: 16,
            },
            wallpaper: ThemeWallpaper {
                kind: ThemeWallpaperKind::Gradient,
                value: "radial-gradient(circle at 20% 18%, rgba(244, 114, 182, 0.24), transparent 46%), radial-gradient(circle at 82% 82%, rgba(192, 132, 252, 0.22), transparent 50%), linear-gradient(140deg, #160e1c 0%, #24162c 100%)".into(),
                opacity: 0.92,
                blur_px: 0,
            },
            custom_css: None,
            source_url: None,
            tags: vec!["暗色".into(), "柔粉".into(), "氛围".into()],
            is_builtin: true,
        },
        ThemeManifest {
            schema_version: THEME_SCHEMA_VERSION,
            id: "vinyl-warmth".into(),
            name: "黑胶暖调".into(),
            author: "Sonora".into(),
            version: "1.0.0".into(),
            description: "温暖浓缩咖啡棕与琥珀鎏金，复古唱片馆质感".into(),
            appearance: ThemeAppearance::Dark,
            preview_colors: ["#1a1410".into(), "#f59e0b".into(), "#fb923c".into()],
            tokens: ThemeTokens {
                accent: "#f59e0b".into(),
                accent_secondary: "#fb923c".into(),
                surface_window: "rgba(24, 18, 14, 0.74)".into(),
                surface_sidebar: "rgba(35, 26, 20, 0.56)".into(),
                surface_card: "rgba(255, 232, 198, 0.055)".into(),
                surface_card_hover: "rgba(255, 232, 198, 0.105)".into(),
                surface_dock: "rgba(32, 24, 18, 0.80)".into(),
                surface_modal: "rgba(28, 21, 16, 0.92)".into(),
                text_primary: "rgba(255, 248, 236, 0.94)".into(),
                text_secondary: "rgba(238, 216, 186, 0.68)".into(),
                text_muted: "rgba(210, 184, 150, 0.44)".into(),
                rim_inner: "rgba(255, 214, 150, 0.15)".into(),
                rim_subtle: "rgba(255, 214, 150, 0.085)".into(),
                glass_blur_px: 26,
                border_radius_px: 14,
            },
            wallpaper: ThemeWallpaper {
                kind: ThemeWallpaperKind::Gradient,
                value: "radial-gradient(circle at 22% 16%, rgba(245, 158, 11, 0.20), transparent 44%), radial-gradient(circle at 80% 85%, rgba(251, 146, 60, 0.16), transparent 50%), linear-gradient(150deg, #140f0c 0%, #221811 100%)".into(),
                opacity: 0.94,
                blur_px: 0,
            },
            custom_css: None,
            source_url: None,
            tags: vec!["暗色".into(), "暖色".into(), "复古".into()],
            is_builtin: true,
        },
        ThemeManifest {
            schema_version: THEME_SCHEMA_VERSION,
            id: "emerald-abyss".into(),
            name: "翡翠深海".into(),
            author: "Sonora".into(),
            version: "1.0.0".into(),
            description: "深海墨绿玻璃搭配薄荷青蓝光束，静谧而清晰".into(),
            appearance: ThemeAppearance::Dark,
            preview_colors: ["#0b1718".into(), "#10b981".into(), "#22d3ee".into()],
            tokens: ThemeTokens {
                accent: "#10b981".into(),
                accent_secondary: "#22d3ee".into(),
                surface_window: "rgba(10, 22, 24, 0.72)".into(),
                surface_sidebar: "rgba(15, 32, 34, 0.54)".into(),
                surface_card: "rgba(180, 255, 236, 0.05)".into(),
                surface_card_hover: "rgba(180, 255, 236, 0.095)".into(),
                surface_dock: "rgba(14, 29, 31, 0.78)".into(),
                surface_modal: "rgba(12, 25, 27, 0.92)".into(),
                text_primary: "rgba(238, 255, 250, 0.94)".into(),
                text_secondary: "rgba(190, 232, 222, 0.68)".into(),
                text_muted: "rgba(148, 204, 192, 0.44)".into(),
                rim_inner: "rgba(110, 231, 183, 0.16)".into(),
                rim_subtle: "rgba(110, 231, 183, 0.085)".into(),
                glass_blur_px: 28,
                border_radius_px: 14,
            },
            wallpaper: ThemeWallpaper {
                kind: ThemeWallpaperKind::Gradient,
                value: "radial-gradient(circle at 18% 15%, rgba(16, 185, 129, 0.22), transparent 46%), radial-gradient(circle at 84% 86%, rgba(34, 211, 238, 0.16), transparent 50%), linear-gradient(140deg, #081213 0%, #0e2022 100%)".into(),
                opacity: 0.92,
                blur_px: 0,
            },
            custom_css: None,
            source_url: None,
            tags: vec!["暗色".into(), "翡翠".into(), "清透".into()],
            is_builtin: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn all_registry_packs_survive_validation() {
        let registry: super::ThemeRegistryDocument =
            serde_json::from_str(include_str!("../../../themes/registry.json")).unwrap();
        for row in registry.themes {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../themes/packs")
                .join(format!("{}.sonora-theme.json", row.id));
            let pack = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let valid = super::validate_and_normalize_manifest(pack).unwrap();
            assert_eq!(valid.id, row.id);
            assert_eq!(valid.version, row.version);
        }
    }
    use super::*;

    #[test]
    fn sanitize_theme_id_normalizes_and_bounds() {
        assert_eq!(sanitize_theme_id("  My Cool.Theme! "), "my-cool-theme");
        assert_eq!(sanitize_theme_id("cyber_neon_01"), "cyber_neon_01");
        assert_eq!(sanitize_theme_id("%%%"), "");
        let long = "a".repeat(120);
        assert_eq!(sanitize_theme_id(&long).len(), 64);
    }

    #[test]
    fn sanitize_custom_css_strips_unsafe_rules() {
        let raw = r#"
@import url('https://evil.example/a.css');
.glass-card { border-radius: 18px; }
body { background: url(https://evil.example/bg.png); }
.x { width: expression(alert(1)); }
.y { color: #ff0000; }
"#;
        let cleaned = sanitize_custom_css(raw);
        assert!(!cleaned.contains("@import"));
        assert!(!cleaned.contains("https://evil.example"));
        assert!(!cleaned.contains("expression("));
        assert!(cleaned.contains("border-radius: 18px"));
        assert!(cleaned.contains("color: #ff0000"));
    }

    #[test]
    fn builtins_validate_cleanly() {
        let list = builtin_themes();
        assert_eq!(list.len(), 5);
        assert!(list.iter().any(|t| t.appearance == ThemeAppearance::Light));
        for theme in list {
            let norm = validate_and_normalize_manifest(theme).unwrap();
            assert!(!norm.id.is_empty());
        }
    }

    #[test]
    fn reject_non_data_image_wallpaper() {
        let mut t = builtin_default_theme();
        t.wallpaper = ThemeWallpaper {
            kind: ThemeWallpaperKind::Image,
            value: "https://example.com/pic.png".into(),
            opacity: 0.5,
            blur_px: 0,
        };
        assert!(validate_and_normalize_manifest(t).is_err());
    }
}
