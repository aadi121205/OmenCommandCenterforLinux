# Kernel Driver (`hp-omen-extra` DKMS 2.9.0)

The `driver/` directory holds two C kernel modules, synced from upstream commit `2e9887f` and shipped as one DKMS package.

| Module | Role |
| :--- | :--- |
| `hp-wmi` | Patched replacement for the in-tree driver: hotkeys, thermal profiles, fan control (`hwmon`), plus extras such as `gpu_tgp`, `gpu_ppab` and `chassis_temp` where the board supports them. Installed into `updates/dkms`, so it takes precedence over the stock module. |
| `hp-omen-extra` | Companion for keyboard and lightbar RGB and the Windows-key lock. |

## Keyboard lighting interface

RGB uses the standard Linux multicolor LED class. A four-zone keyboard appears as:

```
/sys/class/leds/hp::kbd_zoned_backlight-left
/sys/class/leds/hp::kbd_zoned_backlight-center
/sys/class/leds/hp::kbd_zoned_backlight-right
/sys/class/leds/hp::kbd_zoned_backlight-wasd
```

Each has:

- `multi_intensity`: three values, 0-255, in the order given by `multi_index` (red green blue).
- `brightness`: 0-255. It scales that zone's colour in software. The backlight hardware is switched off only when all zones are 0.

Single-zone keyboards appear as `hp::kbd_backlight`, and supported lightbars as `hp::lightbar-{0..3}`.

Writes are batched: the module waits 12 ms after the last write and then sends the whole colour table in one WMI call, so updating all zones together costs one firmware call, not one per zone. The write to sysfs returns before the hardware is updated, and firmware errors are reported only in the kernel log.

The `zone0`-`zone7`, `brightness` and `omen_mux` files that older releases exposed under `/sys/devices/platform/hp-omen-extra/` are gone. Only `win_lock` remains there. GPU MUX control is in `hp-wmi` (`gpu_mux_mode`) on boards that support it.

## Installing

```
sudo driver/setup.sh [install|uninstall] [--no-load]
```

`install` is the default. It installs build dependencies, test-builds the source in `/tmp`, removes older `hp-omen-extra` versions and the legacy `hp-rgb-lighting` package, then builds and installs through DKMS and configures both modules to load at boot. `--no-load` (or `NO_LOAD=1` in the environment) leaves the running modules alone; the new driver takes effect on the next reboot.

DKMS rebuilds the modules automatically after a kernel update.

## Board 8BB3 (OMEN Transcend 16)

This release lists 8BB3 by name on the Victus-S path with an unknown EC layout. Compared with the previous driver:

- A platform profile (`low-power`, `balanced`, `performance`) is registered. Loading the module applies `balanced`, including GPU power settings, and `power-profiles-daemon` or similar tools can change it.
- Fan limits come from the firmware fan table when it is valid, instead of a fixed 6000 RPM fallback.
- Thermal profile readback from the EC is disabled.

## How it interacts with this fork

The daemon (`crates/daemon`, D-Bus name `com.aadi.hpmanager`) supports both the LED class interface above and the legacy `zone{0..7}` files of older driver builds.

## Syncing from upstream

The source is [OMEN Command Center for Linux](https://github.com/yunusemreyl/OmenCommandCenterforLinux), `driver/` only. The kernel sources, `Makefile`, `dkms.conf`, `PKGBUILD` and `flake.nix` are unmodified copies. The fork's changes to re-apply after a sync are:

- `setup.sh`: `--no-load` / `NO_LOAD=1`, non-interactive apt, and removal of the legacy `hp-rgb-lighting` DKMS package.
- `README.md`: clone URLs point to this fork.

The probe-time fan write deferral for unknown EC layouts (`[Patch by xcellsior]` in `hp_wmi_hwmon_init()`), formerly carried as a local patch, is now part of upstream.
