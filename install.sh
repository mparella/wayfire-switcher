#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

echo "Building WayfireSwitcher..."
cargo build --release

TARGET_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/cairo-dock/third-party/WayfireSwitcher"
install -d -m 755 "$TARGET_DIR"
install -m 755 target/release/WayfireSwitcher "$TARGET_DIR/WayfireSwitcher"
install -m 755 applet/wf-grid-popup.py "$TARGET_DIR/wf-grid-popup.py"
install -m 644 applet/auto-load.conf applet/WayfireSwitcher.conf applet/icon "$TARGET_DIR/"

echo "Installed to $TARGET_DIR"
echo "Enable 'WayfireSwitcher' in Cairo-Dock → Configure → Plug-ins (Third-Party)."
