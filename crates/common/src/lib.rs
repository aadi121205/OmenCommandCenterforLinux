//! Types and D-Bus interface shared by the daemon and the GTK app.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BUS_NAME: &str = "com.aadi.hpmanager";
pub const OBJECT_PATH: &str = "/com/aadi/hpmanager";

/// Colour slots in the state file and D-Bus API (keyboard zones, then lightbar).
pub const MAX_ZONES: usize = 8;

pub const LIGHT_MODES: [&str; 8] = [
    "static",
    "breathing",
    "cycle",
    "wave",
    "pulse",
    "chase",
    "comet",
    "twinkle",
];
pub const FAN_MODES: [&str; 3] = ["auto", "max", "custom"];

/// Temperatures (°C) at which the fan curve has a point.
pub const CURVE_TEMPS: [u8; 6] = [40, 50, 60, 70, 80, 90];
/// From this temperature up, a curve may not stop the fans.
pub const NO_FAN_STOP_TEMP: u8 = 50;
pub const MIN_WARM_PCT: u8 = 25;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct State {
    pub mode: String,
    /// `RRGGBB`, one per zone.
    pub colors: Vec<String>,
    /// 1–100.
    pub speed: u8,
    /// 0–100.
    pub brightness: u8,
    /// `ltr` or `rtl`.
    pub direction: String,
    pub power: bool,
    pub fan_mode: String,
    /// Fixed RPM per fan in `custom` mode. Both zero means "follow the curve".
    pub fan_rpm: [u32; 2],
    /// Fan speed in percent at each of [`CURVE_TEMPS`].
    pub fan_curve: Vec<u8>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            mode: "static".into(),
            colors: vec!["FF0000".into(); MAX_ZONES],
            speed: 50,
            brightness: 100,
            direction: "ltr".into(),
            power: true,
            fan_mode: "auto".into(),
            fan_rpm: [0, 0],
            fan_curve: vec![0, 30, 40, 55, 75, 100],
        }
    }
}

impl State {
    /// Brings values loaded from disk back into their valid ranges.
    pub fn sanitize(mut self) -> Self {
        let default = State::default();
        if !LIGHT_MODES.contains(&self.mode.as_str()) {
            self.mode = default.mode;
        }
        let mut colors: Vec<String> = self.colors.iter().filter_map(|c| parse_hex(c)).collect();
        let first = colors.first().cloned().unwrap_or_else(|| "FF0000".into());
        colors.resize(MAX_ZONES, first);
        self.colors = colors;
        self.speed = self.speed.clamp(1, 100);
        self.brightness = self.brightness.min(100);
        if self.direction != "rtl" {
            self.direction = "ltr".into();
        }
        if !FAN_MODES.contains(&self.fan_mode.as_str()) {
            self.fan_mode = default.fan_mode;
        }
        if !valid_curve(&self.fan_curve) {
            self.fan_curve = default.fan_curve;
        }
        self
    }
}

/// Normalises `#rrggbb` / `rrggbb` to `RRGGBB`.
pub fn parse_hex(s: &str) -> Option<String> {
    let s = s.strip_prefix('#').unwrap_or(s);
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_uppercase())
}

pub fn valid_curve(curve: &[u8]) -> bool {
    curve.len() == CURVE_TEMPS.len()
        && curve
            .iter()
            .zip(CURVE_TEMPS)
            .all(|(&pct, temp)| pct <= 100 && (temp < NO_FAN_STOP_TEMP || pct >= MIN_WARM_PCT))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Fan {
    pub current: u32,
    pub max: u32,
    pub target: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FanInfo {
    pub available: bool,
    pub fan_count: u32,
    pub mode: String,
    pub fans: BTreeMap<String, Fan>,
    /// CPU package temperature in °C, if a sensor was found.
    pub temp: Option<f32>,
    /// True while the daemon forces max fans because the CPU is too hot.
    pub thermal_guard: bool,
    /// Keyboard and lightbar zones the lighting backend drives (0 = no RGB).
    pub zones: u32,
}

#[zbus::proxy(
    interface = "com.aadi.hpmanager",
    default_service = "com.aadi.hpmanager",
    default_path = "/com/aadi/hpmanager"
)]
pub trait Manager {
    /// Zone 8 sets every zone.
    fn set_color(&self, zone: i32, hex: &str) -> zbus::Result<String>;
    fn set_mode(&self, mode: &str, speed: i32) -> zbus::Result<String>;
    fn set_global(&self, power: bool, brightness: i32, direction: &str) -> zbus::Result<String>;
    fn get_state(&self) -> zbus::Result<String>;
    fn set_fan_mode(&self, mode: &str) -> zbus::Result<String>;
    fn set_fan_target(&self, fan: i32, rpm: i32) -> zbus::Result<String>;
    /// JSON array of percentages, one per [`CURVE_TEMPS`] entry.
    fn set_fan_curve(&self, curve: &str) -> zbus::Result<String>;
    fn get_fan_info(&self) -> zbus::Result<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_python_state_file_loads() {
        let json = r##"{"mode":"breathing","colors":["#00ffff"],"speed":33,"brightness":100,
            "direction":"ltr","power":true,"win_lock":false,"fan_mode":"auto"}"##;
        let state = serde_json::from_str::<State>(json).unwrap().sanitize();
        assert_eq!(state.colors, vec!["00FFFF"; MAX_ZONES]);
        assert_eq!((state.speed, state.fan_rpm), (33, [0, 0]));
    }

    #[test]
    fn rejects_bad_colors_and_curves() {
        assert_eq!(parse_hex("ff00zz"), None);
        assert_eq!(parse_hex("##ff0000"), None);
        assert!(valid_curve(&State::default().fan_curve));
        assert!(!valid_curve(&[0, 0, 40, 55, 75, 100]), "fan stop at 50°C");
        assert!(!valid_curve(&[0, 30, 40]));
        assert!(!valid_curve(&[0, 30, 40, 55, 75, 101]));
    }
}
