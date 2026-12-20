use std::thread;
use std::time::Duration;

use wmi::{Variant, WMIConnection};

pub const OP_GET: u8 = 0xFA;
pub const OP_SET: u8 = 0xFB;
pub const STATUS_OK: u8 = 0x80;

pub const PERF_QUIET: u8 = 0x02;
pub const PERF_PERFORMANCE: u8 = 0x03;
pub const PERF_FULLSPEED: u8 = 0x04;
pub const PERF_SMART: u8 = 0x09;
pub const PERF_ECO: u8 = 0x0A;

/// Xiaomi MIFS ACPI-WMI transport (root\wmi : MICommonInterface.MiInterface).
pub struct Mifs {
    con: WMIConnection,
    path: String,
}

impl Mifs {
    pub fn new() -> Result<Self, String> {
        let con = WMIConnection::with_namespace_path("ROOT\\WMI").map_err(|e| format!("connect: {e}"))?;
        let mut it = con
            .exec_query("SELECT * FROM MICommonInterface")
            .map_err(|e| format!("query: {e}"))?;
        let obj = it
            .next()
            .ok_or_else(|| "MICommonInterface instance not found".to_string())?
            .map_err(|e| format!("query item: {e}"))?;
        let path = obj.path().map_err(|e| format!("path: {e}"))?;
        Ok(Self { con, path })
    }

    fn call(&self, op: u8, func: u8, arg: u8, arg2: u8) -> Result<Vec<u8>, String> {
        let mut buf = [0u8; 32];
        buf[1] = op;
        buf[3] = func;
        buf[4] = arg;
        buf[6] = arg2;

        let cls = self
            .con
            .get_object("MICommonInterface")
            .map_err(|e| format!("get class: {e}"))?;
        let method = cls
            .get_method("MiInterface")
            .map_err(|e| format!("get method: {e}"))?
            .ok_or_else(|| "method MiInterface missing".to_string())?;
        let in_params = method.spawn_instance().map_err(|e| format!("spawn instance: {e}"))?;

        let arr: Vec<Variant> = buf.iter().map(|b| Variant::UI1(*b)).collect();
        in_params
            .put_property("InData", Variant::Array(arr))
            .map_err(|e| format!("put InData: {e}"))?;

        let out = self
            .con
            .exec_method(&self.path, "MiInterface", Some(&in_params))
            .map_err(|e| format!("exec: {e}"))?
            .ok_or_else(|| "no out params".to_string())?;

        let v = out.get_property("OutData").map_err(|e| format!("get OutData: {e}"))?;
        let mut bytes: Vec<u8> = match v {
            Variant::Array(items) => items
                .iter()
                .map(|x| match x {
                    Variant::UI1(b) => *b,
                    _ => 0,
                })
                .collect(),
            _ => return Err("OutData is not an array".into()),
        };
        if bytes.len() < 8 {
            return Err(format!("OutData too short ({} bytes)", bytes.len()));
        }
        bytes.resize(32, 0);
        Ok(bytes)
    }

    pub fn get_perf(&self) -> Option<u8> {
        self.call(OP_GET, 0x08, 0, 0).ok().filter(|d| d[1] == STATUS_OK).map(|d| d[4])
    }

    pub fn set_perf(&self, mode: u8) -> bool {
        if !matches!(self.call(OP_SET, 0x08, mode, 0), Ok(d) if d[1] == STATUS_OK) {
            return false;
        }
        thread::sleep(Duration::from_millis(150));
        self.get_perf() == Some(mode)
    }

    pub fn get_charge(&self) -> Option<u8> {
        self.call(OP_GET, 0x10, 0x02, 0).ok().filter(|d| d[1] == STATUS_OK).map(|d| d[6])
    }

    pub fn set_charge(&self, code: u8) -> bool {
        if !matches!(self.call(OP_SET, 0x10, 0x02, code), Ok(d) if d[1] == STATUS_OK) {
            return false;
        }
        thread::sleep(Duration::from_millis(150));
        self.get_charge() == Some(code)
    }

    pub fn raw_health(&self) -> Result<Vec<u8>, String> { self.call(OP_GET, 0x10, 0x01, 0) }

    pub fn raw_watts(&self) -> Result<Vec<u8>, String> { self.call(OP_GET, 0x10, 0x06, 0) }

    pub fn battery_health(&self) -> Option<u8> {
        self.call(OP_GET, 0x10, 0x01, 0).ok().filter(|d| d[1] == STATUS_OK).map(|d| d[6])
    }

    pub fn adapter_watts(&self) -> Option<u8> {
        self.call(OP_GET, 0x10, 0x06, 0).ok().filter(|d| d[1] == STATUS_OK).map(|d| d[6])
    }
}

pub fn perf_code(name: &str) -> Option<u8> {
    match name {
        "Quiet" => Some(PERF_QUIET),
        "Performance" => Some(PERF_PERFORMANCE),
        "FullSpeed" => Some(PERF_FULLSPEED),
        "Smart" => Some(PERF_SMART),
        "Eco" => Some(PERF_ECO),
        _ => name.parse::<u8>().ok(),
    }
}

pub fn perf_name(code: u8) -> &'static str {
    match code {
        PERF_QUIET => "Quiet",
        PERF_PERFORMANCE => "Performance",
        PERF_FULLSPEED => "FullSpeed",
        PERF_SMART => "Smart",
        PERF_ECO => "Eco",
        _ => "Unknown",
    }
}

pub fn charge_code(name: &str) -> Option<u8> {
    match name {
        "Percent100" => Some(0x00),
        "Percent90" => Some(0x04),
        "Percent80" => Some(0x01),
        "Percent70" => Some(0x05),
        "Percent60" => Some(0x06),
        "Percent50" => Some(0x07),
        "Percent40" => Some(0x08),
        _ => None,
    }
}

pub fn charge_name(code: u8) -> &'static str {
    match code {
        0x00 => "Percent100",
        0x04 => "Percent90",
        0x01 => "Percent80",
        0x05 => "Percent70",
        0x06 => "Percent60",
        0x07 => "Percent50",
        0x08 => "Percent40",
        _ => "Percent100",
    }
}

pub fn charge_percent(code: u8) -> i32 {
    match code {
        0x00 => 100,
        0x04 => 90,
        0x01 => 80,
        0x05 => 70,
        0x06 => 60,
        0x07 => 50,
        0x08 => 40,
        _ => -1,
    }
}

