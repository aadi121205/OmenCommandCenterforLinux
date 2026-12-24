//! Lighting hardware. Zones are numbered in the order the UI shows them:
//! 0 = WASD, 1 = left, 2 = centre, 3 = right, 4..=7 = lightbar segments.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub type Rgb = [u8; 3];

enum Backend {
    /// Upstream driver: LED-class multicolor devices. A whole frame is
    /// coalesced into one firmware call.
    Leds(Vec<PathBuf>),
    /// Older driver: `zoneN` attributes, two firmware calls per zone write.
    Zones(PathBuf),
}

pub struct Keyboard {
    backend: Backend,
    last: Vec<Option<Rgb>>,
    on: Option<bool>,
}

/// Keyboard zones of the older driver. It also exposes zone4..7, but writes to
/// them do not stick on 4-zone boards and each one costs two firmware calls.
const LEGACY_ZONES: usize = 4;

impl Keyboard {
    pub fn discover(sys: &Path) -> Option<Self> {
        let backend = discover_leds(sys).or_else(|| {
            ["hp-omen-extra", "hp-rgb-lighting"]
                .iter()
                .map(|name| sys.join("devices/platform").join(name))
                .find(|dir| dir.join("zone0").exists())
                .map(Backend::Zones)
        })?;
        let zones = match &backend {
            Backend::Leds(dirs) => dirs.len(),
            Backend::Zones(_) => LEGACY_ZONES,
        };
        Some(Self {
            backend,
            last: vec![None; zones],
            on: None,
        })
    }

    pub fn zones(&self) -> usize {
        self.last.len()
    }

    pub fn describe(&self) -> &'static str {
        match self.backend {
            Backend::Leds(_) => "LED class",
            Backend::Zones(_) => "zone attributes",
        }
    }

    /// Shortest sensible time between frames. Each zone write on the older
    /// driver costs two firmware calls, so it is paced more slowly.
    pub fn min_frame(&self) -> Duration {
        match self.backend {
            Backend::Leds(_) => Duration::from_millis(120),
            Backend::Zones(_) => Duration::from_millis(150),
        }
    }

    /// Writes the zones whose colour differs visibly from what was written last.
    pub fn write(&mut self, frame: &[Rgb]) {
        for (zone, &color) in frame.iter().enumerate().take(self.last.len()) {
            if self.last[zone].is_some_and(|last| !visibly_different(last, color)) {
                continue;
            }
            let [r, g, b] = color;
            let ok = match &self.backend {
                Backend::Leds(dirs) => {
                    fs::write(dirs[zone].join("multi_intensity"), format!("{r} {g} {b}")).is_ok()
                }
                Backend::Zones(dir) => {
                    // The old driver numbers the keyboard right to left.
                    let hw = LEGACY_ZONES - 1 - zone;
                    fs::write(
                        dir.join(format!("zone{hw}")),
                        format!("{r:02X}{g:02X}{b:02X}"),
                    )
                    .is_ok()
                }
            };
            self.last[zone] = ok.then_some(color);
        }
    }

    pub fn set_power(&mut self, on: bool) {
        if self.on == Some(on) {
            return;
        }
        let ok = match &self.backend {
            Backend::Leds(dirs) => {
                let mut ok = true;
                // Colour is scaled in software, so the LED stays at full scale.
                for dir in dirs {
                    ok &= fs::write(dir.join("brightness"), if on { "255" } else { "0" }).is_ok();
                }
                ok
            }
            Backend::Zones(dir) => {
                fs::write(dir.join("brightness"), if on { "1" } else { "0" }).is_ok()
            }
        };
        self.on = ok.then_some(on);
    }

    /// Forget what was written, so the next frame is sent in full.
    pub fn invalidate(&mut self) {
        self.on = None;
        self.last.fill(None);
    }
}

/// Ignores steps too small to see, except the final step to or from black.
fn visibly_different(a: Rgb, b: Rgb) -> bool {
    a.iter().zip(b).any(|(&x, y)| x.abs_diff(y) > 3) || ((a == [0; 3]) != (b == [0; 3]))
}

/// Boards on which the driver registers light bar LEDs although there is no
/// light bar: the firmware rejects every write to them (EOPNOTSUPP).
const NO_LIGHTBAR_BOARDS: [&str; 1] = ["8BB3"];

fn discover_leds(sys: &Path) -> Option<Backend> {
    let root = sys.join("class/leds");
    let board = fs::read_to_string(sys.join("class/dmi/id/board_name")).unwrap_or_default();
    let existing = |names: &[&str]| -> Vec<PathBuf> {
        names
            .iter()
            .map(|n| root.join(format!("hp::{n}")))
            .filter(|p| p.join("multi_intensity").exists())
            .collect()
    };
    let mut dirs = existing(&[
        "kbd_zoned_backlight-wasd",
        "kbd_zoned_backlight-left",
        "kbd_zoned_backlight-center",
        "kbd_zoned_backlight-right",
    ]);
    if dirs.is_empty() {
        dirs = existing(&["kbd_backlight"]);
    }
    if !NO_LIGHTBAR_BOARDS.contains(&board.trim()) {
        dirs.extend(existing(&[
            "lightbar-0",
            "lightbar-1",
            "lightbar-2",
            "lightbar-3",
        ]));
    }
    (!dirs.is_empty()).then_some(Backend::Leds(dirs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn legacy_zones_are_mirrored() {
        let tmp = TempDir::new("zones");
        let dir = tmp.0.join("devices/platform/hp-omen-extra");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("zone0"), "").unwrap();
        let mut kb = Keyboard::discover(&tmp.0).unwrap();
        assert_eq!(kb.zones(), 4);
        kb.write(&[[1, 2, 3]]);
        assert_eq!(fs::read_to_string(dir.join("zone3")).unwrap(), "010203");
    }

    #[test]
    fn led_class_is_preferred_and_ordered() {
        let tmp = TempDir::new("leds");
        for name in ["wasd", "left", "center", "right"] {
            let dir = tmp
                .0
                .join(format!("class/leds/hp::kbd_zoned_backlight-{name}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("multi_intensity"), "0 0 0").unwrap();
        }
        let mut kb = Keyboard::discover(&tmp.0).unwrap();
        assert_eq!((kb.zones(), kb.describe()), (4, "LED class"));
        kb.set_power(true);
        kb.write(&[[9, 8, 7]]);
        let wasd = tmp.0.join("class/leds/hp::kbd_zoned_backlight-wasd");
        assert_eq!(
            fs::read_to_string(wasd.join("multi_intensity")).unwrap(),
            "9 8 7"
        );
        assert_eq!(fs::read_to_string(wasd.join("brightness")).unwrap(), "255");
    }

    #[test]
    fn phantom_lightbar_is_skipped() {
        let tmp = TempDir::new("lightbar");
        for name in ["kbd_backlight", "lightbar-0"] {
            let dir = tmp.0.join(format!("class/leds/hp::{name}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("multi_intensity"), "0 0 0").unwrap();
        }
        assert_eq!(Keyboard::discover(&tmp.0).unwrap().zones(), 2);
        let dmi = tmp.0.join("class/dmi/id");
        fs::create_dir_all(&dmi).unwrap();
        fs::write(dmi.join("board_name"), "8BB3\n").unwrap();
        assert_eq!(Keyboard::discover(&tmp.0).unwrap().zones(), 1);
    }
}
