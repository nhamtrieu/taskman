#!/usr/bin/env bash
# Build (or, from a release archive, use the prebuilt binary) and install Task Manager for the
# current user (no sudo needed).
#   ./install.sh            install to ~/.local
#   ./install.sh --uninstall
set -euo pipefail
cd "$(dirname "$0")"

BIN="$HOME/.local/bin"
APPS="$HOME/.local/share/applications"
ICONS="$HOME/.local/share/icons/hicolor/scalable/apps"

if [[ "${1:-}" == "--uninstall" ]]; then
    rm -f "$BIN/taskman" "$APPS/taskman.desktop" "$ICONS/taskman.svg"
    update-desktop-database "$APPS" 2>/dev/null || true
    echo "Uninstalled."
    exit 0
fi

if [[ -f Cargo.toml ]]; then
    cargo build --release
    SRC=target/release/taskman
else
    SRC=./taskman  # unpacked release archive: prebuilt binary next to this script
fi
install -Dm755 "$SRC" "$BIN/taskman"
install -Dm644 assets/taskman.desktop "$APPS/taskman.desktop"
install -Dm644 assets/taskman.svg "$ICONS/taskman.svg"
update-desktop-database "$APPS" 2>/dev/null || true
gtk-update-icon-cache -q "$HOME/.local/share/icons/hicolor" 2>/dev/null || true

echo "Installed $BIN/taskman"
case ":$PATH:" in *":$BIN:"*) ;; *) echo "Note: add $BIN to PATH to run 'taskman' from a terminal." ;; esac
echo "Open it from the app grid (search \"Task Manager\")."
