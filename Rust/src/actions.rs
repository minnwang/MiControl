use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::core::PCWSTR;
use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn shell_execute(file: &str, args: &str) {
    let f = wide(file);
    let a = wide(args);
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(f.as_ptr()),
            if args.is_empty() { PCWSTR::null() } else { PCWSTR(a.as_ptr()) },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn send_keys(spec: &str) {
    let mut keys: Vec<u8> = Vec::new();
    for part in spec.split('+') {
        let p = part.trim().trim_start_matches("0x").trim_start_matches("0X");
        if let Ok(v) = u8::from_str_radix(p, 16) {
            keys.push(v);
        }
    }
    if keys.is_empty() {
        return;
    }
    unsafe {
        for k in keys.iter().skip(1) {
            keybd_event(*k, 0, KEYBD_EVENT_FLAGS(0), 0);
        }
        keybd_event(keys[0], 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(keys[0], 0, KEYEVENTF_KEYUP, 0);
        for k in keys.iter().skip(1).rev() {
            keybd_event(*k, 0, KEYEVENTF_KEYUP, 0);
        }
    }
}

pub fn send_winp() {
    send_keys("0x50+0x5B");
}

/// Runs an action string such as "app:C:\\x.exe", "ms:", "keys:0x24+0x11", "res:2880x1800|1920x1200".
pub fn run(action: &str) {
    if action.is_empty() || action == "none" {
        return;
    }
    if let Some(rest) = action.strip_prefix("app:") {
        let raw = rest.trim();
        let (path, args) = match raw.split_once('|') {
            Some((p, a)) => (p.trim().trim_matches('"'), a),
            None => (raw.trim_matches('"'), ""),
        };
        if !path.is_empty() {
            shell_execute(path, args);
        }
        return;
    }
    if let Some(rest) = action.strip_prefix("ms:") {
        let page = rest.trim();
        let uri = if page.is_empty() { "ms-settings:".to_string() } else { format!("ms-settings:{page}") };
        shell_execute(&uri, "");
        return;
    }
    if let Some(rest) = action.strip_prefix("keys:") {
        send_keys(rest);
        return;
    }
    if let Some(rest) = action.strip_prefix("res:") {
        if let Some((w, h, hz)) = crate::resolution::toggle(rest) {
            crate::osd::show(&format!("{w} × {h} · {hz} Hz"));
        }
        return;
    }
    if action == "winp" {
        send_winp();
    }
}
