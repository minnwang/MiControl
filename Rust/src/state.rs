use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

fn data_dir() -> PathBuf {
    let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string());
    PathBuf::from(base).join("MiControl")
}

pub fn state_path() -> PathBuf {
    data_dir().join("state.json")
}

pub fn log_path() -> PathBuf {
    data_dir().join("mi.log")
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct AppState {
    #[serde(rename = "ChargeLevel")]
    pub charge_level: String,
    #[serde(rename = "ChargeProtectEnabled")]
    pub charge_protect: bool,
    #[serde(rename = "PerfMode")]
    pub perf_mode: String,
    #[serde(rename = "AutoFullSpeedOnAc")]
    pub auto_full: bool,
    #[serde(rename = "OnAcMode")]
    pub on_ac: Option<String>,
    #[serde(rename = "OnBatteryMode")]
    pub on_battery: Option<String>,
    #[serde(rename = "AutoStart")]
    pub auto_start: bool,
    #[serde(rename = "PreviousPerfMode")]
    pub previous_perf: u8,
    #[serde(rename = "RefreshMinutes")]
    pub refresh_minutes: u32,
    #[serde(rename = "Token")]
    pub token: String,
    #[serde(rename = "Port")]
    pub port: u16,
    #[serde(rename = "Hotkeys")]
    pub hotkeys: HashMap<String, String>,
    /// Original Energy Saver battery threshold saved while ECO is active (restored afterwards).
    #[serde(rename = "SavedEsThreshold")]
    pub saved_es_threshold: Option<u32>,
}

impl Default for AppState {
    fn default() -> Self {
        let mut hotkeys = HashMap::new();
        hotkeys.insert("33".into(), "mic".into());
        hotkeys.insert("27".into(), "ms:".into());
        hotkeys.insert("1".into(), "winp".into());
        hotkeys.insert("35".into(), "none".into());
        hotkeys.insert("37".into(), "none".into());
        Self {
            charge_level: "Percent80".into(),
            charge_protect: true,
            perf_mode: "Smart".into(),
            auto_full: false,
            on_ac: Some("FullSpeed".into()),
            on_battery: Some("Quiet".into()),
            auto_start: true,
            previous_perf: 9,
            refresh_minutes: 5,
            token: String::new(),
            port: 50123,
            hotkeys,
            saved_es_threshold: None,
        }
    }
}

impl AppState {
    pub fn load() -> Self {
        let path = state_path();
        match fs::read_to_string(&path) {
            Ok(text) => {
                let mut s: AppState = serde_json::from_str(&text).unwrap_or_default();
                // Migrate the old single switch.
                if !text.contains("\"OnAcMode\"") && s.auto_full {
                    s.on_ac = Some("FullSpeed".into());
                    s.on_battery = Some("Quiet".into());
                    s.auto_full = false;
                }
                if s.refresh_minutes < 1 || s.refresh_minutes > 60 {
                    s.refresh_minutes = 5;
                }
                s
            }
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> bool {
        let dir = data_dir();
        if fs::create_dir_all(&dir).is_err() {
            return false;
        }
        match serde_json::to_string_pretty(self) {
            Ok(text) => fs::write(state_path(), text).is_ok(),
            Err(_) => false,
        }
    }
}
