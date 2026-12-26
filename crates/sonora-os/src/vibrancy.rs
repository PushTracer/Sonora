use raw_window_handle::HasWindowHandle;
use sonora_shared::SonoraError;
use tracing::{info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VibrancyKind {
    Mica,
    Acrylic,
    NsVisualEffect,
    None,
}

/// Applies native OS translucent window material (Mica/Acrylic on Windows, NSVisualEffectView on macOS).
pub fn apply_window_vibrancy<W: HasWindowHandle>(window: &W) -> Result<VibrancyKind, SonoraError> {
    #[cfg(target_os = "windows")]
    {
        if window_vibrancy::apply_mica(window, Some(true)).is_ok() {
            info!("applied Windows 11 Mica vibrancy");
            return Ok(VibrancyKind::Mica);
        }
        warn!("Mica unavailable, falling back to Acrylic");
        window_vibrancy::apply_acrylic(window, Some((18, 18, 24, 170)))
            .map_err(|e| SonoraError::Internal(format!("failed to apply acrylic: {e}")))?;
        info!("applied Windows Acrylic vibrancy");
        return Ok(VibrancyKind::Acrylic);
    }

    #[cfg(target_os = "macos")]
    {
        use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
        apply_vibrancy(window, NSVisualEffectMaterial::HudWindow, None, Some(16.0))
            .map_err(|e| SonoraError::Internal(format!("failed to apply macOS vibrancy: {e}")))?;
        info!("applied macOS NSVisualEffectView vibrancy");
        return Ok(VibrancyKind::NsVisualEffect);
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = window;
        Ok(VibrancyKind::None)
    }
}
