use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplaySettingsW, DEVMODEW, CDS_UPDATEREGISTRY, DISP_CHANGE_SUCCESSFUL,
    ENUM_CURRENT_SETTINGS,
};

pub fn current_mode() -> (u32, u32, u32) {
    unsafe {
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
            return (dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency);
        }
    }
    (0, 0, 0)
}

pub fn apply(width: u32, height: u32) -> bool {
    unsafe {
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if !EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
            return false;
        }
        dm.dmPelsWidth = width;
        dm.dmPelsHeight = height;
        dm.dmFields = windows::Win32::Graphics::Gdi::DM_PELSWIDTH | windows::Win32::Graphics::Gdi::DM_PELSHEIGHT;
        ChangeDisplaySettingsExW(None, Some(&dm), None, CDS_UPDATEREGISTRY, None) == DISP_CHANGE_SUCCESSFUL
    }
}

/// Spec: "2880x1800|1920x1200". Switches to the first target that differs from the current mode.
pub fn toggle(spec: &str) -> Option<(u32, u32, u32)> {
    let mut targets: Vec<(u32, u32)> = Vec::new();
    for part in spec.split('|') {
        let p = part.trim().to_lowercase();
        let mut it = p.split('x');
        if let (Some(w), Some(h)) = (it.next(), it.next()) {
            if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) {
                targets.push((w, h));
            }
        }
    }
    if targets.is_empty() {
        return None;
    }

    let (cw, ch, _) = current_mode();
    let next = targets.iter().find(|(w, h)| *w != cw || *h != ch).copied().unwrap_or(targets[0]);
    if apply(next.0, next.1) {
        let m = current_mode();
        Some(m)
    } else {
        None
    }
}

