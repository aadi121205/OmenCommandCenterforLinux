//! Fan control through the `hp` hwmon device.

use hp_manager_common::{Fan, State, CURVE_TEMPS};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Above this the daemon forces max fans in `custom` mode…
const GUARD_ON_C: f32 = 95.0;
/// …until the CPU has cooled below this.
const GUARD_OFF_C: f32 = 82.0;
/// Curve changes smaller than this are not written (each write is a firmware call).
const RPM_STEP: u32 = 200;
const DEFAULT_MAX_RPM: u32 = 6000;

/// Temperature readings closer together than this are ignored, so that extra
/// ticks (after a settings change) cannot count one spike twice.
const SAMPLE_EVERY: Duration = Duration::from_millis(1500);
/// How far the smoothed value moves towards a new reading.
const RISE: f32 = 0.5;
const FALL: f32 = 0.1;
/// Hot readings in a row before the thermal guard acts.
const GUARD_SAMPLES: u32 = 3;

const PWM_MAX: u32 = 0;
const PWM_MANUAL: u32 = 1;
const PWM_AUTO: u32 = 2;

/// CPU package readings jump by 15 °C or more within a second when one core
/// boosts. This takes the median of the last three, which drops a lone spike,
/// then follows it quickly upwards and slowly downwards.
struct Smoother {
    recent: [f32; 3],
    value: f32,
    hot: u32,
    at: Instant,
}

impl Smoother {
    fn new(raw: f32, now: Instant) -> Self {
        Self {
            recent: [raw; 3],
            value: raw,
            hot: u32::from(raw >= GUARD_ON_C),
            at: now,
        }
    }

    fn sample(&mut self, raw: f32, now: Instant) {
        if now.duration_since(self.at) < SAMPLE_EVERY {
            return;
        }
        self.at = now;
        self.hot = if raw >= GUARD_ON_C { self.hot + 1 } else { 0 };
        self.recent.rotate_left(1);
        self.recent[2] = raw;
        let mut sorted = self.recent;
        sorted.sort_by(f32::total_cmp);
        let step = if sorted[1] > self.value { RISE } else { FALL };
        self.value += (sorted[1] - self.value) * step;
    }
}

pub struct Fans {
    hwmon: PathBuf,
    temp_input: Option<PathBuf>,
    ids: Vec<u32>,
    max: BTreeMap<u32, u32>,
    written: BTreeMap<u32, u32>,
    pub guard: bool,
    smooth: Option<Smoother>,
}

fn read_u32(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn hwmon_dirs(sys: &Path) -> impl Iterator<Item = (PathBuf, String)> {
    fs::read_dir(sys.join("class/hwmon"))
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let dir = e.ok()?.path();
            let name = fs::read_to_string(dir.join("name")).ok()?;
            Some((dir, name.trim().to_owned()))
        })
}

fn find_temp_input(sys: &Path) -> Option<PathBuf> {
    hwmon_dirs(sys)
        .find(|(_, name)| name == "coretemp" || name == "k10temp" || name == "zenpower")
        .map(|(dir, _)| dir.join("temp1_input"))
}

impl Fans {
    pub fn discover(sys: &Path) -> Option<Self> {
        let (hwmon, _) = hwmon_dirs(sys).find(|(_, name)| name == "hp" || name == "hp-omen")?;
        let ids: Vec<u32> = (1..=4)
            .filter(|i| hwmon.join(format!("fan{i}_input")).exists())
            .collect();
        if ids.is_empty() {
            return None;
        }
        let max = ids
            .iter()
            .map(|&i| {
                let max = read_u32(&hwmon.join(format!("fan{i}_max"))).filter(|&m| m >= 4000);
                (i, max.unwrap_or(DEFAULT_MAX_RPM))
            })
            .collect();
        Some(Self {
            temp_input: find_temp_input(sys),
            hwmon,
            ids,
            max,
            written: BTreeMap::new(),
            guard: false,
            smooth: None,
        })
    }

    pub fn temperature(&self) -> Option<f32> {
        let milli = read_u32(self.temp_input.as_ref()?)?;
        Some(milli as f32 / 1000.0)
    }

    fn pwm_enable(&self) -> Option<u32> {
        read_u32(&self.hwmon.join("pwm1_enable"))
    }

    pub fn mode(&self) -> &'static str {
        match self.pwm_enable() {
            Some(PWM_MAX) => "max",
            Some(PWM_MANUAL) => "custom",
            _ => "auto",
        }
    }

    pub fn info(&self) -> BTreeMap<String, Fan> {
        self.ids
            .iter()
            .map(|&i| {
                let read =
                    |what: &str| read_u32(&self.hwmon.join(format!("fan{i}_{what}"))).unwrap_or(0);
                let fan = Fan {
                    current: read("input"),
                    max: self.max[&i],
                    target: read("target"),
                };
                (i.to_string(), fan)
            })
            .collect()
    }

    pub fn has(&self, fan: u32) -> bool {
        self.ids.contains(&fan)
    }

    pub fn max_rpm(&self, fan: u32) -> u32 {
        self.max.get(&fan).copied().unwrap_or(DEFAULT_MAX_RPM)
    }

    fn set_pwm_enable(&self, value: u32) -> io::Result<()> {
        // Some firmware resets fan behaviour when a mode is written again.
        if self.pwm_enable() == Some(value) {
            return Ok(());
        }
        fs::write(self.hwmon.join("pwm1_enable"), value.to_string())
    }

    /// Puts the hardware into the mode described by `state`.
    pub fn apply(&mut self, state: &State) -> io::Result<()> {
        self.written.clear();
        // Keep the temperature history across changes within custom mode.
        if state.fan_mode != "custom" {
            self.guard = false;
            self.smooth = None;
        }
        match state.fan_mode.as_str() {
            "max" => self.set_pwm_enable(PWM_MAX),
            "custom" => {
                if state.fan_rpm == [0, 0] && self.temperature().is_none() {
                    return Err(io::Error::other(
                        "no CPU temperature sensor for the fan curve",
                    ));
                }
                self.set_pwm_enable(PWM_MANUAL)?;
                self.tick(state)
            }
            _ => self.set_pwm_enable(PWM_AUTO),
        }
    }

    /// Periodic work in `custom` mode: thermal guard, curve, and re-asserting
    /// our setting if the firmware dropped it (for example after suspend).
    pub fn tick(&mut self, state: &State) -> io::Result<()> {
        self.tick_at(state, Instant::now())
    }

    fn tick_at(&mut self, state: &State, now: Instant) -> io::Result<()> {
        if state.fan_mode != "custom" {
            return Ok(());
        }
        let raw = self.temperature();
        let temp = raw.map(|raw| {
            let smooth = self.smooth.get_or_insert_with(|| Smoother::new(raw, now));
            smooth.sample(raw, now);
            if smooth.hot >= GUARD_SAMPLES {
                self.guard = true;
            } else if smooth.value < GUARD_OFF_C && raw < GUARD_OFF_C && self.guard {
                self.guard = false;
                self.written.clear();
            }
            smooth.value
        });
        if self.guard {
            return self.set_pwm_enable(PWM_MAX);
        }

        let targets: Vec<(u32, u32)> = if state.fan_rpm == [0, 0] {
            let Some(temp) = temp else {
                // Without a temperature the curve cannot be trusted.
                return self.set_pwm_enable(PWM_AUTO);
            };
            let pct = curve_pct(&state.fan_curve, temp);
            self.ids
                .iter()
                .map(|&i| (i, (self.max_rpm(i) as f32 * pct / 100.0) as u32))
                .collect()
        } else {
            self.ids
                .iter()
                .map(|&i| {
                    let slot = usize::from(i != 1);
                    let rpm = match state.fan_rpm[slot] {
                        0 => state.fan_rpm[1 - slot],
                        rpm => rpm,
                    };
                    (i, rpm.min(self.max_rpm(i)))
                })
                .collect()
        };

        let dropped = self.pwm_enable() != Some(PWM_MANUAL);
        if dropped {
            self.set_pwm_enable(PWM_MANUAL)?;
        }
        for (i, rpm) in targets {
            let unchanged = self.written.get(&i).is_some_and(|&last| {
                last == rpm || (rpm != 0 && rpm < self.max_rpm(i) && last.abs_diff(rpm) < RPM_STEP)
            });
            if dropped || !unchanged {
                fs::write(self.hwmon.join(format!("fan{i}_target")), rpm.to_string())?;
                self.written.insert(i, rpm);
            }
        }
        Ok(())
    }

    /// Hand the fans back to the firmware, e.g. when the daemon stops.
    pub fn release(&mut self) -> io::Result<()> {
        self.written.clear();
        self.set_pwm_enable(PWM_AUTO)
    }
}

/// Linear interpolation between the curve points.
pub fn curve_pct(curve: &[u8], temp: f32) -> f32 {
    let points: Vec<(f32, f32)> = CURVE_TEMPS
        .iter()
        .zip(curve)
        .map(|(&t, &p)| (f32::from(t), f32::from(p)))
        .collect();
    let Some((&first, &last)) = points.first().zip(points.last()) else {
        return 100.0;
    };
    if temp <= first.0 {
        return first.1;
    }
    points
        .windows(2)
        .find(|w| temp <= w[1].0)
        .map_or(last.1, |w| {
            w[0].1 + (w[1].1 - w[0].1) * (temp - w[0].0) / (w[1].0 - w[0].0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn fake() -> (TempDir, PathBuf, PathBuf) {
        let tmp = TempDir::new("fan");
        let hp = tmp.0.join("class/hwmon/hwmon4");
        let cpu = tmp.0.join("class/hwmon/hwmon1");
        fs::create_dir_all(&hp).unwrap();
        fs::create_dir_all(&cpu).unwrap();
        for (name, value) in [
            ("name", "hp"),
            ("pwm1_enable", "2"),
            ("fan1_input", "0"),
            ("fan1_max", "6000"),
            ("fan1_target", "0"),
            ("fan2_input", "0"),
            ("fan2_max", "6000"),
            ("fan2_target", "0"),
        ] {
            fs::write(hp.join(name), value).unwrap();
        }
        fs::write(cpu.join("name"), "coretemp").unwrap();
        fs::write(cpu.join("temp1_input"), "60000").unwrap();
        (tmp, hp, cpu)
    }

    fn get(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(name)).unwrap()
    }

    #[test]
    fn interpolates() {
        let curve = State::default().fan_curve;
        assert_eq!(curve_pct(&curve, 20.0), 0.0);
        assert_eq!(curve_pct(&curve, 65.0), 47.5);
        assert_eq!(curve_pct(&curve, 99.0), 100.0);
    }

    /// A custom-mode setup that feeds one reading every two seconds.
    struct Run {
        fans: Fans,
        state: State,
        cpu: PathBuf,
        now: Instant,
    }

    impl Run {
        fn read(&mut self, celsius: u32, times: u32) {
            for _ in 0..times {
                self.now += Duration::from_secs(2);
                fs::write(self.cpu.join("temp1_input"), (celsius * 1000).to_string()).unwrap();
                self.fans.tick_at(&self.state, self.now).unwrap();
            }
        }
    }

    fn run() -> (TempDir, PathBuf, Run) {
        let (tmp, hp, cpu) = fake();
        let mut fans = Fans::discover(&tmp.0).unwrap();
        let state = State {
            fan_mode: "custom".into(),
            ..State::default()
        };
        fans.apply(&state).unwrap();
        let now = Instant::now();
        (
            tmp,
            hp,
            Run {
                fans,
                state,
                cpu,
                now,
            },
        )
    }

    fn rpm(hp: &Path) -> u32 {
        get(hp, "fan1_target").parse().unwrap()
    }

    #[test]
    fn a_lone_spike_does_not_move_the_fans() {
        let (_tmp, hp, mut run) = run();
        assert_eq!((get(&hp, "pwm1_enable"), rpm(&hp)), ("1".into(), 2400));
        run.read(60, 2);
        run.read(97, 1);
        assert_eq!((get(&hp, "pwm1_enable"), rpm(&hp)), ("1".into(), 2400));
        run.read(60, 3);
        assert_eq!(rpm(&hp), 2400);
    }

    #[test]
    fn rises_quickly_and_falls_slowly() {
        let (_tmp, hp, mut run) = run();
        run.read(80, 4);
        let hot = rpm(&hp);
        assert!(
            hot >= 4000,
            "{hot} after 8 s at 80 °C (the curve says 4500)"
        );
        run.read(60, 3);
        assert!(rpm(&hp) > 3500, "{} 6 s after cooling", rpm(&hp));
        run.read(60, 40);
        assert!(rpm(&hp) <= 2600, "{} long after cooling", rpm(&hp));
    }

    #[test]
    fn thermal_guard_needs_sustained_heat() {
        let (_tmp, hp, mut run) = run();
        run.read(97, 1);
        run.read(97, 1);
        assert_eq!(get(&hp, "pwm1_enable"), "1", "two hot readings");
        run.read(97, 1);
        assert_eq!(get(&hp, "pwm1_enable"), "0");
        run.read(97, 3);
        run.read(70, 2);
        assert_eq!(get(&hp, "pwm1_enable"), "0", "stays on while cooling");
        run.read(70, 30);
        assert_eq!(get(&hp, "pwm1_enable"), "1");
        run.fans.release().unwrap();
        assert_eq!(get(&hp, "pwm1_enable"), "2");
    }

    #[test]
    fn extra_ticks_do_not_count_as_readings() {
        let (_tmp, hp, mut run) = run();
        run.read(97, 1);
        for _ in 0..10 {
            run.fans.tick_at(&run.state, run.now).unwrap();
        }
        assert_eq!(get(&hp, "pwm1_enable"), "1");
    }

    #[test]
    fn manual_rpm_is_clamped_and_shared() {
        let (tmp, hp, _) = fake();
        let mut fans = Fans::discover(&tmp.0).unwrap();
        let state = State {
            fan_mode: "custom".into(),
            fan_rpm: [9000, 0],
            ..State::default()
        };
        fans.apply(&state).unwrap();
        assert_eq!(
            (get(&hp, "fan1_target"), get(&hp, "fan2_target")),
            ("6000".into(), "6000".into())
        );
    }
}
