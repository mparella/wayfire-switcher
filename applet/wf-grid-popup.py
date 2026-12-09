#!/usr/bin/env python3
"""Sleek dark frosted-glass Wayfire workspace grid popup (GTK3 + gtk-layer-shell)."""
import glob
import json
import os
import signal
import socket
import struct
import sys

import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("GtkLayerShell", "0.1")
from gi.repository import Gdk, Gtk, GtkLayerShell  # noqa: E402

RUNTIME = os.environ.get("XDG_RUNTIME_DIR", "/tmp")
PID_FILE = os.path.join(RUNTIME, "wf-grid-popup.pid")


def toggle_existing() -> bool:
    if os.path.exists(PID_FILE):
        try:
            old_pid = int(open(PID_FILE).read().strip())
            os.kill(old_pid, signal.SIGTERM)
            try:
                os.remove(PID_FILE)
            except OSError:
                pass
            return True
        except (ValueError, ProcessLookupError, PermissionError):
            pass
    with open(PID_FILE, "w") as f:
        f.write(str(os.getpid()))
    return False


def cleanup(*_):
    try:
        if os.path.exists(PID_FILE) and open(PID_FILE).read().strip() == str(os.getpid()):
            os.remove(PID_FILE)
    except OSError:
        pass
    Gtk.main_quit()


def find_socket() -> str:
    s = os.environ.get("WAYFIRE_SOCKET", "")
    if s and os.path.exists(s):
        return s
    matches = glob.glob(os.path.join(RUNTIME, "wayfire-wayland-*.socket"))
    return matches[0] if matches else ""


def ipc_call(sock_path: str, method: str, data=None):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(1.5)
    s.connect(sock_path)
    msg = json.dumps({"method": method, "data": data or {}}).encode()
    s.sendall(struct.pack("<I", len(msg)) + msg)
    n = struct.unpack("<I", s.recv(4))[0]
    buf = b""
    while len(buf) < n:
        chunk = s.recv(n - len(buf))
        if not chunk:
            break
        buf += chunk
    s.close()
    return json.loads(buf)


CSS = b"""
window.wf-popup {
  background-color: transparent;
}
.wf-card {
  background-color: rgba(24, 24, 28, 0.92);
  border: 1px solid rgba(255, 255, 255, 0.14);
  border-radius: 14px;
  padding: 10px;
}
button.ws-btn {
  background-color: rgba(255, 255, 255, 0.08);
  background-image: none;
  color: rgba(240, 240, 244, 0.85);
  border: 1px solid rgba(255, 255, 255, 0.10);
  border-radius: 8px;
  font-family: "Inter", sans-serif;
  font-size: 13px;
  font-weight: 600;
  min-width: 50px;
  min-height: 36px;
  padding: 0;
  box-shadow: none;
}
button.ws-btn:hover {
  background-color: rgba(255, 255, 255, 0.20);
  border-color: rgba(255, 255, 255, 0.28);
  color: #ffffff;
}
button.ws-btn.ws-active {
  background-color: rgba(59, 130, 246, 0.85);
  border-color: rgba(147, 197, 253, 0.75);
  color: #ffffff;
}
button.ws-expo {
  background-color: rgba(255, 255, 255, 0.06);
  background-image: none;
  color: rgba(240, 240, 244, 0.78);
  border: 1px solid rgba(255, 255, 255, 0.09);
  border-radius: 8px;
  font-family: "Inter", sans-serif;
  font-size: 11.5px;
  font-weight: 500;
  padding: 4px 8px;
  margin-top: 6px;
  box-shadow: none;
}
button.ws-expo:hover {
  background-color: rgba(255, 255, 255, 0.16);
  color: #ffffff;
}
"""


def main():
    if toggle_existing():
        return
    signal.signal(signal.SIGTERM, cleanup)
    signal.signal(signal.SIGINT, cleanup)

    sock = find_socket()
    if not sock:
        cleanup()
        return

    resp = ipc_call(sock, "window-rules/get-focused-output")
    info = resp.get("info", {})
    ws = info.get("workspace", {})
    cur_x = int(ws.get("x", 0))
    cur_y = int(ws.get("y", 0))
    cols = max(1, int(ws.get("grid_width", 3)))
    rows = max(1, int(ws.get("grid_height", 3)))
    out_id = int(info.get("id", 1))

    provider = Gtk.CssProvider()
    provider.load_from_data(CSS)
    Gtk.StyleContext.add_provider_for_screen(
        Gdk.Screen.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
    )

    win = Gtk.Window(type=Gtk.WindowType.TOPLEVEL)
    win.get_style_context().add_class("wf-popup")
    visual = win.get_screen().get_rgba_visual()
    if visual:
        win.set_visual(visual)
    win.set_app_paintable(True)

    GtkLayerShell.init_for_window(win)
    GtkLayerShell.set_namespace(win, "wayfire-switcher-popup")
    GtkLayerShell.set_layer(win, GtkLayerShell.Layer.OVERLAY)
    GtkLayerShell.set_anchor(win, GtkLayerShell.Edge.TOP, True)
    GtkLayerShell.set_anchor(win, GtkLayerShell.Edge.RIGHT, True)
    GtkLayerShell.set_margin(win, GtkLayerShell.Edge.TOP, 34)
    GtkLayerShell.set_margin(win, GtkLayerShell.Edge.RIGHT, 170)
    GtkLayerShell.set_keyboard_mode(win, GtkLayerShell.KeyboardMode.EXCLUSIVE)

    card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
    card.get_style_context().add_class("wf-card")

    grid = Gtk.Grid(row_spacing=6, column_spacing=6)
    for r in range(rows):
        for c in range(cols):
            idx = r * cols + c + 1
            btn = Gtk.Button(label=str(idx))
            ctx = btn.get_style_context()
            ctx.add_class("ws-btn")
            if c == cur_x and r == cur_y:
                ctx.add_class("ws-active")
            btn.connect(
                "clicked",
                lambda _b, x=c, y=r: (
                    ipc_call(sock, "vswitch/set-workspace", {"x": x, "y": y, "output-id": out_id}),
                    cleanup(),
                ),
            )
            grid.attach(btn, c, r, 1, 1)

    card.pack_start(grid, False, False, 0)

    expo_btn = Gtk.Button(label="Expo Overview")
    expo_btn.get_style_context().add_class("ws-expo")
    expo_btn.connect("clicked", lambda _b: (ipc_call(sock, "expo/toggle"), cleanup()))
    card.pack_start(expo_btn, False, False, 0)

    win.add(card)
    win.connect("destroy", cleanup)
    win.connect("focus-out-event", lambda _w, _e: cleanup())
    win.connect(
        "key-press-event",
        lambda _w, e: cleanup() if e.keyval == Gdk.KEY_Escape else False,
    )

    win.show_all()
    Gtk.main()


if __name__ == "__main__":
    main()
