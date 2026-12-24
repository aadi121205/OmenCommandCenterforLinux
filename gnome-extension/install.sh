#!/usr/bin/env bash
# Install the GNOME Shell extensions in this folder for the current user.
#   ./install.sh                  all of them
#   ./install.sh omen-control     only the named ones ("@local" is optional)
# Existing copies are moved to ~/.cache first.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    echo "Run as your own user, not root: extensions are per-user." >&2
    exit 1
fi

src_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dest_dir="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions"
backup_root="${XDG_CACHE_HOME:-$HOME/.cache}/omen-gnome-extensions-backup"

if [ "$#" -eq 0 ]; then
    for dir in "$src_dir"/*@local; do
        set -- "$@" "$(basename "$dir")"
    done
fi

# Check every name before touching anything.
for name in "$@"; do
    uuid="${name%@local}@local"
    if [[ "$uuid" == */* ]] || [ ! -f "$src_dir/$uuid/metadata.json" ]; then
        echo "Unknown extension: $name" >&2
        exit 1
    fi
done

mkdir -p "$dest_dir" "$backup_root"
backup="$(mktemp -d "$backup_root/$(date +%Y%m%d-%H%M%S)-XXXXXX")"
pending=()

for name in "$@"; do
    uuid="${name%@local}@local"
    dest="$dest_dir/$uuid"
    if [ -e "$dest" ] || [ -L "$dest" ]; then
        rm -rf "${backup:?}/$uuid"
        mv "$dest" "$backup/$uuid"
        echo "Backed up $uuid to $backup/$uuid"
    fi
    cp -a "$src_dir/$uuid" "$dest"
    if compgen -G "$dest/schemas/*.gschema.xml" >/dev/null; then
        glib-compile-schemas "$dest/schemas"
    fi
    echo "Installed $uuid"
    # Fails until GNOME Shell has seen a newly added extension.
    gnome-extensions enable "$uuid" 2>/dev/null || pending+=("$uuid")
done

rmdir "$backup" 2>/dev/null || true

echo
echo "On Wayland, log out and back in to load the new code."
if [ "${#pending[@]}" -gt 0 ]; then
    echo "Not enabled yet. After logging back in, run:"
    for uuid in "${pending[@]}"; do
        echo "  gnome-extensions enable $uuid"
    done
fi
