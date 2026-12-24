# GNOME Shell extensions

| Folder | What it does | Needs |
| --- | --- | --- |
| `omen-control@local` | Quick Settings tile: fan profiles (including the daemon's custom curve) and keyboard RGB | GNOME 50, the `hp-manager` daemon (`com.aadi.hpmanager`) |
| `tailscale-exit-node@local` | Quick Settings tile to pick a Tailscale exit node | GNOME 45-50, `/usr/bin/tailscale`, your user set as operator (`sudo tailscale set --operator=$USER`) |
| `maximize-gaps@local` | 10 px gap around maximized windows, none in fullscreen | GNOME 50; if Tiling Shell is installed, it manages that extension's outer gap |

`omen-control` replaces the earlier `omen-fan@local` and `hp-rgb-indicator@local`.

## Install

Run as your own user, not with sudo:

```bash
./install.sh                              # all three
./install.sh omen-control maximize-gaps   # only these
```

Existing copies are moved to `~/.cache/omen-gnome-extensions-backup/` first.

On Wayland you have to log out and back in before new or changed code is
loaded. If the script says an extension is not enabled yet, run the printed
`gnome-extensions enable` command after logging in.

## Uninstall

```bash
./uninstall.sh                # or name the ones to remove
```

## Note on `~/Projects/gnome-extensions`

That repository's `install.sh` also installs `omen-control@local`, from an older
copy, and would overwrite this one (the old copy still calls the removed
Windows-key lock). Run `./install.sh omen-control` here again afterwards.

## Debugging

```bash
journalctl --user -f -o cat /usr/bin/gnome-shell
```
