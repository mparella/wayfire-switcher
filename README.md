# WayfireSwitcher

A native **Wayfire** workspace switcher third-party applet for **Cairo-Dock** — written in Rust, with zero patches to Cairo-Dock required.

Cairo-Dock's built-in `switcher` plugin doesn't yet read Wayfire's workspace grid over Wayfire IPC. `WayfireSwitcher` talks directly to `$WAYFIRE_SOCKET` and Cairo-Dock's D-Bus applet interface so it works out of the box on stock Cairo-Dock.

## Features

- **Live event-driven updates**: Streams `wset-workspace-changed` directly from Wayfire IPC (zero polling).
- **Adaptive grid icon**: Automatically reads `grid_width × grid_height` from Wayfire (`3×1`, `4×1`, `2×2`, `3×3`, etc.) and renders a crisp monochrome SVG at `max(1, cols / rows)` aspect ratio.
- **Clickable frosted-glass grid popup** (`wf-grid-popup.py`, GTK3 + `gtk-layer-shell`): Click any workspace tile to jump straight to it, or click **Expo Overview**; dismisses on `Esc`, focus loss, or clicking the icon again.
- **Configurable click behaviour**: Left-click opens the grid popup and middle-click toggles Wayfire **Expo** (or swap them in `WayfireSwitcher` settings).
- **Trackpad-friendly debounced scrolling**: `300ms` scroll debounce so a touchpad flick steps cleanly one workspace at a time.

## Requirements

- **Wayfire** with `ipc`, `ipc-rules`, `vswitch`, and `expo` plugins enabled
- **Cairo-Dock 3.7+** with the D-Bus plug-in enabled
- **Rust / Cargo** (to build)
- **Python 3**, **PyGObject** (`python-gobject`), **GTK 3**, and **gtk-layer-shell** (for the clickable grid popup)

## Installation

```bash
git clone https://github.com/mparella/wayfire-switcher.git
cd wayfire-switcher
./install.sh
```

Then enable **WayfireSwitcher** in Cairo-Dock (**Configure → Plug-ins**).

> **Tip for wide workspace rows (e.g. `3×1` or `4×1`)**: In `WayfireSwitcher → Configure → Icon → Desired icon size`, set a matching aspect ratio (for example `90;30` for `3×1` or `120;30` for `4×1`) so Cairo-Dock keeps each workspace cell square instead of squeezing it into a 1:1 box.

## License

MIT
