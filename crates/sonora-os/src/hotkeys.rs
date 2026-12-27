use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    thread,
};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    PlayPause,
    NextTrack,
    PreviousTrack,
    ToggleWindow,
}
const ACTIONS: [HotkeyAction; 4] = [
    HotkeyAction::ToggleWindow,
    HotkeyAction::PlayPause,
    HotkeyAction::PreviousTrack,
    HotkeyAction::NextTrack,
];
type Bindings = HashMap<u32, (HotKey, HotkeyAction)>;

pub struct HotkeyManager {
    manager: Option<GlobalHotKeyManager>,
    registered: Arc<Mutex<Bindings>>,
    media_fallback: bool,
}

// Owned by AppState. Registration and teardown occur on the Tauri UI thread.
unsafe impl Send for HotkeyManager {}

fn parse(keys: &[String; 4]) -> Result<Bindings, String> {
    let mut out = HashMap::new();
    for (text, action) in keys.iter().zip(ACTIONS) {
        if text.trim().is_empty() {
            continue;
        }
        let key = text
            .trim()
            .parse::<HotKey>()
            .map_err(|_| format!("快捷键格式无效 {text}"))?;
        if !key
            .mods
            .intersects(Modifiers::ALT | Modifiers::CONTROL | Modifiers::SUPER)
            || matches!(
                key.key,
                Code::MediaPlayPause | Code::MediaTrackNext | Code::MediaTrackPrevious
            )
        {
            return Err("请选择含 Ctrl、Alt 或 Super 的非媒体组合键".into());
        }
        if out.insert(key.id(), (key, action)).is_some() {
            return Err("多个操作使用了相同快捷键".into());
        }
    }
    Ok(out)
}

impl HotkeyManager {
    pub fn register_defaults<F>(on_action: F) -> Self
    where
        F: Fn(HotkeyAction) + Send + 'static,
    {
        let manager = GlobalHotKeyManager::new().ok();
        let registered: Arc<Mutex<Bindings>> = Arc::default();
        let reader = registered.clone();
        let _ = thread::Builder::new()
            .name("sonora-hotkeys".into())
            .spawn(move || {
                while let Ok(event) = GlobalHotKeyEvent::receiver().recv() {
                    if event.state != HotKeyState::Pressed {
                        continue;
                    }
                    let action = reader
                        .lock()
                        .ok()
                        .and_then(|m| m.get(&event.id).map(|(_, a)| *a));
                    if let Some(a) = action {
                        on_action(a);
                    }
                }
            });
        let mut this = Self {
            manager,
            registered,
            media_fallback: false,
        };
        if let Err(err) = this.configure(&[
            "Ctrl+Alt+Space".into(),
            String::new(),
            String::new(),
            String::new(),
        ]) {
            tracing::warn!("default shortcut unavailable: {err}");
        }
        this
    }

    pub fn enable_media_fallback(&mut self) {
        let Some(mgr) = self.manager.as_ref() else {
            return;
        };
        self.media_fallback = true;
        let Ok(mut map) = self.registered.lock() else {
            return;
        };
        for (code, action) in [
            (Code::MediaPlayPause, HotkeyAction::PlayPause),
            (Code::MediaTrackNext, HotkeyAction::NextTrack),
            (Code::MediaTrackPrevious, HotkeyAction::PreviousTrack),
        ] {
            let hk = HotKey::new(None, code);
            if mgr.register(hk).is_ok() {
                map.insert(hk.id(), (hk, action));
            }
        }
    }

    pub fn configure(&mut self, keys: &[String; 4]) -> Result<(), String> {
        let mut next = parse(keys)?;
        let mgr = self.manager.as_ref().ok_or("此系统无法注册全局快捷键")?;
        let mut old = self.registered.lock().map_err(|_| "快捷键服务不可用")?;
        if self.media_fallback {
            for (&id, &(hk, action)) in old.iter().filter(|(_, (k, _))| k.mods.is_empty()) {
                next.insert(id, (hk, action));
            }
        }
        let mut added = Vec::new();
        for (&id, &(hk, _)) in &next {
            if old.contains_key(&id) {
                continue;
            }
            if mgr.register(hk).is_err() {
                for k in added {
                    let _ = mgr.unregister(k);
                }
                return Err(format!("快捷键 {hk:?} 已被占用或系统不支持，保留原设置"));
            }
            added.push(hk);
        }
        for (&id, &(hk, _)) in old.iter() {
            if !next.contains_key(&id) {
                let _ = mgr.unregister(hk);
            }
        }
        *old = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn d03_hotkey_collision_and_modifiers() {
        let mut keys = [
            "Ctrl+Alt+Space".into(),
            "Alt+KeyP".into(),
            String::new(),
            String::new(),
        ];
        assert_eq!(parse(&keys).unwrap().len(), 2);
        keys[2] = "Alt+KeyP".into();
        assert!(parse(&keys).is_err());
        keys[2] = "KeyP".into();
        assert!(parse(&keys).is_err());
    }
}
