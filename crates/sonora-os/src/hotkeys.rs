use std::thread;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tracing::{info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    PlayPause,
    NextTrack,
    PreviousTrack,
    ToggleWindow,
}

pub struct HotkeyManager {
    _manager: Option<GlobalHotKeyManager>,
}

// `GlobalHotKeyManager` owns a Win32 message-only window handle created on setup and only dropped on exit.
unsafe impl Send for HotkeyManager {}

impl HotkeyManager {
    /// Registers default global media keys and `Ctrl+Alt+Space` toggle shortcut.
    /// Gracefully skips any hotkey already claimed by another application.
    pub fn register_defaults<F>(on_action: F) -> Self
    where
        F: Fn(HotkeyAction) + Send + 'static,
    {
        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => m,
            Err(e) => {
                warn!("global-hotkey unavailable: {e}");
                return Self { _manager: None };
            }
        };

        let bindings = [
            (HotKey::new(None, Code::MediaPlayPause), HotkeyAction::PlayPause),
            (HotKey::new(None, Code::MediaTrackNext), HotkeyAction::NextTrack),
            (HotKey::new(None, Code::MediaTrackPrevious), HotkeyAction::PreviousTrack),
            (
                HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space),
                HotkeyAction::ToggleWindow,
            ),
        ];

        let mut registered: Vec<(u32, HotkeyAction)> = Vec::new();
        for (hk, action) in bindings {
            match manager.register(hk) {
                Ok(()) => registered.push((hk.id(), action)),
                Err(e) => warn!("could not register global hotkey {action:?}: {e}"),
            }
        }

        if registered.is_empty() {
            return Self { _manager: Some(manager) };
        }

        info!("registered {} global hotkeys", registered.len());
        let _ = thread::Builder::new()
            .name("sonora-hotkeys".into())
            .spawn(move || {
                let rx = GlobalHotKeyEvent::receiver();
                while let Ok(event) = rx.recv() {
                    if event.state == HotKeyState::Pressed {
                        if let Some((_, action)) = registered.iter().find(|(id, _)| *id == event.id) {
                            on_action(*action);
                        }
                    }
                }
            });

        Self {
            _manager: Some(manager),
        }
    }
}
