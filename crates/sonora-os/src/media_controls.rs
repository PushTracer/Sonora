use std::time::Duration;

use raw_window_handle::HasWindowHandle;
use sonora_shared::{PlaybackSnapshot, PlaybackState, SonoraError};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub enum MediaControlAction {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    SeekMs(u64),
}

pub struct MediaControlsBridge {
    controls: Option<MediaControls>,
}

// `souvlaki::MediaControls` is created and controlled on the main app thread/handler.
unsafe impl Send for MediaControlsBridge {}

impl MediaControlsBridge {
    pub fn is_active(&self) -> bool {
        self.controls.is_some()
    }

    pub fn disabled() -> Self {
        Self { controls: None }
    }

    pub fn attach<W, F>(window: &W, on_action: F) -> Result<Self, SonoraError>
    where
        W: HasWindowHandle,
        F: Fn(MediaControlAction) + Send + 'static,
    {
        #[cfg(target_os = "windows")]
        let hwnd = {
            use raw_window_handle::RawWindowHandle;
            let handle = window
                .window_handle()
                .map_err(|e| SonoraError::Internal(format!("window handle error: {e}")))?;
            match handle.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
                _ => None,
            }
        };
        #[cfg(not(target_os = "windows"))]
        let hwnd: Option<*mut std::ffi::c_void> = {
            let _ = window;
            None
        };

        let config = PlatformConfig {
            dbus_name: "sonora",
            display_name: "Sonora",
            hwnd,
        };

        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(e) => {
                warn!("SMTC/Now Playing unavailable: {e:?}");
                return Ok(Self { controls: None });
            }
        };

        if let Err(e) = controls.attach(move |event| {
            let action = match event {
                MediaControlEvent::Play => Some(MediaControlAction::Play),
                MediaControlEvent::Pause => Some(MediaControlAction::Pause),
                MediaControlEvent::Toggle => Some(MediaControlAction::Toggle),
                MediaControlEvent::Next => Some(MediaControlAction::Next),
                MediaControlEvent::Previous => Some(MediaControlAction::Previous),
                MediaControlEvent::Stop => Some(MediaControlAction::Stop),
                MediaControlEvent::SetPosition(pos) => {
                    Some(MediaControlAction::SeekMs(pos.0.as_millis() as u64))
                }
                _ => None,
            };
            if let Some(a) = action {
                on_action(a);
            }
        }) {
            warn!("failed to attach media controls event handler: {e:?}");
            return Ok(Self { controls: None });
        }

        info!("initialized OS media controls (SMTC / Now Playing / MPRIS2)");
        Ok(Self {
            controls: Some(controls),
        })
    }

    pub fn update_metadata(
        &mut self,
        title: &str,
        artist: &str,
        cover_url: Option<&str>,
        duration_ms: u64,
    ) {
        let Some(ref mut c) = self.controls else {
            return;
        };
        let metadata = MediaMetadata {
            title: Some(title),
            artist: Some(artist),
            album: Some("Sonora"),
            cover_url,
            duration: if duration_ms > 0 {
                Some(Duration::from_millis(duration_ms))
            } else {
                None
            },
        };
        if let Err(e) = c.set_metadata(metadata) {
            warn!("failed to update SMTC metadata: {e:?}");
        }
    }

    pub fn sync_snapshot(&mut self, snapshot: &PlaybackSnapshot) {
        let Some(ref mut c) = self.controls else {
            return;
        };
        let progress = Some(MediaPosition(Duration::from_millis(snapshot.position_ms)));
        let pb = match snapshot.state {
            PlaybackState::Playing => MediaPlayback::Playing { progress },
            PlaybackState::Paused | PlaybackState::Buffering => MediaPlayback::Paused { progress },
            PlaybackState::Idle | PlaybackState::Error => MediaPlayback::Stopped,
        };
        if let Err(e) = c.set_playback(pb) {
            warn!("failed to update SMTC playback state: {e:?}");
        }
    }
}
