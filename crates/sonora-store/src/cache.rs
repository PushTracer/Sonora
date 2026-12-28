use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use sonora_shared::{CacheStats, SonoraError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoverSize {
    Thumb256,
    Large800,
}

impl CoverSize {
    pub fn max_px(self) -> u32 {
        match self {
            Self::Thumb256 => 256,
            Self::Large800 => 800,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Thumb256 => "256",
            Self::Large800 => "800",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CacheManager {
    root_dir: PathBuf,
    covers_dir: PathBuf,
    custom_covers_dir: PathBuf,
    audio_dir: PathBuf,
    usage: Arc<Mutex<Option<Usage>>>,
}

#[derive(Debug)]
struct Usage {
    stats: CacheStats,
    sizes: HashMap<PathBuf, u64>,
    refreshed: Instant,
}

impl Usage {
    fn record(&mut self, path: PathBuf, bytes: u64, audio: bool) {
        let previous = self.sizes.insert(path, bytes);
        let stats = &mut self.stats;
        let (size, count) = if audio {
            (&mut stats.audio_bytes, &mut stats.audio_entries)
        } else {
            (&mut stats.cover_bytes, &mut stats.cover_entries)
        };
        *size = size
            .saturating_sub(previous.unwrap_or(0))
            .saturating_add(bytes);
        if previous.is_none() {
            *count += 1;
        }
    }
}

impl CacheManager {
    pub fn new(root_dir: impl Into<PathBuf>) -> Result<Self, SonoraError> {
        let root_dir = root_dir.into();
        let covers_dir = root_dir.join("covers");
        let custom_covers_dir = root_dir.join("custom_covers");
        let audio_dir = root_dir.join("audio");
        std::fs::create_dir_all(&covers_dir)
            .map_err(|e| SonoraError::Cache(format!("failed to create covers dir: {e}")))?;
        std::fs::create_dir_all(&custom_covers_dir)
            .map_err(|e| SonoraError::Cache(format!("failed to create custom covers dir: {e}")))?;
        std::fs::create_dir_all(&audio_dir)
            .map_err(|e| SonoraError::Cache(format!("failed to create audio dir: {e}")))?;
        Ok(Self {
            usage: Arc::default(),
            root_dir,
            covers_dir,
            custom_covers_dir,
            audio_dir,
        })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn covers_dir(&self) -> &Path {
        &self.covers_dir
    }

    pub fn audio_dir(&self) -> &Path {
        &self.audio_dir
    }

    pub fn cover_path(&self, hash: &str, size: CoverSize) -> PathBuf {
        if let Some(rest) = hash.strip_prefix("c_") {
            let safe_hex: String = rest.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            return self
                .custom_covers_dir
                .join(format!("{safe_hex}_{}.webp", size.suffix()));
        }
        let safe_hash: String = hash.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        self.covers_dir
            .join(format!("{safe_hash}_{}.webp", size.suffix()))
    }

    pub fn get_stats(&self) -> Result<CacheStats, SonoraError> {
        self.stats(true)
    }

    pub fn monitor_stats(&self) -> Result<CacheStats, SonoraError> {
        self.stats(false)
    }

    fn stats(&self, force: bool) -> Result<CacheStats, SonoraError> {
        let mut guard = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(snapshot) = guard.as_ref() {
            if !force && snapshot.refreshed.elapsed() < Duration::from_secs(60) {
                return Ok(snapshot.stats.clone());
            }
        }
        let mut snapshot = Usage {
            stats: CacheStats::default(),
            sizes: HashMap::new(),
            refreshed: Instant::now(),
        };
        for dir in [&self.audio_dir, &self.covers_dir] {
            let entries = std::fs::read_dir(dir).map_err(|e| SonoraError::Cache(e.to_string()))?;
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        snapshot.record(entry.path(), meta.len(), dir == &self.audio_dir);
                    }
                }
            }
        }
        let stats = snapshot.stats.clone();
        *guard = Some(snapshot);
        Ok(stats)
    }

    pub fn track_file(&self, path: PathBuf) {
        if path.parent() != Some(self.audio_dir()) && path.parent() != Some(self.covers_dir()) {
            return;
        }
        if let Some(snapshot) = self
            .usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            if let Ok(meta) = path.metadata() {
                let audio = path.parent() == Some(self.audio_dir());
                snapshot.record(path, meta.len(), audio);
            }
        }
    }

    pub fn invalidate_stats(&self) {
        *self.usage.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Evicts oldest cover files by modification time until total size <= `max_bytes`.
    pub fn evict_covers_lru(&self, max_bytes: u64) -> Result<u64, SonoraError> {
        let n = evict_dir_lru(&self.covers_dir, max_bytes)?;
        if n > 0 {
            self.invalidate_stats();
        }
        Ok(n)
    }

    pub fn clear_covers(&self) -> Result<(), SonoraError> {
        let result = clear_dir_files(&self.covers_dir, &[]);
        self.invalidate_stats();
        result
    }

    pub fn clear_audio_except(&self, protected: &[String]) -> Result<(), SonoraError> {
        let result = clear_dir_files(&self.audio_dir, protected);
        self.invalidate_stats();
        result
    }
}

fn evict_dir_lru(dir: &Path, max_bytes: u64) -> Result<u64, SonoraError> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes = 0u64;

    let entries = std::fs::read_dir(dir)
        .map_err(|e| SonoraError::Cache(format!("failed to read cache dir: {e}")))?;
    for entry in entries.flatten() {
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                total_bytes = total_bytes.saturating_add(len);
                files.push((entry.path(), len, mtime));
            }
        }
    }

    if total_bytes <= max_bytes {
        return Ok(0);
    }

    files.sort_by_key(|(_, _, mtime)| *mtime);
    let mut evicted = 0u64;
    for (path, len, _) in files {
        if total_bytes <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(len);
            evicted = evicted.saturating_add(1);
        }
    }
    Ok(evicted)
}

fn clear_dir_files(dir: &Path, protected: &[String]) -> Result<(), SonoraError> {
    if !dir.exists() {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir)
        .map_err(|e| SonoraError::Cache(format!("failed to read cache dir: {e}")))?;
    let mut failed = 0usize;
    let mut last_err: Option<String> = None;
    let keep: Vec<_> = protected
        .iter()
        .map(|key| {
            let safe: String = key
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            dir.join(format!("{safe}.m4s"))
        })
        .collect();
    for entry in entries {
        let entry = entry.map_err(|e| SonoraError::Cache(e.to_string()))?;
        let path = entry.path();
        if path.is_file() && !keep.contains(&path) {
            if let Err(e) = std::fs::remove_file(&path) {
                failed += 1;
                last_err = Some(e.to_string());
            }
        }
    }
    if failed > 0 {
        return Err(SonoraError::Cache(format!(
            "有 {failed} 个缓存文件正在播放或被占用，未能清理（{}）",
            last_err.unwrap_or_default()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;
    use std::time::Duration;

    #[test]
    fn stats_and_lru_eviction() {
        let unique = format!(
            "sonora_cache_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let manager = CacheManager::new(&root).unwrap();

        let p1 = manager.cover_path("aaaa", CoverSize::Thumb256);
        let p2 = manager.cover_path("bbbb", CoverSize::Thumb256);
        let p3 = manager.cover_path("cccc", CoverSize::Thumb256);

        std::fs::write(&p1, vec![1u8; 100]).unwrap();
        sleep(Duration::from_millis(25));
        std::fs::write(&p2, vec![2u8; 100]).unwrap();
        sleep(Duration::from_millis(25));
        std::fs::write(&p3, vec![3u8; 100]).unwrap();

        let stats = manager.get_stats().unwrap();
        assert_eq!(stats.cover_entries, 3);
        assert_eq!(stats.cover_bytes, 300);
        std::fs::write(&p3, vec![3u8; 90]).unwrap();
        manager.track_file(p3.clone());
        manager.track_file(p3.clone());
        assert_eq!(manager.monitor_stats().unwrap().cover_bytes, 290);
        assert_eq!(manager.monitor_stats().unwrap().cover_entries, 3);

        let evicted = manager.evict_covers_lru(200).unwrap();
        assert_eq!(evicted, 1);
        assert!(!p1.exists());
        assert!(p2.exists());
        assert!(p3.exists());

        let custom = manager.cover_path("c_abcd", CoverSize::Thumb256);
        let active = manager.audio_dir().join("BV1_A_12.m4s");
        let idle = manager.audio_dir().join("BV2.m4s");
        for p in [&custom, &active, &idle] {
            std::fs::write(p, b"test").unwrap();
        }
        manager.clear_audio_except(&["BV1_A:12".into()]).unwrap();
        assert!(!idle.exists() && active.exists() && p2.exists());
        manager.clear_covers().unwrap();
        assert!(custom.exists() && active.exists());
        let after = manager.get_stats().unwrap();
        assert_eq!(after.cover_entries, 0);

        let _ = std::fs::remove_dir_all(root);
    }
}
