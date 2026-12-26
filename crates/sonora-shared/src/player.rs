use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackState {
    #[default]
    Idle,
    Buffering,
    Playing,
    Paused,
    Error,
}

impl PlaybackState {
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Buffering => 1,
            Self::Playing => 2,
            Self::Paused => 3,
            Self::Error => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AudioQualityPref {
    #[default]
    AutoMax,
    LosslessOnlyFallbackHQ,
    HighAac,
    DataSaver,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioQualityInfo {
    /// 30251 = Hi-Res FLAC, 30280 = HQ AAC, 30232 = Standard AAC, 30216 = Data Saver AAC.
    pub codec_id: u32,
    pub codec_label: String,
    pub sample_rate: u32,
    pub bit_depth: Option<u16>,
    pub bitrate_kbps: u32,
    pub cdn_host: String,
    pub is_fallback: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedAudioStream {
    pub urls: Vec<String>,
    pub quality: AudioQualityInfo,
    pub mime_type: String,
    pub codecs: String,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayableTrack {
    pub bvid: String,
    pub aid: i64,
    pub cid: i64,
    pub title: String,
    pub part_title: Option<String>,
    pub owner_name: String,
    pub cover_url: String,
    pub cover_hash: Option<String>,
    pub duration_sec: i64,
    #[serde(default)]
    pub clip_segments: Vec<crate::TrackClipSegment>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    pub state: PlaybackState,
    pub track_key: Option<String>,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub buffered_ms: u64,
    pub quality: Option<AudioQualityInfo>,
    pub volume: f32,
    pub muted: bool,
    pub current_track: Option<PlayableTrack>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueueSnapshot {
    pub items: Vec<PlayableTrack>,
    pub current_index: Option<usize>,
    pub mode: PlayMode,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlayMode {
    #[default]
    Sequential,
    RepeatOne,
    RepeatAll,
    Shuffle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EqBand {
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EqSettings {
    pub enabled: bool,
    pub preamp_db: f32,
    pub bands: Vec<EqBand>,
}

impl Default for EqSettings {
    fn default() -> Self {
        let freqs = [
            32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
        ];
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands: freqs
                .into_iter()
                .map(|freq_hz| EqBand {
                    freq_hz,
                    gain_db: 0.0,
                    q: 1.41,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FftFrame {
    pub bands: [f32; 32],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncEvent {
    FoldersSynced { count: usize },
    FolderTracksSynced { media_id: i64, count: usize },
    AccountUpdated { is_logged_in: bool, is_vip: bool },
    QualityFallback { track_key: String, codec_label: String },
    PlaybackChanged { snapshot: PlaybackSnapshot },
    QueueChanged { queue: QueueSnapshot },
    ThemeChanged { theme: crate::ThemeManifest },
    CookieRefreshNeeded,
    Notice { level: String, message: String },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CacheStats {
    pub audio_bytes: u64,
    pub audio_entries: u64,
    pub cover_bytes: u64,
    pub cover_entries: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerfMetrics {
    pub cpu_total_percent: f32,
    pub cpu_core_percent: f32,
    pub mem_total_bytes: u64,
    pub mem_core_bytes: u64,
    pub audio_cache_bytes: u64,
    pub cover_cache_bytes: u64,
    pub net_rx_bytes_per_sec: u64,
    pub playback_state: PlaybackState,
    pub codec_label: Option<String>,
    pub sample_rate: Option<u32>,
    pub underrun_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub quality_pref: AudioQualityPref,
    pub audio_cache_limit_bytes: u64,
    pub cover_cache_limit_bytes: u64,
    pub close_to_tray: bool,
    pub crossfade_secs: f32,
    pub loudness_norm: bool,
    pub volume: f32,
    pub eq: EqSettings,
    #[serde(default)]
    pub perf_monitor_enabled: bool,
    #[serde(default = "crate::default_active_theme_id")]
    pub active_theme_id: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            quality_pref: AudioQualityPref::AutoMax,
            audio_cache_limit_bytes: 2 * 1024 * 1024 * 1024, // 2 GB
            cover_cache_limit_bytes: 500 * 1024 * 1024,      // 500 MB
            close_to_tray: true,
            crossfade_secs: 0.0,
            loudness_norm: false,
            volume: 0.85,
            eq: EqSettings::default(),
            perf_monitor_enabled: false,
            active_theme_id: crate::default_active_theme_id(),
        }
    }
}
