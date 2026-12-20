use std::fs;

use crate::state::log_path;

const MAX_ENTRIES: usize = 100;

fn timestamp() -> String {
    // Local time via GetLocalTime, no external crate needed.
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
}

/// Append one anomaly line, keeping only the newest 100 entries.
pub fn write(category: &str, message: &str) {
    let path = log_path();
    let mut lines: Vec<String> = fs::read_to_string(&path)
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default();

    lines.push(format!("{} [{}] {}", timestamp(), category, message));
    if lines.len() > MAX_ENTRIES {
        let drop = lines.len() - MAX_ENTRIES;
        lines.drain(0..drop);
    }
    let _ = fs::write(path, lines.join("\r\n"));
}

pub fn drift(item: &str, wanted: &str, actual: &str, result: &str) {
    write("drift", &format!("{item} {wanted} -> {actual} ({result})"));
}

pub fn failure(item: &str, wanted: &str, readback: &str, attempt: u32) {
    write("fail", &format!("{item} wanted={wanted} readback={readback} attempt={attempt}"));
}

