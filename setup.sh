#!/usr/bin/env bash
# Build and install HP Manager. Run as your normal user; it asks for
# administrator rights only for the system-wide part.
#
#   ./setup.sh install [--no-driver]   build, install app, daemon, driver, extensions
#   ./setup.sh uninstall               remove everything (the driver too)
#
# A newly installed driver takes effect after a reboot.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SELF="$ROOT/$(basename "${BASH_SOURCE[0]}")"
LIBEXEC=/usr/libexec/hp-manager
SHARE=/usr/share/hp-manager
UNIT=com.aadi.hpmanager.service
ICON=/usr/share/icons/hicolor/scalable/apps/com.aadi.hpmanager.gui.svg

die() { echo "error: $*" >&2; exit 1; }

elevate() {
    if [ -t 0 ] && command -v sudo >/dev/null; then
        sudo "$SELF" "$@"
    else
        pkexec "$SELF" "$@"
    fi
}

check_build_deps() {
    local missing=()
    command -v cargo >/dev/null || missing+=("cargo")
    command -v pkg-config >/dev/null || missing+=("pkg-config")
    pkg-config --exists gtk4 2>/dev/null || missing+=("GTK 4 development files (libgtk-4-dev)")
    pkg-config --exists libadwaita-1 2>/dev/null || missing+=("libadwaita development files (libadwaita-1-dev)")
    [ ${#missing[@]} -eq 0 ] || die "missing: $(IFS=,; echo "${missing[*]}")"
}

# The driver script builds for the running kernel only. A newer kernel that is
# already installed would otherwise boot without the driver, and an initramfs
# made earlier would keep loading the previous modules.
driver_for_all_kernels() {
    local version dir kernel
    version="$(sed -n 's/^PACKAGE_VERSION="\(.*\)"/\1/p' "$ROOT/driver/dkms.conf")"
    for dir in /lib/modules/*; do
        kernel="${dir##*/}"
        [ -e "$dir/build" ] || continue
        if ! dkms status -m hp-omen-extra -v "$version" -k "$kernel" | grep -q installed; then
            dkms install -m hp-omen-extra -v "$version" -k "$kernel" \
                || echo "warning: driver did not build for $kernel" >&2
        fi
    done
    if command -v update-initramfs >/dev/null; then
        update-initramfs -u -k all
    elif command -v dracut >/dev/null; then
        dracut --regenerate-all --force
    fi
}

system_install() {
    [ "$(id -u)" -eq 0 ] || die "this step needs root"
    [ -x "$ROOT/target/release/hp-managerd" ] || die "build first: ./setup.sh install"

    if [ "${1:-}" != "--no-driver" ]; then
        # --no-load: the running modules are left alone until the next boot.
        "$ROOT/driver/setup.sh" install --no-load
        driver_for_all_kernels
    fi

    systemctl stop "$UNIT" 2>/dev/null || true

    # Files of the earlier Python version.
    rm -rf "$SHARE" "$LIBEXEC/__pycache__" "$LIBEXEC/hp_manager_service.py"
    rm -f /usr/share/applications/com.aadi.hpmanager.desktop \
          /usr/share/polkit-1/actions/com.aadi.hpmanager.policy \
          /usr/bin/hp-manager-uninstall

    install -Dm755 "$ROOT/target/release/hp-managerd" "$LIBEXEC/hp-managerd"
    install -Dm755 "$ROOT/target/release/hp-manager" /usr/bin/hp-manager
    install -Dm644 "$ROOT/images/com.aadi.hpmanager.gui.svg" "$ICON"
    install -Dm644 "$ROOT/data/com.aadi.hpmanager.gui.desktop" /usr/share/applications/com.aadi.hpmanager.gui.desktop
    install -Dm644 "$ROOT/data/com.aadi.hpmanager.conf" /etc/dbus-1/system.d/com.aadi.hpmanager.conf
    install -Dm644 "$ROOT/data/$UNIT" "/etc/systemd/system/$UNIT"
    install -d /etc/hp-manager

    gtk-update-icon-cache -qtf /usr/share/icons/hicolor 2>/dev/null || true
    systemctl daemon-reload
    systemctl reload dbus
    systemctl enable "$UNIT"
    systemctl restart "$UNIT"
}

system_uninstall() {
    [ "$(id -u)" -eq 0 ] || die "this step needs root"
    systemctl disable --now "$UNIT" 2>/dev/null || true
    rm -rf "$LIBEXEC" "$SHARE" /etc/hp-manager
    rm -f /usr/bin/hp-manager "/etc/systemd/system/$UNIT" "$ICON" \
          /etc/dbus-1/system.d/com.aadi.hpmanager.conf \
          /usr/share/applications/com.aadi.hpmanager.gui.desktop
    systemctl daemon-reload
    "$ROOT/driver/setup.sh" uninstall
}

user_only() { [ "$(id -u)" -ne 0 ] || die "run this as your normal user, not with sudo"; }

case "${1:-}" in
    install)
        user_only
        check_build_deps
        (cd "$ROOT" && cargo build --release --locked)
        elevate _system_install "${2:-}"
        if command -v gnome-extensions >/dev/null; then
            "$ROOT/gnome-extension/install.sh"
        fi
        echo "Installed. Log out and in to reload the GNOME extensions; reboot to load a new driver."
        ;;
    uninstall)
        user_only
        elevate _system_uninstall
        if command -v gnome-extensions >/dev/null; then
            "$ROOT/gnome-extension/uninstall.sh" omen-control@local
        fi
        ;;
    _system_install) system_install "${2:-}" ;;
    _system_uninstall) system_uninstall ;;
    *) sed -n '2,9s/^# \{0,1\}//p' "$SELF"; exit 1 ;;
esac
