#!/usr/bin/env bash
# Disable and remove the GNOME Shell extensions in this folder for the current user.
#   ./uninstall.sh                all of them
#   ./uninstall.sh omen-control   only the named ones ("@local" is optional)
# Removed copies are moved to ~/.cache, not deleted.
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

for name in "$@"; do
    uuid="${name%@local}@local"
    if [[ "$uuid" == */* ]] || [ ! -f "$src_dir/$uuid/metadata.json" ]; then
        echo "Unknown extension: $name" >&2
        exit 1
    fi
done

mkdir -p "$backup_root"
backup="$(mktemp -d "$backup_root/$(date +%Y%m%d-%H%M%S)-XXXXXX")"

for name in "$@"; do
    uuid="${name%@local}@local"
    dest="$dest_dir/$uuid"
    gnome-extensions disable "$uuid" 2>/dev/null || true
    if [ -e "$dest" ] || [ -L "$dest" ]; then
        rm -rf "${backup:?}/$uuid"
        mv "$dest" "$backup/$uuid"
        echo "Removed $uuid (kept in $backup/$uuid)"
    fi
done

rmdir "$backup" 2>/dev/null || true
