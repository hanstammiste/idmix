#!/bin/sh
# Builds idmix and installs it for the current user: ~/.local/bin, the app menu entry and icon.
# Pass --writes to launch it with changes sent to the device (otherwise it starts read-only).
set -e
cd "$(dirname "$0")/../.."
# What "Check for Updates" compares with GitHub.
IDMIX_COMMIT=$(git rev-parse HEAD 2>/dev/null || true) cargo build --release
install -Dm755 target/release/idmix "$HOME/.local/bin/idmix"
install -Dm644 data/io.github.idmix.svg "$HOME/.local/share/icons/hicolor/scalable/apps/io.github.idmix.svg"
app="$HOME/.local/share/applications/io.github.idmix.desktop"
install -Dm644 platform/linux/io.github.idmix.desktop "$app"
if [ "$1" = "--writes" ]; then
    sed -i "s|^Exec=.*|Exec=env IDMIX_ENABLE_WRITES=1 $HOME/.local/bin/idmix|" "$app"
else
    sed -i "s|^Exec=.*|Exec=$HOME/.local/bin/idmix|" "$app"
fi
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
gtk-update-icon-cache -q "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
