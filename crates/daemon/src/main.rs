//! hp-managerd: root D-Bus service for keyboard lighting and fan control.
//!
//! Environment (for testing): `HP_MANAGER_SYSFS` (default `/sys`),
//! `HP_MANAGER_STATE` (default `/etc/hp-manager/state.json`), and
//! `HP_MANAGER_BUS=session` to run unprivileged on the session bus.

mod effects;
mod fan;
mod rgb;
#[cfg(test)]
mod testutil;

use effects::Effects;
use fan::Fans;
use hp_manager_common::{
    parse_hex, valid_curve, FanInfo, State, BUS_NAME, FAN_MODES, LIGHT_MODES, MAX_ZONES,
    OBJECT_PATH,
};
use rgb::Keyboard;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const FAN_TICK: Duration = Duration::from_secs(2);
const RETRY_HARDWARE: Duration = Duration::from_secs(5);

struct Inner {
    state: State,
    /// Bumped on every lighting change to wake the animation thread.
    lighting: u64,
    fans: Option<Fans>,
    zones: usize,
    quit: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
    sys: PathBuf,
    state_file: PathBuf,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, state: &State) {
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = self.state_file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.state_file.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(state)?)?;
            std::fs::rename(&tmp, &self.state_file)
        })();
        if let Err(e) = result {
            eprintln!("cannot save state: {e}");
        }
    }

    fn update_lighting(&self, change: impl FnOnce(&mut State)) -> &'static str {
        let mut inner = self.lock();
        change(&mut inner.state);
        inner.lighting += 1;
        self.save(&inner.state);
        self.changed.notify_all();
        "OK"
    }

    /// Applies a changed fan setting; state is only kept if the hardware took it.
    fn update_fan(&self, change: impl FnOnce(&mut State, &Fans) -> bool) -> &'static str {
        let mut guard = self.lock();
        let inner = &mut *guard;
        let Some(fans) = inner.fans.as_mut() else {
            return "FAIL";
        };
        let mut next = inner.state.clone();
        if !change(&mut next, fans) {
            return "FAIL";
        }
        if let Err(e) = fans.apply(&next) {
            eprintln!("cannot set fan mode {}: {e}", next.fan_mode);
            return "FAIL";
        }
        inner.state = next;
        self.save(&inner.state);
        self.changed.notify_all();
        "OK"
    }
}

struct Service(Arc<Shared>);

#[zbus::interface(name = "com.aadi.hpmanager")]
impl Service {
    fn set_color(&self, zone: i32, hex: &str) -> &str {
        let Some(color) = parse_hex(hex) else {
            return "FAIL";
        };
        let zone = usize::try_from(zone).ok().filter(|&z| z <= MAX_ZONES);
        let Some(zone) = zone else {
            return "FAIL";
        };
        self.0.update_lighting(|s| {
            s.mode = "static".into();
            s.power = true;
            if zone == MAX_ZONES {
                s.colors = vec![color; MAX_ZONES];
            } else {
                s.colors[zone] = color;
            }
        })
    }

    fn set_mode(&self, mode: &str, speed: i32) -> &str {
        if !LIGHT_MODES.contains(&mode) {
            return "FAIL";
        }
        self.0.update_lighting(|s| {
            s.mode = mode.into();
            s.speed = speed.clamp(1, 100) as u8;
            s.power = true;
        })
    }

    fn set_global(&self, power: bool, brightness: i32, direction: &str) -> &str {
        if direction != "ltr" && direction != "rtl" {
            return "FAIL";
        }
        self.0.update_lighting(|s| {
            s.power = power;
            s.brightness = brightness.clamp(0, 100) as u8;
            s.direction = direction.into();
        })
    }

    fn get_state(&self) -> String {
        serde_json::to_string(&self.0.lock().state).unwrap_or_default()
    }

    fn set_fan_mode(&self, mode: &str) -> &str {
        if !FAN_MODES.contains(&mode) {
            return "FAIL";
        }
        self.0.update_fan(|s, _| {
            s.fan_mode = mode.into();
            s.fan_rpm = [0, 0];
            true
        })
    }

    fn set_fan_target(&self, fan: i32, rpm: i32) -> &str {
        self.0.update_fan(|s, fans| {
            let (Ok(fan), Ok(rpm)) = (u32::try_from(fan), u32::try_from(rpm)) else {
                return false;
            };
            if !fans.has(fan) || rpm == 0 {
                return false;
            }
            s.fan_mode = "custom".into();
            s.fan_rpm[usize::from(fan != 1)] = rpm.min(fans.max_rpm(fan));
            true
        })
    }

    fn set_fan_curve(&self, curve: &str) -> &str {
        let Ok(curve) = serde_json::from_str::<Vec<u8>>(curve) else {
            return "FAIL";
        };
        if !valid_curve(&curve) {
            return "FAIL";
        }
        // Editing the curve does not require fan hardware or switch modes.
        let mut guard = self.0.lock();
        let inner = &mut *guard;
        inner.state.fan_curve = curve;
        if let Some(fans) = inner.fans.as_mut() {
            if let Err(e) = fans.tick(&inner.state) {
                eprintln!("cannot apply fan curve: {e}");
            }
        }
        self.0.save(&inner.state);
        "OK"
    }

    fn get_fan_info(&self) -> String {
        let inner = self.0.lock();
        let mut info = FanInfo {
            zones: inner.zones as u32,
            mode: "auto".into(),
            ..FanInfo::default()
        };
        if let Some(fans) = &inner.fans {
            info.available = true;
            info.fans = fans.info();
            info.fan_count = info.fans.len() as u32;
            info.temp = fans.temperature();
            info.thermal_guard = fans.guard;
            // While guarding, keep showing the mode the user chose.
            info.mode = if fans.guard { "custom" } else { fans.mode() }.into();
        }
        serde_json::to_string(&info).unwrap_or_default()
    }
}

/// Draws frames until asked to quit. Sleeps on the condvar while the picture is
/// static, so an idle daemon does not wake up at all.
fn animate(shared: &Shared) {
    let start = Instant::now();
    let mut effects = Effects::new(std::process::id().into());
    let mut keyboard: Option<Keyboard> = None;
    let mut seen = 0;
    loop {
        if keyboard.is_none() {
            keyboard = Keyboard::discover(&shared.sys);
            if let Some(kb) = &keyboard {
                eprintln!("lighting: {} zones via {}", kb.zones(), kb.describe());
            }
        }
        let (state, generation) = {
            let mut inner = shared.lock();
            if inner.quit {
                return;
            }
            inner.zones = keyboard.as_ref().map_or(0, Keyboard::zones);
            (inner.state.clone(), inner.lighting)
        };
        let wait = match keyboard.as_mut() {
            None => Some(RETRY_HARDWARE),
            Some(kb) => {
                // An explicit change re-sends everything, repairing any state
                // the firmware lost behind our back.
                if generation != seen {
                    kb.invalidate();
                    seen = generation;
                }
                let began = Instant::now();
                kb.set_power(state.power);
                if state.power {
                    let frame = effects.frame(&state, kb.zones(), start.elapsed().as_secs_f64());
                    kb.write(&frame);
                }
                state
                    .power
                    .then(|| effects::frame_time(&state.mode))
                    .flatten()
                    .map(|frame| frame.max(kb.min_frame()).saturating_sub(began.elapsed()))
            }
        };

        let inner = shared.lock();
        let unchanged = |i: &mut Inner| i.lighting == generation && !i.quit;
        match wait {
            Some(timeout) => drop(shared.changed.wait_timeout_while(inner, timeout, unchanged)),
            None => drop(shared.changed.wait_while(inner, unchanged)),
        }
    }
}

/// Runs the fan curve and thermal guard. Only polls in `custom` mode.
fn run_fans(shared: &Shared) {
    let mut inner = shared.lock();
    while !inner.quit {
        let guard = &mut *inner;
        let wait = match guard.fans.as_mut() {
            None => {
                guard.fans = Fans::discover(&shared.sys);
                if let Some(fans) = guard.fans.as_mut() {
                    eprintln!("fans: found, restoring '{}'", guard.state.fan_mode);
                    if let Err(e) = fans.apply(&guard.state) {
                        eprintln!("cannot restore fan mode: {e}");
                    }
                    continue;
                }
                Some(RETRY_HARDWARE)
            }
            Some(fans) if guard.state.fan_mode == "custom" => {
                if let Err(e) = fans.tick(&guard.state) {
                    eprintln!("fan control failed: {e}");
                }
                Some(FAN_TICK)
            }
            Some(_) => None,
        };
        inner = match wait {
            Some(timeout) => {
                shared
                    .changed
                    .wait_timeout(inner, timeout)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => shared
                .changed
                .wait(inner)
                .unwrap_or_else(PoisonError::into_inner),
        };
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session = std::env::var("HP_MANAGER_BUS").is_ok_and(|v| v == "session");
    let env_path =
        |name: &str, default: &str| PathBuf::from(std::env::var_os(name).unwrap_or(default.into()));
    let sys = env_path("HP_MANAGER_SYSFS", "/sys");
    let state_file = env_path("HP_MANAGER_STATE", "/etc/hp-manager/state.json");

    let state = std::fs::read(&state_file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<State>(&bytes).ok())
        .unwrap_or_default()
        .sanitize();

    let shared = Arc::new(Shared {
        inner: Mutex::new(Inner {
            state,
            lighting: 1,
            fans: None,
            zones: 0,
            quit: false,
        }),
        changed: Condvar::new(),
        sys,
        state_file,
    });

    // Installed before touching the fans, so a signal always releases them.
    let mut signals = signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGINT,
    ])?;

    let builder = if session {
        zbus::blocking::connection::Builder::session()?
    } else {
        zbus::blocking::connection::Builder::system()?
    };
    let _connection = builder
        .serve_at(OBJECT_PATH, Service(shared.clone()))?
        .name(BUS_NAME)?
        .build()?;

    let workers = [
        thread::spawn({
            let shared = shared.clone();
            move || animate(&shared)
        }),
        thread::spawn({
            let shared = shared.clone();
            move || run_fans(&shared)
        }),
    ];
    eprintln!("hp-managerd ready");

    signals.forever().next();
    shared.lock().quit = true;
    shared.changed.notify_all();
    for worker in workers {
        let _ = worker.join();
    }
    // Nothing would run the curve or thermal guard after we exit.
    let mut inner = shared.lock();
    if inner.state.fan_mode == "custom" {
        if let Some(fans) = inner.fans.as_mut() {
            fans.release()?;
        }
    }
    Ok(())
}
