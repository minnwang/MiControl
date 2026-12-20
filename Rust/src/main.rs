#![windows_subsystem = "windows"]

mod actions;
mod log;
mod mic;
mod mifs;
mod osd;
mod resolution;
mod state;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use mifs::Mifs;
use state::AppState;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, RegisterPowerSettingNotification, SYSTEM_POWER_STATUS};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = 0x8000 + 1;
const WM_TASKBAR_CREATED: u32 = 0x8000 + 2;
const WM_APP_REINIT: u32 = 0x8000 + 3;

const ID_PERF_BASE: u32 = 100;
const ID_CHARGE_BASE: u32 = 200;
const ID_SETTINGS: u32 = 300;
const ID_EXIT: u32 = 301;

const TIMER_RECONCILE: usize = 1;

const PERF_MODES: &[(u8, &str)] = &[
    (mifs::PERF_ECO, "ECO"),
    (mifs::PERF_QUIET, "静音"),
    (mifs::PERF_SMART, "智能"),
    (mifs::PERF_PERFORMANCE, "性能"),
    (mifs::PERF_FULLSPEED, "全速"),
];
const CHARGE_PCTS: &[i32] = &[100, 90, 80, 70, 60, 50, 40];

static mut UI_SCALE: f32 = 1.0;
static mut SETTINGS_HEALTH: String = String::new();
static mut HK_COMBOS: [usize; 5] = [0; 5];
static mut HK_PARAMS: [usize; 5] = [0; 5];
static mut PROMPT_TITLE: String = String::new();
static mut PROMPT_INITIAL: String = String::new();
static mut PROMPT_VALUE: Option<String> = None;

const HOTKEY_CODES: [&str; 5] = ["33", "35", "1", "27", "37"];
const HOTKEY_NAMES: [&str; 5] = ["Fn + F4", "Fn + F7", "Fn + F8", "Fn + F9", "自定义键"];
const HOTKEY_DEFAULT: [&str; 5] = ["mic", "none", "winp", "ms:", "none"];
const HOTKEY_DEFAULT_TEXT: [&str; 5] = ["麦克风静音", "无", "投影 (Win+P)", "Windows 设置", "无"];

fn hotkey_index(action: &str) -> usize {
    if action.starts_with("app:") { 1 } else if action.starts_with("keys:") { 2 } else if action.starts_with("res:") { 3 } else { 0 }
}

fn describe_action(action: &str) -> String {
    if let Some(rest) = action.strip_prefix("app:") {
        let p = rest.split('|').next().unwrap_or("");
        std::path::Path::new(p).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string())
    } else if let Some(rest) = action.strip_prefix("keys:") {
        rest.to_string()
    } else if let Some(rest) = action.strip_prefix("res:") {
        rest.replace('|', "⇄")
    } else { String::new() }
}
static mut SETTINGS_WATTS: String = String::new();
static mut TASKBAR_CREATED_MSG: u32 = 0;


static HOTKEY_QUEUE: std::sync::Mutex<Vec<(String, u8)>> = std::sync::Mutex::new(Vec::new());
const WM_APP_HOTKEY: u32 = 0x8000 + 4;

fn start_hotkey_threads(hwnd: HWND) {
    let hwnd_val = hwnd.0 as usize;
    for cls in ["HID_EVENT20", "HID_EVENT21", "HID_EVENT22", "HID_EVENT23"] {
        std::thread::spawn(move || {
            let hwnd = HWND(hwnd_val as *mut core::ffi::c_void);
            use std::collections::HashMap;
            use wmi::{Variant, WMIConnection};
            let query = format!("SELECT * FROM {cls}");
            loop {
                if let Ok(con) = WMIConnection::with_namespace_path("ROOT\\WMI") {
                    if let Ok(iter) = con.raw_notification::<HashMap<String, Variant>>(&query) {
                        for ev in iter {
                            if let Ok(map) = ev {
                                if let Some(Variant::Array(arr)) = map.get("EventDetail") {
                                    let bytes: Vec<u8> = arr
                                        .iter()
                                        .filter_map(|v| match v {
                                            Variant::UI1(b) => Some(*b),
                                            _ => None,
                                        })
                                        .collect();
                                    if bytes.len() >= 3 {
                                        let code = bytes[1].to_string();
                                        let arg = bytes[2];
                                        if let Ok(mut q) = HOTKEY_QUEUE.lock() {
                                            q.push((code, arg));
                                        }
                                        unsafe {
                                            let _ = PostMessageW(Some(hwnd), WM_APP_HOTKEY, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                }
                            } else {
                                break;
                            }
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        });
    }
}
fn pct_to_code(pct: i32) -> u8 {
    match pct {
        100 => 0x00,
        90 => 0x04,
        80 => 0x01,
        70 => 0x05,
        60 => 0x06,
        50 => 0x07,
        _ => 0x08,
    }
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn icon_path() -> PathBuf {
    let mut p = std::env::current_exe().unwrap_or_default();
    p.pop();
    p.push("app.ico");
    p
}

struct App {
    mifs: Mifs,
    state: AppState,
    hwnd: HWND,
    hicon: HICON,
    taskbar_created: u32,
}

static mut APP: *mut App = std::ptr::null_mut();

fn app_mut() -> Option<&'static mut App> {
    unsafe { if APP.is_null() { None } else { Some(&mut *APP) } }
}

fn app_ref() -> Option<&'static App> {
    unsafe { if APP.is_null() { None } else { Some(&*APP) } }
}

fn ac_online() -> bool {
    unsafe {
        let mut s = SYSTEM_POWER_STATUS::default();
        let _ = GetSystemPowerStatus(&mut s);
        s.ACLineStatus == 1
    }
}

fn battery_percent() -> i32 {
    unsafe {
        let mut s = SYSTEM_POWER_STATUS::default();
        let _ = GetSystemPowerStatus(&mut s);
        if s.BatteryLifePercent <= 100 {
            s.BatteryLifePercent as i32
        } else {
            -1
        }
    }
}

/// Apply the configured per-power-state target to the stored mode.
fn apply_policy(app: &mut App) {
    let ac = ac_online();
    let target = if ac { app.state.on_ac.clone() } else { app.state.on_battery.clone() };
    if let Some(t) = target {
        if app.state.perf_mode != t {
            app.state.perf_mode = t;
            app.state.save();
        }
    }
}

fn apply_settings(app: &App) {
    let charge = mifs::charge_code(&app.state.charge_level).unwrap_or(0x01);
    let perf = mifs::perf_code(&app.state.perf_mode).unwrap_or(0x09);
    sync_windows_power_mode(perf);

    let mut ok = app.mifs.set_charge(charge);
    if !ok {
        std::thread::sleep(std::time::Duration::from_millis(300));
        ok = app.mifs.set_charge(charge);
    }
    if !ok {
        log::failure(
            "charge",
            &app.state.charge_level,
            &format!("{:?}", app.mifs.get_charge()),
            2,
        );
    }

    let mut ok2 = app.mifs.set_perf(perf);
    if !ok2 {
        std::thread::sleep(std::time::Duration::from_millis(300));
        ok2 = app.mifs.set_perf(perf);
    }
    if !ok2 {
        log::failure(
            "perf",
            &app.state.perf_mode,
            &format!("{:?}", app.mifs.get_perf()),
            2,
        );
    }
}

fn reconcile(app: &App) {
    let st = &app.state;
    let actual_perf = app.mifs.get_perf();
    let actual_charge = app.mifs.get_charge();
    let perf_want = mifs::perf_code(&st.perf_mode);
    let charge_want = mifs::charge_code(&st.charge_level);

    let perf_drift = match (actual_perf, perf_want) {
        (Some(a), Some(w)) => a != w,
        _ => false,
    };
    let charge_drift = match (actual_charge, charge_want) {
        (Some(a), Some(w)) => a != w,
        _ => false,
    };
    if !perf_drift && !charge_drift {
        return;
    }
    if perf_drift {
        log::drift(
            "perf",
            &st.perf_mode,
            &mifs::perf_name(actual_perf.unwrap()),
            "re-applying",
        );
    }
    if charge_drift {
        log::drift(
            "charge",
            &st.charge_level,
            &mifs::charge_name(actual_charge.unwrap()),
            "re-applying",
        );
    }
    apply_settings(app);
}

fn tray_tip(app: &App) -> String {
    let pct = battery_percent();
    let perf = mifs::perf_name(mifs::perf_code(&app.state.perf_mode).unwrap_or(0x09));
    format!("MiControl · {pct}% · {perf}")
}

fn add_or_update_icon(app: &App, add: bool) -> bool {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = app.hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = app.hicon;
        let tip: Vec<u16> = tray_tip(app).encode_utf16().take(127).collect();
        for (i, c) in tip.iter().enumerate() {
            nid.szTip[i] = *c;
        }
        Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &nid).as_bool()
    }
}

const TIMER_TRAY_RETRY: usize = 2;

const TIMEOUT_CHOICES: [u32; 6] = [0, 5, 10, 15, 30, 60];
const ID_TIMEOUT_BASE: u32 = 400;

fn timeout_guids(kind: u32) -> (windows::core::GUID, windows::core::GUID) {
    use windows::core::GUID;
    match kind {
        0 => (GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99), GUID::from_u128(0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e)),
        1 => (GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20), GUID::from_u128(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da)),
        _ => (GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20), GUID::from_u128(0x9d7815a6_7ee4_497e_8888_515a05f02364)),
    }
}

fn timeout_minutes(kind: u32, ac: bool) -> Option<u32> {
    unsafe {
        use windows::Win32::System::Power::{PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex};
        let mut scheme_ptr: *mut windows::core::GUID = std::ptr::null_mut();
        let r0 = PowerGetActiveScheme(None, &mut scheme_ptr);
        if r0.0 != 0 || scheme_ptr.is_null() { return None; }
        let scheme = *scheme_ptr;
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(scheme_ptr as *mut core::ffi::c_void)));

        let (sub, set) = timeout_guids(kind);
        let mut v: u32 = 0;
        let r: u32 = if ac {
            PowerReadACValueIndex(None, Some(&scheme), Some(&sub), Some(&set), &mut v).0
        } else {
            PowerReadDCValueIndex(None, Some(&scheme), Some(&sub), Some(&set), &mut v)
        };
        if r == 0 { Some(if v == 0 || v == 0x7fffffff { 0 } else { v / 60 }) } else { None }
    }
}

fn apply_timeout(kind: u32, minutes: u32) {
    let ac = ac_online();
    let (os, ol, oh) = (timeout_minutes(0, ac).unwrap_or(0), timeout_minutes(1, ac).unwrap_or(0), timeout_minutes(2, ac).unwrap_or(0));
    let mut s = os;
    let mut l = ol;
    let mut h = oh;
    let val = |x: u32| if x == 0 { u32::MAX } else { x };
    match kind {
        0 => {
            s = minutes;
            if val(s) > val(l) { l = s; }
            if val(l) > val(h) { h = l; }
        }
        1 => {
            l = minutes;
            if val(l) < val(s) { s = l; }
            if val(l) > val(h) { h = l; }
        }
        _ => {
            h = minutes;
            if val(h) < val(l) { l = h; }
            if val(l) < val(s) { s = l; }
        }
    }
    use std::os::windows::process::CommandExt;
    let apply = |k: u32, m: u32| {
        let (ac_k, dc_k) = match k {
            0 => ("monitor-timeout-ac", "monitor-timeout-dc"),
            1 => ("standby-timeout-ac", "standby-timeout-dc"),
            _ => ("hibernate-timeout-ac", "hibernate-timeout-dc"),
        };
        let key = if ac { ac_k } else { dc_k };
        let _ = std::process::Command::new("powercfg")
            .args(["/change", key, &m.to_string()])
            .creation_flags(0x08000000)
            .status();
    };
    if s != os || kind == 0 { apply(0, s); }
    if l != ol || kind == 1 { apply(1, l); }
    if h != oh || kind == 2 { apply(2, h); }
}
unsafe fn add_timeout_submenu(menu: HMENU, kind: u32) {
    let sub = CreatePopupMenu().unwrap_or_default();
    let cur = timeout_minutes(kind, ac_online());
    for (i, mins) in TIMEOUT_CHOICES.iter().enumerate() {
        let label = if *mins == 0 { "0（从不）".to_string() } else { format!("{mins} 分钟") };
        let w = wide(&label);
        let mut flags = MF_STRING;
        if cur == Some(*mins) { flags |= MF_CHECKED; }
        AppendMenuW(sub, flags, (ID_TIMEOUT_BASE + kind * 10 + i as u32) as usize, PCWSTR(w.as_ptr()));
    }
    let title = wide(match kind { 0 => "亮屏时间", 1 => "睡眠时间", _ => "休眠时间" });
    AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(title.as_ptr()));
}

fn windows_power_mode_guid(perf: u8) -> &'static str {
    match perf {
        0x04 | 0x03 => "ded574b5-45a0-4f42-8737-46345c09c238",
        0x02 | 0x0A => "961cc777-2547-4f9d-8174-7d86181b8a7a",
        _ => "00000000-0000-0000-0000-000000000000",
    }
}

#[link(name = "powrprof")]
extern "system" {
    fn PowerSetActiveOverlayScheme(overlay: *const windows::core::GUID) -> u32;
}

static mut LAST_WIN_SYNC: i32 = -1;

fn sync_windows_power_mode(perf: u8) {
    unsafe {
        if LAST_WIN_SYNC == perf as i32 { return; }
        LAST_WIN_SYNC = perf as i32;
    }
    set_windows_power_mode(perf);
}

fn es_guids() -> (windows::core::GUID, windows::core::GUID) {
    use windows::core::GUID;
    (GUID::from_u128(0xde830923_a562_41af_a086_e3a2c6bad2da), GUID::from_u128(0xe69653ca_cf7f_4f05_aa73_cb833fa90ad4))
}

fn get_dc_es_threshold() -> Option<u32> {
    unsafe {
        use windows::Win32::System::Power::{PowerGetActiveScheme, PowerReadDCValueIndex};
        let mut p: *mut windows::core::GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut p).0 != 0 || p.is_null() { return None; }
        let scheme = *p;
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(p as *mut core::ffi::c_void)));
        let (sub, set) = es_guids();
        let mut v: u32 = 0;
        let r = PowerReadDCValueIndex(None, Some(&scheme), Some(&sub), Some(&set), &mut v);
        if r == 0 { Some(v) } else { None }
    }
}

fn set_dc_es_threshold(v: u32) {
    unsafe {
        use windows::Win32::System::Power::{PowerGetActiveScheme, PowerSetActiveScheme, PowerWriteDCValueIndex};
        let mut p: *mut windows::core::GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut p).0 != 0 || p.is_null() { return; }
        let scheme = *p;
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(p as *mut core::ffi::c_void)));
        let (sub, set) = es_guids();
        let _ = PowerWriteDCValueIndex(None, &scheme, Some(&sub), Some(&set), v);
        let _ = PowerSetActiveScheme(None, Some(&scheme));
    }
}

fn set_windows_power_mode(perf: u8) {
    use windows::core::GUID;
    let guid = match perf {
        0x04 | 0x03 => GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238),
        0x02 | 0x0A => GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a),
        _ => GUID::from_u128(0),
    };
    unsafe {
        let _ = PowerSetActiveOverlayScheme(&guid);
    }
    if perf == 0x0A {
        if let Some(app) = app_mut() {
            if app.state.saved_es_threshold.is_none() {
                if let Some(cur) = get_dc_es_threshold() {
                    app.state.saved_es_threshold = Some(cur);
                    app.state.save();
                }
            }
        }
        set_dc_es_threshold(100); // 100 = "使用电池" (on battery)
    } else if let Some(app) = app_mut() {
        if let Some(prev) = app.state.saved_es_threshold {
            set_dc_es_threshold(prev);
            app.state.saved_es_threshold = None;
            app.state.save();
        }
    }
}
fn show_menu(app: &mut App) {
    unsafe {
        let menu = CreatePopupMenu().unwrap_or_default();
        let perf_menu = CreatePopupMenu().unwrap_or_default();
        let charge_menu = CreatePopupMenu().unwrap_or_default();

        let pct = battery_percent();
        let ac = ac_online();
        let watts = app.mifs.adapter_watts().unwrap_or(0);
        let perf_code_now = mifs::perf_code(&app.state.perf_mode).unwrap_or(0);
        let perf_name = perf_label(app);
        let charge_pct = mifs::charge_percent(mifs::charge_code(&app.state.charge_level).unwrap_or(1));

        let power = if ac {
            format!("{} W 已接电源", watts)
        } else {
            "电池供电".to_string()
        };
        let line1 = format!("电量：{}%  ·  {}", pct, power);
        let line2 = format!("运行：{}  ·  充电上限：{}%", perf_name, charge_pct);

        let l1 = wide(&line1);
        let l2 = wide(&line2);
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(l1.as_ptr()));
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(l2.as_ptr()));
        AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        for (i, (code, label)) in PERF_MODES.iter().enumerate() {
            let mut flags = MF_STRING;
            if *code == perf_code_now {
                flags |= MF_CHECKED;
            }
            if *code == mifs::PERF_FULLSPEED && !ac {
                flags |= MF_GRAYED;
            }
            if *code == mifs::PERF_ECO && ac {
                flags |= MF_GRAYED;
            }
            let w = wide(label);
            AppendMenuW(perf_menu, flags, (ID_PERF_BASE + 1 + i as u32) as usize, PCWSTR(w.as_ptr()));
        }
        let perf_root = wide("运行模式");
        AppendMenuW(menu, MF_POPUP, perf_menu.0 as usize, PCWSTR(perf_root.as_ptr()));

        for (i, pctv) in CHARGE_PCTS.iter().enumerate() {
            let mut flags = MF_STRING;
            if *pctv == charge_pct {
                flags |= MF_CHECKED;
            }
            let w = wide(&format!("{}%", pctv));
            AppendMenuW(charge_menu, flags, (ID_CHARGE_BASE + 1 + i as u32) as usize, PCWSTR(w.as_ptr()));
        }
        let charge_root = wide("充电上限");
        AppendMenuW(menu, MF_POPUP, charge_menu.0 as usize, PCWSTR(charge_root.as_ptr()));

        AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add_timeout_submenu(menu, 0);
        add_timeout_submenu(menu, 1);
        add_timeout_submenu(menu, 2);
        AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let set_w = wide("设置…");
        AppendMenuW(menu, MF_STRING, ID_SETTINGS as usize, PCWSTR(set_w.as_ptr()));
        AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let exit_w = wide("退出");
        AppendMenuW(menu, MF_STRING, ID_EXIT as usize, PCWSTR(exit_w.as_ptr()));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(app.hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD, pt.x, pt.y, None, app.hwnd, None);
        let cmd_id = cmd.0 as u32;
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(app.hwnd), WM_NULL, WPARAM(0), LPARAM(0));

        if cmd_id == 0 {
            return;
        }
        if cmd_id == ID_EXIT {
            let _ = Shell_NotifyIconW(NIM_DELETE, &notification_data_for(app.hwnd, app.hicon));
            PostQuitMessage(0);
            return;
        }
        if cmd_id == ID_SETTINGS {
            show_settings(app);
            return;
        }
        if (ID_PERF_BASE + 1..ID_PERF_BASE + 1 + PERF_MODES.len() as u32).contains(&cmd_id) {
            let idx = (cmd_id - ID_PERF_BASE - 1) as usize;
            let (code, _) = PERF_MODES[idx];
            app.state.perf_mode = mifs::perf_name(code).to_string();
            app.state.save();
            let _ = app.mifs.set_perf(code);
            sync_windows_power_mode(code);
            add_or_update_icon(app, false);
            return;
        }
        if (ID_CHARGE_BASE + 1..ID_CHARGE_BASE + 1 + CHARGE_PCTS.len() as u32).contains(&cmd_id) {
            let idx = (cmd_id - ID_CHARGE_BASE - 1) as usize;
            let pct = CHARGE_PCTS[idx];
            let code = pct_to_code(pct);
            app.state.charge_level = mifs::charge_name(code).to_string();
            app.state.save();
            let _ = app.mifs.set_charge(code);
            return;
        }        if (ID_TIMEOUT_BASE..ID_TIMEOUT_BASE + 30).contains(&cmd_id) {
            let off = cmd_id - ID_TIMEOUT_BASE;
            let kind = off / 10;
            let idx = (off % 10) as usize;
            if kind <= 2 && idx < TIMEOUT_CHOICES.len() {
                apply_timeout(kind, TIMEOUT_CHOICES[idx]);
            }
            return;
        }
    }
}

fn perf_label(app: &App) -> String {
    let code = mifs::perf_code(&app.state.perf_mode).unwrap_or(0);
    let label = PERF_MODES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, l)| l.to_string())
        .unwrap_or_else(|| mifs::perf_name(code).to_string());
    label
}

unsafe fn notification_data_for(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon;
    nid
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                if let Some(app) = app_mut() {
                    show_menu(app);
                }
            }
            LRESULT(0)
        }
        _ if msg == unsafe { TASKBAR_CREATED_MSG } && msg != 0 => {
            if let Some(app) = app_ref() {
                if !add_or_update_icon(app, true) {
                    unsafe { SetTimer(Some(app.hwnd), TIMER_TRAY_RETRY, 2000, None); }
                }
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let wp = wparam.0 as u32;
            // PBT_APMRESUMEAUTOMATIC = 0x0012, PBT_APMRESUMESUSPEND = 0x0007,
            // PBT_POWERSETTINGCHANGE = 0x8013
            if wp == 0x0012 || wp == 0x0007 {
                if let Some(app) = app_mut() {
                    apply_settings(app);
                }
            } else if wp == 0x8013 {
                if let Some(app) = app_mut() {
                    apply_policy(app);
                    apply_settings(app);
                }
            }
            LRESULT(1)
        }
        WM_APP_HOTKEY => {
            let items: Vec<(String, u8)> = match HOTKEY_QUEUE.lock() {
                Ok(mut q) => q.drain(..).collect(),
                Err(_) => Vec::new(),
            };
            if let Some(app) = app_mut() {
                for (code, arg) in items {
                    let action = app.state.hotkeys.get(&code).cloned().unwrap_or_default();
                    if action.is_empty() || action == "none" {
                        continue;
                    }
                    if action == "mic" {
                        let _ = mic::set_mute(arg == 0);
                    } else if action == "settings" {
                        show_settings(app);
                    } else if action == "winp" {
                        actions::send_winp();
                    } else {
                        actions::run(&action);
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_RECONCILE {
                if let Some(app) = app_ref() {
                    reconcile(app);
                    add_or_update_icon(app, false);
                }
            } else if wparam.0 == TIMER_TRAY_RETRY {
                if let Some(app) = app_ref() {
                    if add_or_update_icon(app, true) {
                        unsafe { let _ = KillTimer(Some(app.hwnd), TIMER_TRAY_RETRY); }
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0); }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn main() {
    unsafe {
        // The UI message loop makes this thread an STA; initialize COM as STA up front
        // so every WMI call later runs in the same apartment.
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }

    // Single instance: if the mutex already exists, another copy is running.
    unsafe {
        let mutex = windows::Win32::System::Threading::CreateMutexW(None, false, w!("Global\\MiControlRust"));
        if mutex.is_ok() && windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
            return;
        }
    }
    let st = AppState::load();
    let mifs = match Mifs::new() {
        Ok(m) => m,
        Err(e) => {
            let p = std::env::temp_dir().join("micontrol-rust-error.txt");
            let _ = std::fs::write(p, format!("MIFS init failed: {e}"));
            return;
        }
    };

    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("MiControlRustTray");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("MiControl"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(_) => return,
        };

        let icon_file = wide(&icon_path().to_string_lossy());
        let hicon = LoadImageW(
            None,
            PCWSTR(icon_file.as_ptr()),
            IMAGE_ICON,
            0,
            0,
            LR_LOADFROMFILE,
        )
        .map(|h| HICON(h.0))
        .unwrap_or_default();

        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        TASKBAR_CREATED_MSG = taskbar_created;
        start_hotkey_threads(hwnd);
        let mut app = App {
            mifs,
            state: st,
            hwnd,
            hicon,
            taskbar_created,
        };

        LAST_WIN_SYNC = mifs::perf_code(&app.state.perf_mode).unwrap_or(0x09) as i32;
        apply_policy(&mut app);
        apply_settings(&app);

        if !add_or_update_icon(&app, true) {
            SetTimer(Some(hwnd), TIMER_TRAY_RETRY, 2000, None);
        }

        let guid = windows::core::GUID::from_u128(0x5D3E9A59_E9D5_4B00_A6BD_FF34FF516548);
        let _ = RegisterPowerSettingNotification(hwnd.into(), &guid, REGISTER_NOTIFICATION_FLAGS(0));

        let interval_ms = app.state.refresh_minutes.max(1).min(60) * 60_000;
        SetTimer(Some(hwnd), TIMER_RECONCILE, interval_ms, None);

        APP = Box::leak(Box::new(app));

        let mut msg = MSG::default();
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}





// ---------------- settings window ----------------

const IDC_DC_COMBO: u16 = 1001;
const IDC_AC_COMBO: u16 = 1002;
const IDC_REFRESH: u16 = 1003;
const IDC_CLOSE: u16 = 1004;

const SETTING_OPTIONS: &[(u8, &str)] = &[
    (0, "不切换"),
    (mifs::PERF_ECO, "ECO"),
    (mifs::PERF_QUIET, "静音"),
    (mifs::PERF_SMART, "智能"),
    (mifs::PERF_PERFORMANCE, "性能"),
    (mifs::PERF_FULLSPEED, "全速"),
];

const SETTING_OPTIONS_AC: &[(u8, &str)] = &[
    (0, "不切换"),
    (mifs::PERF_QUIET, "静音"),
    (mifs::PERF_SMART, "智能"),
    (mifs::PERF_PERFORMANCE, "性能"),
    (mifs::PERF_FULLSPEED, "全速"),
];

fn setting_target(state_str: &Option<String>) -> u8 {
    match state_str {
        Some(s) => mifs::perf_code(s).unwrap_or(0),
        None => 0,
    }
}

unsafe fn add_combo_items(combo: HWND, options: &[(u8, &str)]) {
    for (_, label) in options {
        let w = wide(label);
        SendMessageW(combo, 0x0143, Some(WPARAM(0)), Some(LPARAM(w.as_ptr() as isize)));
    }
}

unsafe fn make_ctrl(parent: HWND, class: PCWSTR, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: u16) -> HWND {
    let t = wide(text);
    let s = UI_SCALE;
    let (x, y, w, h) = ((x as f32 * s) as i32, (y as f32 * s) as i32, (w as f32 * s) as i32, (h as f32 * s) as i32);
    CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        PCWSTR(t.as_ptr()),
        WINDOW_STYLE(style),
        x, y, w, h,
        Some(parent),
        Some(HMENU(id as usize as *mut core::ffi::c_void)),
        None,
        None,
    ).unwrap_or_default()
}

unsafe fn read_refresh(hwnd: HWND) -> u32 {
    let edit = GetDlgItem(Some(hwnd), IDC_REFRESH as i32).unwrap_or_default();
    let mut buf = [0u16; 16];
    let n = GetWindowTextW(edit, &mut buf);
    let s = String::from_utf16_lossy(&buf[..n as usize]);
    match s.trim().parse::<u32>() {
        Ok(v) => v.clamp(1, 60),
        Err(_) => 5,
    }
}

unsafe fn make_ui_font(dpi: u32) -> windows::Win32::Graphics::Gdi::HFONT {
    let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
    ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
    let ok = SystemParametersInfoW(
        SPI_GETNONCLIENTMETRICS,
        ncm.cbSize,
        Some(&mut ncm as *mut _ as *mut core::ffi::c_void),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    ).is_ok();
    if !ok {
        return windows::Win32::Graphics::Gdi::HFONT(windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::DEFAULT_GUI_FONT).0);
    }
    let mut lf = ncm.lfMessageFont;
    lf.lfHeight = -((9 * dpi as i32) / 72);
    lf.lfWeight = 400;
    windows::Win32::Graphics::Gdi::CreateFontIndirectW(&lf)
}

unsafe fn build_settings(hwnd: HWND) {    let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
    let dpi = if dpi == 0 { 96 } else { dpi };
    UI_SCALE = dpi as f32 / 96.0;

    let font = make_ui_font(dpi);
    let set_font = |c: HWND| { SendMessageW(c, 0x0030, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))); };

    let title = make_ctrl(hwnd, w!("STATIC"), "电池与性能", 0x50000000, 16, 12, 300, 24, 0);
    set_font(title);

    let app = match app_ref() { Some(a) => a, None => return };
    let pct = battery_percent();
    let perf = perf_label(app);
    let chpct = mifs::charge_percent(mifs::charge_code(&app.state.charge_level).unwrap_or(1));
    let health = SETTINGS_HEALTH.clone();
    let watts = SETTINGS_WATTS.clone();
    let ac = ac_online();

    let lines = [
        format!("电量：{pct}%   {}", if ac { "已接电源" } else { "电池供电" }),
        format!("运行模式：{perf}"),
        format!("充电上限：{chpct}%"),
        format!("电池健康：{health}%   适配器：{watts}"),
    ];
    let mut y = 44;
    for l in lines.iter() {
        let c = make_ctrl(hwnd, w!("STATIC"), l, 0x50000000, 18, y, 400, 22, 0);
        set_font(c);
        y += 24;
    }

    y += 10;
    let dc_label = make_ctrl(hwnd, w!("STATIC"), "拔电时切换", 0x50000000, 18, y + 10, 100, 22, 0);
    set_font(dc_label);
    let dc_combo = make_ctrl(hwnd, w!("COMBOBOX"), "", 0x50000000 | 0x00200000 | 0x0003, 96, y + 6, 80, 200, IDC_DC_COMBO);
    set_font(dc_combo);
    add_combo_items(dc_combo, SETTING_OPTIONS);
    let dc_suffix = make_ctrl(hwnd, w!("STATIC"), "模式", 0x50000000, 184, y + 10, 50, 22, 0);
    set_font(dc_suffix);
    let dc_idx = SETTING_OPTIONS.iter().position(|(c, _)| *c == setting_target(&app.state.on_battery)).unwrap_or(0);
    SendMessageW(dc_combo, 0x014E, Some(WPARAM(dc_idx)), Some(LPARAM(0)));

    y += 24;
    let ac_label = make_ctrl(hwnd, w!("STATIC"), "插电时切换", 0x50000000, 18, y + 10, 100, 22, 0);
    set_font(ac_label);
    let ac_combo = make_ctrl(hwnd, w!("COMBOBOX"), "", 0x50000000 | 0x00200000 | 0x0003, 96, y + 6, 80, 200, IDC_AC_COMBO);
    set_font(ac_combo);
    add_combo_items(ac_combo, SETTING_OPTIONS_AC);
    let ac_suffix = make_ctrl(hwnd, w!("STATIC"), "模式", 0x50000000, 184, y + 10, 50, 22, 0);
    set_font(ac_suffix);
    let ac_idx = SETTING_OPTIONS_AC.iter().position(|(c, _)| *c == setting_target(&app.state.on_ac)).unwrap_or(0);
    SendMessageW(ac_combo, 0x014E, Some(WPARAM(ac_idx)), Some(LPARAM(0)));

    y += 24;
    let rf_label = make_ctrl(hwnd, w!("STATIC"), "电量刷新间隔", 0x50000000, 18, y + 10, 100, 22, 0);
    set_font(rf_label);
    let hfont = SendMessageW(dc_combo, 0x0031, Some(WPARAM(0)), Some(LPARAM(0)));
    let hdc = windows::Win32::Graphics::Gdi::GetDC(None);
    let old_font = windows::Win32::Graphics::Gdi::SelectObject(hdc, windows::Win32::Graphics::Gdi::HGDIOBJ(hfont.0 as *mut core::ffi::c_void));
    let mut tm: windows::Win32::Graphics::Gdi::TEXTMETRICW = std::mem::zeroed();
    let _ = windows::Win32::Graphics::Gdi::GetTextMetricsW(hdc, &mut tm);
    windows::Win32::Graphics::Gdi::SelectObject(hdc, old_font);
    let _ = windows::Win32::Graphics::Gdi::ReleaseDC(None, hdc);
    let text_h_px = tm.tmHeight.max(10);
    let edit_h = ((text_h_px as f32 + 4.0) / UI_SCALE).ceil() as i32;
    let edit = make_ctrl(hwnd, w!("EDIT"), &app.state.refresh_minutes.to_string(), 0x50000000 | 0x00800000 | 0x0001, 96, y + 6, 40, edit_h, IDC_REFRESH);
    set_font(edit);
    let rf_suffix = make_ctrl(hwnd, w!("STATIC"), "分钟", 0x50000000, 144, y + 10, 50, 22, 0);
    set_font(rf_suffix);

    let hk_title = make_ctrl(hwnd, w!("STATIC"), "快捷键", 0x50000000, 16, 232, 200, 24, 0);
    set_font(hk_title);

    for i in 0..5usize {
        let top = 262 + i as i32 * 24;
        let name = make_ctrl(hwnd, w!("STATIC"), HOTKEY_NAMES[i], 0x50000000, 18, top, 104, 26, 0);
        set_font(name);
        let combo = make_ctrl(hwnd, w!("COMBOBOX"), "", 0x50000000 | 0x00200000 | 0x0003, 96, top, 170, 220, (2000 + i) as u16);
        set_font(combo);
        let items = [
            format!("默认：{}", HOTKEY_DEFAULT_TEXT[i]),
            "启动程序…".to_string(),
            "模拟按键…".to_string(),
            "切换分辨率…".to_string(),
        ];
        for item in items.iter() {
            let w = wide(item);
            SendMessageW(combo, 0x0143, Some(WPARAM(0)), Some(LPARAM(w.as_ptr() as isize)));
        }
        let action = app.state.hotkeys.get(HOTKEY_CODES[i]).cloned().unwrap_or_else(|| HOTKEY_DEFAULT[i].to_string());
        SendMessageW(combo, 0x014E, Some(WPARAM(hotkey_index(&action))), Some(LPARAM(0)));
        let param = make_ctrl(hwnd, w!("STATIC"), &describe_action(&action), 0x50000000, 278, top, 270, 26, 0);
        set_font(param);
        HK_COMBOS[i] = combo.0 as usize;
        HK_PARAMS[i] = param.0 as usize;
    }

    let close = make_ctrl(hwnd, w!("BUTTON"), "关闭", 0x50000000 | 0x00010000, 344, 400, 80, 30, IDC_CLOSE);
    set_font(close);
}

unsafe fn save_from_controls(hwnd: HWND) {
    if let Some(app) = app_mut() {
        let dc = GetDlgItem(Some(hwnd), IDC_DC_COMBO as i32).unwrap_or_default();
        let ac = GetDlgItem(Some(hwnd), IDC_AC_COMBO as i32).unwrap_or_default();
        let dc_idx = SendMessageW(dc, 0x0147, Some(WPARAM(0)), Some(LPARAM(0))).0 as usize;
        let ac_idx = SendMessageW(ac, 0x0147, Some(WPARAM(0)), Some(LPARAM(0))).0 as usize;
        if let Some((c, _)) = SETTING_OPTIONS.get(dc_idx) {
            app.state.on_battery = if *c == 0 { None } else { Some(mifs::perf_name(*c).to_string()) };
        }
        if let Some((c, _)) = SETTING_OPTIONS_AC.get(ac_idx) {
            app.state.on_ac = if *c == 0 { None } else { Some(mifs::perf_name(*c).to_string()) };
        }
        app.state.refresh_minutes = read_refresh(hwnd);
        app.state.save();
        let _ = SetTimer(Some(app.hwnd), TIMER_RECONCILE, app.state.refresh_minutes * 60_000, None);
    }
}

extern "system" fn settings_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => { build_settings(hwnd); LRESULT(0) }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u16;
                if id == IDC_CLOSE && code == 0 {
                    save_from_controls(hwnd);
                    let _ = DestroyWindow(hwnd);
                } else if (2000..2005).contains(&id) && code == 1 {
                    handle_hotkey_change((id - 2000) as usize);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                save_from_controls(hwnd);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => { PostQuitMessage(0); LRESULT(0) }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn show_settings(_app: &mut App) {
    unsafe {
        {
            let (h, w) = match app_ref() {
                Some(a) => {
                    let hr = a.mifs.raw_health();
                    let wr = a.mifs.raw_watts();
                    let hs = match &hr { Ok(d) if d[1] == 128 => d[6].to_string(), _ => "—".to_string() };
                    let ws = match &wr { Ok(d) if d[1] == 128 => format!("{} W", d[6]), _ => "—".to_string() };
                    (hs, ws)
                }
                None => ("—".to_string(), "—".to_string()),
            };
            SETTINGS_HEALTH = h;
            SETTINGS_WATTS = w;
        }
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("MiControlSettingsRust");

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(settings_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(16 as *mut core::ffi::c_void),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("MiControl 设置"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            300, 200, { let s = windows::Win32::UI::HiDpi::GetDpiForSystem() as f32 / 96.0; let mut rc = RECT { left: 0, top: 0, right: (440.0 * s) as i32, bottom: (450.0 * s) as i32 }; let st = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE; let _ = AdjustWindowRectEx(&mut rc, st, false, WINDOW_EX_STYLE(0)); rc.right - rc.left }, { let s = windows::Win32::UI::HiDpi::GetDpiForSystem() as f32 / 96.0; let mut rc = RECT { left: 0, top: 0, right: (440.0 * s) as i32, bottom: (450.0 * s) as i32 }; let st = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE; let _ = AdjustWindowRectEx(&mut rc, st, false, WINDOW_EX_STYLE(0)); rc.bottom - rc.top },
            None, None, Some(hinstance.into()), None,
        ) { Ok(h) => h, Err(_) => return };

        ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
    }
}













// ---------------- hotkey editing + prompt dialog ----------------

unsafe fn handle_hotkey_change(i: usize) {
    if let Some(app) = app_mut() {
        let combo = HWND(HK_COMBOS[i] as *mut core::ffi::c_void);
        let idx = SendMessageW(combo, 0x0147, Some(WPARAM(0)), Some(LPARAM(0))).0 as usize;
        let code = HOTKEY_CODES[i];
        let current = app.state.hotkeys.get(code).cloned().unwrap_or_else(|| HOTKEY_DEFAULT[i].to_string());
        let new_action: Option<String> = match idx {
            0 => Some(HOTKEY_DEFAULT[i].to_string()),
            1 => {
                let init = current.strip_prefix("app:").unwrap_or("");
                prompt("程序路径（可加 |参数）", init).map(|p| format!("app:{p}"))
            }
            2 => prompt("模拟按键：VK 十六进制，主键在前用 + 连接（如 0x24 或 0x50+0x5B）", "").map(|p| format!("keys:{p}")),
            3 => prompt("切换分辨率：两个分辨率用 | 分隔（如 2880x1800|1920x1200）", "").map(|p| format!("res:{p}")),
            _ => None,
        };
        match new_action {
            Some(a) if !a.ends_with(':') => {
                app.state.hotkeys.insert(code.to_string(), a.clone());
                app.state.save();
                let p = HK_PARAMS[i];
                let txt = wide(&describe_action(&a));
                SetWindowTextW(HWND(p as *mut core::ffi::c_void), PCWSTR(txt.as_ptr()));
            }
            _ => {
                SendMessageW(combo, 0x014E, Some(WPARAM(hotkey_index(&current))), Some(LPARAM(0)));
            }
        }
    }
}

extern "system" fn prompt_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
                let dpi = if dpi == 0 { 96 } else { dpi };
                UI_SCALE = dpi as f32 / 96.0;
                let font = make_ui_font(dpi);
                let set_font = |c: HWND| { SendMessageW(c, 0x0030, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))); };
                let label = make_ctrl(hwnd, w!("STATIC"), &PROMPT_TITLE, 0x50000000, 14, 12, 430, 24, 0);
                set_font(label);
                let edit = make_ctrl(hwnd, w!("EDIT"), &PROMPT_INITIAL, 0x50000000 | 0x00800000 | 0x0001 | 0x00000080, 14, 42, 430, 26, 10);
                set_font(edit);
                let ok = make_ctrl(hwnd, w!("BUTTON"), "确定", 0x50000000 | 0x00010000, 270, 84, 80, 30, 1);
                set_font(ok);
                let cancel = make_ctrl(hwnd, w!("BUTTON"), "取消", 0x50000000 | 0x00010000, 362, 84, 80, 30, 2);
                set_font(cancel);
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as u16;
                if id == 1 {
                    let edit = GetDlgItem(Some(hwnd), 10).unwrap_or_default();
                    let mut buf = [0u16; 1024];
                    let n = GetWindowTextW(edit, &mut buf);
                    PROMPT_VALUE = Some(String::from_utf16_lossy(&buf[..n as usize]));
                    let _ = DestroyWindow(hwnd);
                } else if id == 2 {
                    PROMPT_VALUE = None;
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_CLOSE => { PROMPT_VALUE = None; let _ = DestroyWindow(hwnd); LRESULT(0) }
            WM_DESTROY => { PostQuitMessage(0); LRESULT(0) }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe fn prompt(title: &str, initial: &str) -> Option<String> {
    PROMPT_TITLE = title.to_string();
    PROMPT_INITIAL = initial.to_string();
    PROMPT_VALUE = None;
    let hinstance = GetModuleHandleW(None).unwrap_or_default();
    let cls = w!("MiControlPromptRust");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(prompt_wndproc),
        hInstance: hinstance.into(),
        lpszClassName: cls,
        hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(16 as *mut core::ffi::c_void),
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let s = windows::Win32::UI::HiDpi::GetDpiForSystem() as f32 / 96.0;
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0), cls, w!("MiControl"),
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
        300, 200, (470.0 * s) as i32, (150.0 * s) as i32,
        None, None, Some(hinstance.into()), None,
    ).ok()?;
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    PROMPT_VALUE.clone()
}






























