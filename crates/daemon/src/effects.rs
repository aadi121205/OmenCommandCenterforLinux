//! Lighting animations: a frame is a pure function of the state and the time
//! (twinkle also keeps per-zone sparkle state).

use crate::rgb::Rgb;
use hp_manager_common::{State, MAX_ZONES};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::time::Duration;

/// How long to wait before the next frame, or `None` if the picture is static.
pub fn frame_time(mode: &str) -> Option<Duration> {
    match mode {
        "static" => None,
        "wave" | "chase" | "comet" => Some(Duration::from_millis(150)),
        _ => Some(Duration::from_millis(120)),
    }
}

#[derive(Clone, Copy, Default)]
struct Sparkle {
    start: f64,
    duration: f64,
    next: f64,
    color: [f64; 3],
}

pub struct Effects {
    sparkles: [Sparkle; MAX_ZONES],
    seed: u64,
}

impl Effects {
    pub fn new(seed: u64) -> Self {
        Self {
            sparkles: [Sparkle::default(); MAX_ZONES],
            // Spread small seeds (a PID) over all the bits.
            seed: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
        }
    }

    /// xorshift64, in 0..1. Good enough for sparkles.
    fn random(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Colours for `zones` zones at time `t` (seconds).
    pub fn frame(&mut self, state: &State, zones: usize, t: f64) -> Vec<Rgb> {
        let zones = zones.min(MAX_ZONES);
        let bri = f64::from(state.brightness) / 100.0;
        let spd = f64::from(state.speed);
        let rtl = state.direction == "rtl";
        let colors: Vec<[f64; 3]> = state.colors.iter().map(|c| hex_to_rgb(c)).collect();
        let color = |i: usize| colors.get(i).copied().unwrap_or([255.0, 0.0, 0.0]);
        let scaled = |c: [f64; 3], f: f64| c.map(|v| (v * f).clamp(0.0, 255.0) as u8);
        let position = |i: usize| if rtl { zones - 1 - i } else { i };
        let breathe =
            |period: f64, offset: f64| 0.1 + 0.9 * ((TAU * t / period + offset).sin() + 1.0) / 2.0;

        (0..zones)
            .map(|i| match state.mode.as_str() {
                "breathing" => scaled(color(0), breathe(8.0 - spd * 0.06, 0.0) * bri),
                "cycle" => scaled(hue((t * spd * 0.003).fract()), bri),
                "wave" => {
                    let step = (0.42 - spd * 0.0036).max(0.06);
                    let shift = t / step;
                    let idx = (position(i) + shift as usize) % 4;
                    let (a, b) = (color(idx), color((idx + 1) % 4));
                    let f = shift.fract();
                    scaled([0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * f), bri)
                }
                "pulse" => {
                    let period = (7.0 - spd * 0.05).max(1.0);
                    let pos = position(i);
                    let offset = (pos % 4) as f64 * FRAC_PI_2;
                    scaled(color(pos), breathe(period, offset) * bri)
                }
                "chase" => {
                    // One lit zone with a soft edge, bouncing end to end.
                    let period = (2.5 - spd * 0.02).max(0.3);
                    let phase = (t / period) % 2.0;
                    let span = (zones - 1) as f64;
                    let lead = span * if phase <= 1.0 { phase } else { 2.0 - phase };
                    let dist = (position(i) as f64 - lead).abs();
                    let f = if dist < 0.5 {
                        1.0
                    } else {
                        (1.5 - dist).clamp(0.0, 0.5)
                    };
                    scaled(color(0), f * bri)
                }
                "comet" => {
                    let sweep = (2.0 - spd * 0.016).max(0.2);
                    let len = zones as f64;
                    let mut head = (t / sweep) % len;
                    if rtl {
                        head = (len - head) % len;
                    }
                    let behind = (i as f64 - head).rem_euclid(len);
                    let f = if behind < 1.0 {
                        1.0
                    } else if behind < 3.0 {
                        (1.0 - (behind - 1.0) / 2.0) * 0.55
                    } else {
                        0.0
                    };
                    scaled(color(0), f * bri)
                }
                "twinkle" => {
                    let s = self.sparkles[i];
                    if t >= s.next {
                        let duration = 0.12 + self.random() * 0.3;
                        let rest = (1.8 - spd * 0.015).max(0.05) * (0.3 + self.random() * 1.5);
                        self.sparkles[i] = Sparkle {
                            start: t,
                            duration,
                            next: t + duration + rest,
                            color: hue(self.random()),
                        };
                    }
                    let s = self.sparkles[i];
                    let progress = (t - s.start) / s.duration;
                    let f = if progress < 1.0 {
                        1.0 - (progress * 2.0 - 1.0).abs()
                    } else {
                        0.0
                    };
                    scaled(s.color, f * bri)
                }
                _ => scaled(color(i), bri),
            })
            .collect()
    }
}

fn hex_to_rgb(hex: &str) -> [f64; 3] {
    match u32::from_str_radix(hex, 16) {
        Ok(v) if hex.len() == 6 => [16, 8, 0].map(|s| f64::from((v >> s) & 0xFF)),
        _ => [255.0, 0.0, 0.0],
    }
}

/// Fully saturated colour for a hue in 0..1.
fn hue(h: f64) -> [f64; 3] {
    [0.0, 4.0, 2.0].map(|offset: f64| {
        let k = (h * 6.0 + offset) % 6.0;
        ((k - 3.0).abs() - 1.0).clamp(0.0, 1.0) * 255.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_manager_common::LIGHT_MODES;

    #[test]
    fn hues_are_primary() {
        assert_eq!(hue(0.0), [255.0, 0.0, 0.0]);
        assert_eq!(hue(1.0 / 3.0).map(f64::round), [0.0, 255.0, 0.0]);
        assert_eq!(hue(2.0 / 3.0).map(f64::round), [0.0, 0.0, 255.0]);
    }

    #[test]
    fn every_mode_renders_any_zone_count() {
        let mut fx = Effects::new(7);
        for mode in LIGHT_MODES {
            for zones in [1, 4, 8] {
                for direction in ["ltr", "rtl"] {
                    let state = State {
                        mode: mode.into(),
                        direction: direction.into(),
                        ..State::default()
                    };
                    assert_eq!(fx.frame(&state, zones, 123.456).len(), zones, "{mode}");
                }
            }
        }
    }

    #[test]
    fn static_applies_brightness() {
        let state = State {
            brightness: 50,
            ..State::default()
        };
        assert_eq!(Effects::new(1).frame(&state, 1, 0.0), vec![[127, 0, 0]]);
    }
}
