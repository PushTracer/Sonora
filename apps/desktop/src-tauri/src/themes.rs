use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sonora_shared::{
    builtin_default_theme, builtin_themes, validate_and_normalize_manifest,
    RemoteThemeCatalogItem, SonoraError, ThemeAppearance, ThemeCatalogResult, ThemeManifest,
    ThemeRegistryDocument,
};
use sonora_store::{Database, OFFICIAL_THEME_SOURCE_ID, OFFICIAL_THEME_SOURCE_NAME};
use tracing::warn;
use url::Url;

const MAX_REMOTE_JSON_BYTES: usize = 512 * 1024;
const MAX_LOCAL_JSON_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct ThemeManager {
    themes_dir: PathBuf,
    http: reqwest::Client,
}

impl ThemeManager {
    pub fn new(themes_dir: PathBuf) -> Result<Self, SonoraError> {
        let _ = std::fs::create_dir_all(&themes_dir);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("Sonora-Theme-Plugin/0.1")
            .build()
            .map_err(|e| SonoraError::Internal(format!("failed to build theme http client: {e}")))?;
        Ok(Self { themes_dir, http })
    }

    pub fn themes_dir(&self) -> &Path {
        &self.themes_dir
    }

    /// Lists all available themes: curated built-ins, SQLite-installed themes, and
    /// any manually dropped `*.json` theme plugin files inside `<app_data_dir>/themes/`.
    pub async fn list_all_themes(&self, db: &Database) -> Result<Vec<ThemeManifest>, SonoraError> {
        let mut list = builtin_themes();
        let builtin_ids: HashSet<String> = list.iter().map(|t| t.id.clone()).collect();
        let mut seen: HashSet<String> = builtin_ids.clone();

        for t in db.list_installed_themes().await? {
            if builtin_ids.contains(&t.id) {
                continue;
            }
            if seen.insert(t.id.clone()) {
                list.push(t);
            }
        }

        for mut t in scan_local_theme_files(&self.themes_dir) {
            if builtin_ids.contains(&t.id) || !seen.insert(t.id.clone()) {
                continue;
            }
            t.is_builtin = false;
            list.push(t);
        }

        Ok(list)
    }

    pub async fn get_active_theme(&self, db: &Database) -> Result<ThemeManifest, SonoraError> {
        let settings = db.get_settings().await?;
        let all = self.list_all_themes(db).await?;
        Ok(all
            .into_iter()
            .find(|t| t.id == settings.active_theme_id)
            .unwrap_or_else(builtin_default_theme))
    }

    pub async fn find_theme(&self, db: &Database, id: &str) -> Result<Option<ThemeManifest>, SonoraError> {
        let all = self.list_all_themes(db).await?;
        Ok(all.into_iter().find(|t| t.id == id))
    }

    pub fn save_local_theme_file(&self, manifest: &ThemeManifest) -> Result<PathBuf, SonoraError> {
        std::fs::create_dir_all(&self.themes_dir)
            .map_err(|e| SonoraError::Internal(format!("无法创建主题目录: {e}")))?;
        let file_path = self
            .themes_dir
            .join(format!("{}.sonora-theme.json", manifest.id));
        let json = serde_json::to_string_pretty(manifest)
            .map_err(|e| SonoraError::Internal(format!("主题序列化失败: {e}")))?;
        std::fs::write(&file_path, json)
            .map_err(|e| SonoraError::Internal(format!("写入主题文件失败: {e}")))?;
        Ok(file_path)
    }

    pub fn remove_local_theme_file(&self, id: &str) {
        let primary = self.themes_dir.join(format!("{id}.sonora-theme.json"));
        let alt = self.themes_dir.join(format!("{id}.json"));
        let _ = std::fs::remove_file(primary);
        let _ = std::fs::remove_file(alt);
    }

    pub async fn fetch_catalog(&self, db: &Database) -> Result<ThemeCatalogResult, SonoraError> {
        let installed_ids: HashSet<String> = self
            .list_all_themes(db)
            .await?
            .into_iter()
            .map(|t| t.id)
            .collect();
        let sources = db.list_theme_sources().await?;

        let mut items: Vec<RemoteThemeCatalogItem> = Vec::new();
        let mut seen_keys: HashSet<String> = HashSet::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut official_loaded = false;

        for source in sources.into_iter().filter(|s| s.enabled) {
            match self.fetch_text_with_mirrors(&source.url).await {
                Ok((resolved_url, body)) => {
                    if let Ok(doc) = serde_json::from_str::<ThemeRegistryDocument>(&body) {
                        if source.is_official {
                            official_loaded = true;
                        }
                        for entry in doc.themes {
                            let download_url = resolve_entry_url(&resolved_url, &entry.download_url);
                            let dedup_key = format!("{}:{}", source.id, entry.id);
                            if !seen_keys.insert(dedup_key) {
                                continue;
                            }
                            items.push(RemoteThemeCatalogItem {
                                installed: installed_ids.contains(&entry.id),
                                id: entry.id,
                                name: entry.name,
                                author: entry.author,
                                version: entry.version,
                                description: entry.description,
                                appearance: entry.appearance,
                                preview_colors: entry.preview_colors,
                                tags: entry.tags,
                                download_url,
                                source_id: source.id.clone(),
                                source_name: source.name.clone(),
                            });
                        }
                    } else if let Ok(manifest) = serde_json::from_str::<ThemeManifest>(&body) {
                        if source.is_official {
                            official_loaded = true;
                        }
                        if let Ok(norm) = validate_and_normalize_manifest(manifest) {
                            let dedup_key = format!("{}:{}", source.id, norm.id);
                            if seen_keys.insert(dedup_key) {
                                items.push(RemoteThemeCatalogItem {
                                    installed: installed_ids.contains(&norm.id),
                                    id: norm.id,
                                    name: norm.name,
                                    author: norm.author,
                                    version: norm.version,
                                    description: norm.description,
                                    appearance: norm.appearance,
                                    preview_colors: norm.preview_colors,
                                    tags: norm.tags,
                                    download_url: source.url.clone(),
                                    source_id: source.id.clone(),
                                    source_name: source.name.clone(),
                                });
                            }
                        }
                    } else {
                        warnings.push(format!("主题源「{}」返回格式无法解析", source.name));
                    }
                }
                Err(e) => {
                    warn!("theme source {} fetch failed: {e}", source.name);
                    warnings.push(format!("暂时无法连接「{}」，已尝试镜像回退", source.name));
                }
            }
        }

        if !official_loaded {
            for mut fallback in fallback_official_catalog() {
                let dedup_key = format!("{}:{}", fallback.source_id, fallback.id);
                if seen_keys.insert(dedup_key) {
                    fallback.installed = installed_ids.contains(&fallback.id);
                    items.push(fallback);
                }
            }
        }

        Ok(ThemeCatalogResult { items, warnings })
    }

    pub async fn install_from_url(
        &self,
        db: &Database,
        raw_url: &str,
        now: i64,
    ) -> Result<ThemeManifest, SonoraError> {
        let (_, body) = self.fetch_text_with_mirrors(raw_url).await?;
        let mut manifest: ThemeManifest = serde_json::from_str(&body)
            .map_err(|e| SonoraError::InvalidInput(format!("主题 JSON 解析失败: {e}")))?;

        let builtin_ids: HashSet<String> = builtin_themes().into_iter().map(|t| t.id).collect();
        manifest.is_builtin = false;
        manifest.source_url = Some(raw_url.trim().to_string());
        manifest = validate_and_normalize_manifest(manifest)?;
        if builtin_ids.contains(&manifest.id) {
            manifest.id = format!("{}-plugin", manifest.id);
        }

        db.upsert_installed_theme(&manifest, now).await?;
        let _ = self.save_local_theme_file(&manifest);
        Ok(manifest)
    }

    pub fn open_themes_folder(&self) -> Result<String, SonoraError> {
        std::fs::create_dir_all(&self.themes_dir)
            .map_err(|e| SonoraError::Internal(format!("无法创建主题目录: {e}")))?;
        let path_str = self.themes_dir.to_string_lossy().to_string();

        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer.exe")
                .arg(&path_str)
                .spawn()
                .map_err(|e| SonoraError::Internal(format!("打开主题目录失败: {e}")))?;
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .arg(&path_str)
                .spawn()
                .map_err(|e| SonoraError::Internal(format!("打开主题目录失败: {e}")))?;
        }
        #[cfg(target_os = "linux")]
        {
            std::process::Command::new("xdg-open")
                .arg(&path_str)
                .spawn()
                .map_err(|e| SonoraError::Internal(format!("打开主题目录失败: {e}")))?;
        }

        Ok(path_str)
    }

    async fn fetch_text_with_mirrors(&self, raw: &str) -> Result<(String, String), SonoraError> {
        let candidates = expand_source_urls(raw)?;
        let mut last_err = String::from("无可用地址");
        for url in candidates {
            match self.http.get(&url).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let bytes = resp
                        .bytes()
                        .await
                        .map_err(|e| SonoraError::Network(format!("读取响应失败: {}", e.without_url())))?;
                    if bytes.len() > MAX_REMOTE_JSON_BYTES {
                        return Err(SonoraError::InvalidInput("远程主题文件超过 512 KB 限制".into()));
                    }
                    let text = String::from_utf8(bytes.to_vec())
                        .map_err(|_| SonoraError::InvalidInput("远程主题文件不是有效 UTF-8".into()))?;
                    return Ok((url, text));
                }
                Ok(resp) => {
                    last_err = format!("HTTP {}", resp.status());
                }
                Err(e) => {
                    last_err = e.without_url().to_string();
                }
            }
        }
        Err(SonoraError::Network(format!("获取主题资源失败: {last_err}")))
    }
}

/// Expands a user-provided plugin source (`owner/repo`, GitHub URL, raw GitHub URL,
/// or direct HTTPS JSON URL) into ordered fetch candidates with China-friendly jsDelivr fallback.
pub fn expand_source_urls(raw: &str) -> Result<Vec<String>, SonoraError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(SonoraError::InvalidInput("插件源地址不能为空".into()));
    }

    // `owner/repo` shorthand
    if !trimmed.contains("://") {
        let parts: Vec<&str> = trimmed.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() == 2
            && parts
                .iter()
                .all(|p| p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
        {
            let owner = parts[0];
            let repo = parts[1];
            return Ok(vec![
                format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@main/themes/registry.json"),
                format!("https://raw.githubusercontent.com/{owner}/{repo}/main/themes/registry.json"),
                format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@main/registry.json"),
                format!("https://raw.githubusercontent.com/{owner}/{repo}/main/registry.json"),
            ]);
        }
        return Err(SonoraError::InvalidInput(
            "请输入有效的 HTTPS JSON 地址或 GitHub 仓库（如 owner/repo）".into(),
        ));
    }

    let parsed = Url::parse(trimmed)
        .map_err(|_| SonoraError::InvalidInput("插件源 URL 格式无效".into()))?;
    match parsed.scheme() {
        "https" | "http" => {}
        _ => {
            return Err(SonoraError::InvalidInput(
                "仅支持 http/https 协议的主题源地址".into(),
            ));
        }
    }
    if let Some(host) = parsed.host_str() {
        let h = host.to_ascii_lowercase();
        if h == "localhost" || h == "127.0.0.1" || h == "::1" || h == "0.0.0.0" {
            return Err(SonoraError::InvalidInput("不允许连接本地回环地址作为远程主题源".into()));
        }
    }

    // `https://github.com/owner/repo`
    if parsed.host_str() == Some("github.com") {
        let segs: Vec<&str> = parsed.path_segments().map(|s| s.collect()).unwrap_or_default();
        if segs.len() == 2 {
            let owner = segs[0];
            let repo = segs[1].trim_end_matches(".git");
            return Ok(vec![
                format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@main/themes/registry.json"),
                format!("https://raw.githubusercontent.com/{owner}/{repo}/main/themes/registry.json"),
                format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@main/registry.json"),
                format!("https://raw.githubusercontent.com/{owner}/{repo}/main/registry.json"),
            ]);
        }
        if segs.len() >= 5 && segs[2] == "blob" {
            let owner = segs[0];
            let repo = segs[1];
            let branch = segs[3];
            let rest = segs[4..].join("/");
            return Ok(vec![
                format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@{branch}/{rest}"),
                format!("https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{rest}"),
            ]);
        }
    }

    // `https://raw.githubusercontent.com/owner/repo/branch/path`
    if parsed.host_str() == Some("raw.githubusercontent.com") {
        let segs: Vec<&str> = parsed.path_segments().map(|s| s.collect()).unwrap_or_default();
        if segs.len() >= 4 {
            let owner = segs[0];
            let repo = segs[1];
            let branch = segs[2];
            let rest = segs[3..].join("/");
            return Ok(vec![
                format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@{branch}/{rest}"),
                trimmed.to_string(),
            ]);
        }
    }

    Ok(vec![trimmed.to_string()])
}

fn resolve_entry_url(base_url: &str, entry_url: &str) -> String {
    if entry_url.starts_with("http://") || entry_url.starts_with("https://") {
        return entry_url.to_string();
    }
    if let Ok(base) = Url::parse(base_url) {
        if let Ok(joined) = base.join(entry_url) {
            return joined.to_string();
        }
    }
    entry_url.to_string()
}

pub fn scan_local_theme_files(dir: &Path) -> Vec<ThemeManifest> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_json = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("json"))
            .unwrap_or(false);
        if !is_json {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > MAX_LOCAL_JSON_BYTES {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(manifest) = serde_json::from_str::<ThemeManifest>(&raw) {
            if let Ok(norm) = validate_and_normalize_manifest(manifest) {
                found.push(norm);
            }
        }
    }
    found
}

fn fallback_official_catalog() -> Vec<RemoteThemeCatalogItem> {
    let packs: &[(&str, &str, &str, ThemeAppearance, [&str; 3], &[&str], &str)] = &[
        (
            "cyber-neon",
            "赛博霓虹",
            "霓虹洋红与电光青蓝交织的赛博夜色玻璃",
            ThemeAppearance::Dark,
            ["#0e091a", "#f43f5e", "#22d3ee"],
            &["暗色", "赛博", "高饱和"],
            "https://raw.githubusercontent.com/PushTracer/Sonora/main/themes/packs/cyber-neon.sonora-theme.json",
        ),
        (
            "kyoto-paper",
            "京都和纸",
            "温润米白和纸底色与朱印红点缀，柔和护眼亮色",
            ThemeAppearance::Light,
            ["#f6f2ea", "#d9483b", "#3b5bdb"],
            &["亮色", "人文", "柔和"],
            "https://raw.githubusercontent.com/PushTracer/Sonora/main/themes/packs/kyoto-paper.sonora-theme.json",
        ),
        (
            "midnight-violet",
            "午夜鸢尾",
            "静谧午夜紫晶玻璃与兰花微光，适合深夜聆听",
            ThemeAppearance::Dark,
            ["#120f24", "#a78bfa", "#e879f9"],
            &["暗色", "紫调", "氛围"],
            "https://raw.githubusercontent.com/PushTracer/Sonora/main/themes/packs/midnight-violet.sonora-theme.json",
        ),
        (
            "matcha-mist",
            "宇治晨雾",
            "清透鼠尾草抹茶白玻璃，清新自然的昼光质感",
            ThemeAppearance::Light,
            ["#eff5f0", "#2f855a", "#38a169"],
            &["亮色", "自然", "护眼"],
            "https://raw.githubusercontent.com/PushTracer/Sonora/main/themes/packs/matcha-mist.sonora-theme.json",
        ),
        (
            "sunset-synth",
            "落日余晖",
            "珊瑚橘与暮紫渐变天幕，温暖浪漫的黄昏播放器",
            ThemeAppearance::Dark,
            ["#1f121d", "#fb7185", "#f59e0b"],
            &["暗色", "日落", "暖色"],
            "https://raw.githubusercontent.com/PushTracer/Sonora/main/themes/packs/sunset-synth.sonora-theme.json",
        ),
    ];

    packs
        .iter()
        .map(|(id, name, desc, app, colors, tags, url)| RemoteThemeCatalogItem {
            id: (*id).into(),
            name: (*name).into(),
            author: "Sonora Community".into(),
            version: "1.0.0".into(),
            description: (*desc).into(),
            appearance: *app,
            preview_colors: [colors[0].into(), colors[1].into(), colors[2].into()],
            tags: tags.iter().map(|t| (*t).into()).collect(),
            download_url: (*url).into(),
            source_id: OFFICIAL_THEME_SOURCE_ID.into(),
            source_name: OFFICIAL_THEME_SOURCE_NAME.into(),
            installed: false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_source_urls_handles_shorthand_and_mirrors() {
        let gh = expand_source_urls("PushTracer/Sonora").unwrap();
        assert!(gh[0].starts_with("https://cdn.jsdelivr.net/gh/PushTracer/Sonora@main/"));
        assert!(gh[1].starts_with("https://raw.githubusercontent.com/PushTracer/Sonora/main/"));

        let raw = expand_source_urls(
            "https://raw.githubusercontent.com/acme/themes/main/themes/registry.json",
        )
        .unwrap();
        assert_eq!(
            raw[0],
            "https://cdn.jsdelivr.net/gh/acme/themes@main/themes/registry.json"
        );
        assert_eq!(
            raw[1],
            "https://raw.githubusercontent.com/acme/themes/main/themes/registry.json"
        );

        let direct = expand_source_urls("https://themes.example.com/registry.json").unwrap();
        assert_eq!(direct, vec!["https://themes.example.com/registry.json"]);

        assert!(expand_source_urls("http://127.0.0.1:8080/r.json").is_err());
        assert!(expand_source_urls("file:///etc/passwd").is_err());
    }

    #[test]
    fn scan_local_theme_files_discovers_valid_manifest() {
        let tmp = std::env::temp_dir().join(format!("sonora_theme_scan_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut sample = builtin_default_theme();
        sample.id = "local-drop-test".into();
        sample.name = "Local Drop".into();
        std::fs::write(
            tmp.join("local-drop-test.sonora-theme.json"),
            serde_json::to_string(&sample).unwrap(),
        )
        .unwrap();
        std::fs::write(tmp.join("broken.json"), "{ invalid").unwrap();

        let found = scan_local_theme_files(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "local-drop-test");
    }
}
