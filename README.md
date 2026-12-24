# HP Manager

<img src="images/com.aadi.hpmanager.gui.svg" width="96" alt="">

Keyboard lighting and fan control for HP OMEN and Victus laptops. A GTK 4 /
libadwaita app and a small root daemon, both written in Rust, plus GNOME Shell
extensions.

A trimmed fork of [OMEN Space / OMEN Command Center for Linux](https://github.com/yunusemreyl/OmenCommandCenterforLinux)
by Yunus Emre YILMAZ. The kernel driver is synced from that project (see
[docs/driver.md](docs/driver.md)); the daemon and app here are a separate, much
smaller implementation.

## What it does

- **Lighting:** static, breathing, cycle, wave, pulse, chase, comet, twinkle;
  per-zone colours, brightness, speed and direction.
- **Fans:** automatic, maximum, fixed RPM, or a temperature curve. The curve
  runs in the daemon, so the app does not need to be open. It ignores single
  temperature spikes, speeds up quickly and slows down gradually. In fixed and
  curve modes, three readings in a row at 95 °C or more force the fans to
  maximum until the CPU is below 82 °C.

## Install

    ./setup.sh install              # as your normal user
    ./setup.sh install --no-driver  # keep the driver you have
    ./setup.sh uninstall

Needs `cargo`, `pkg-config`, `libgtk-4-dev` and `libadwaita-1-dev`. Reboot to
load a newly installed driver, and log out and in to reload the extensions.

The new driver sets the `balanced` platform profile when it loads (GPU cTGP
off). Choose "Performance" in your desktop's power settings if you want more.

Any local user can control the daemon over D-Bus.

## Layout

| path | contents |
|---|---|
| `crates/daemon` | `hp-managerd`, D-Bus service `com.aadi.hpmanager` |
| `crates/gui` | `hp-manager`, the GTK app |
| `crates/common` | state format and D-Bus interface shared by both |
| `driver/` | `hp-wmi` and `hp-omen-extra` DKMS modules |
| `gnome-extension/` | OMEN Control, Tailscale exit node, Maximize Gaps |

## Develop

    cargo test

The daemon runs unprivileged against a fake sysfs with
`HP_MANAGER_BUS=session HP_MANAGER_SYSFS=/tmp/fake HP_MANAGER_STATE=/tmp/state.json`;
set `HP_MANAGER_BUS=session` for the app too.

[docs/feasibility.md](docs/feasibility.md) records why the Python code was replaced.
