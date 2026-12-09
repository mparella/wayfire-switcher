//! WayfireSwitcher: a native Wayfire workspace switcher third-party applet for Cairo-Dock.
//!
//! Talks directly to Wayfire's JSON IPC socket ($WAYFIRE_SOCKET) and Cairo-Dock's
//! D-Bus applet interface — zero patches to Cairo-Dock required.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

use serde_json::{json, Value};
use zbus::blocking::{proxy::Builder, Connection, Proxy};
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

const DOCK_BUS_NAME: &str = "org.cairodock.CairoDock";
const APPLET_IFACE: &str = "org.cairodock.CairoDock.applet";
const SCROLL_DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WsState {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
    output_id: i64,
}

impl Default for WsState {
    fn default() -> Self {
        Self { x: 0, y: 0, w: 3, h: 3, output_id: 1 }
    }
}

impl WsState {
    fn index(&self) -> i64 {
        self.y * self.w + self.x
    }
    fn total(&self) -> i64 {
        (self.w * self.h).max(1)
    }
}

#[derive(Clone, Debug)]
struct Config {
    /// 0 = Left-click: Grid Popup / Middle-click: Expo
    /// 1 = Left-click: Expo / Middle-click: Grid Popup
    click_action: i64,
    /// 0 = Grid tiles, 1 = Numbered pills (all workspaces), 2 = Single number badge
    display_style: i64,
}

impl Default for Config {
    fn default() -> Self {
        Self { click_action: 0, display_style: 0 }
    }
}

fn load_config(path: &Path) -> Config {
    let mut cfg = Config::default();
    let Ok(text) = fs::read_to_string(path) else { return cfg };
    let mut in_cfg = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.starts_with('[') { in_cfg = line == "[Configuration]"; continue; }
        if !in_cfg { continue; }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "click action" => if let Ok(n) = v.trim().parse::<i64>() { cfg.click_action = n; },
                "display style" => if let Ok(n) = v.trim().parse::<i64>() { cfg.display_style = n; },
                _ => {}
            }
        }
    }
    cfg
}

fn find_wayfire_socket() -> Option<String> {
    if let Ok(s) = env::var("WAYFIRE_SOCKET") {
        if !s.is_empty() && Path::new(&s).exists() { return Some(s); }
    }
    let rt = env::var("XDG_RUNTIME_DIR").ok()?;
    for entry in fs::read_dir(&rt).ok()?.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if s.starts_with("wayfire-wayland-") && s.ends_with(".socket") {
            return Some(entry.path().to_string_lossy().into_owned());
        }
    }
    None
}

fn ipc_send(stream: &mut UnixStream, payload: &Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(payload)?;
    let len = (bytes.len() as u32).to_le_bytes();
    stream.write_all(&len)?;
    stream.write_all(&bytes)?;
    stream.flush()
}

fn ipc_recv(stream: &mut UnixStream) -> std::io::Result<Value> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > 4 * 1024 * 1024 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "IPC msg too large"));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn ipc_call(sock: &str, method: &str, data: Value) -> Option<Value> {
    let mut stream = UnixStream::connect(sock).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    ipc_send(&mut stream, &json!({ "method": method, "data": data })).ok()?;
    ipc_recv(&mut stream).ok()
}

fn query_ws(sock: &str) -> Option<WsState> {
    let resp = ipc_call(sock, "window-rules/get-focused-output", json!({}))?;
    let info = resp.get("info")?;
    let ws = info.get("workspace")?;
    Some(WsState {
        x: ws.get("x")?.as_i64()?,
        y: ws.get("y")?.as_i64()?,
        w: ws.get("grid_width")?.as_i64()?.max(1),
        h: ws.get("grid_height")?.as_i64()?.max(1),
        output_id: info.get("id").and_then(|v| v.as_i64()).unwrap_or(1),
    })
}

fn set_ws(sock: &str, st: WsState, x: i64, y: i64) {
    let _ = ipc_call(sock, "vswitch/set-workspace", json!({
        "x": x, "y": y, "output-id": st.output_id
    }));
}

fn query_cursor_x(sock: &str) -> Option<f64> {
    let resp = ipc_call(sock, "window-rules/get_cursor_position", json!({}))?;
    resp.get("pos")?.get("x")?.as_f64()
}

fn applet_get_f64(proxy: &Proxy, prop: &str) -> Option<f64> {
    let val: OwnedValue = proxy.call_method("Get", &(prop,)).ok()?.body().deserialize().ok()?;
    if let Ok(v) = i32::try_from(&val) { return Some(v as f64); }
    if let Ok(v) = u32::try_from(&val) { return Some(v as f64); }
    if let Ok(v) = i64::try_from(&val) { return Some(v as f64); }
    if let Ok(v) = f64::try_from(&val) { return Some(v); }
    None
}

fn desired_icon_size(st: WsState, style: i64) -> String {
    match style {
        2 => "0;0;".into(),
        1 => {
            let total = st.total();
            let w_svg = 22 + total * 18 + (total - 1) * 3;
            let icon_w = ((28 * w_svg) + 11) / 22;
            format!("{icon_w};28;")
        }
        _ => {
            if st.w <= st.h {
                "0;0;".into()
            } else {
                let icon_w = ((28 * st.w) + (st.h / 2)) / st.h;
                format!("{icon_w};28;")
            }
        }
    }
}

/// Update `icon size=` in our .conf if needed and ask Cairo-Dock to reload our instance
/// so the icon resizes tightly with zero empty space or stretching.
fn sync_icon_size(conn: &Connection, conf_path: &Path, st: WsState, style: i64) -> bool {
    let desired = desired_icon_size(st, style);
    let Ok(text) = fs::read_to_string(conf_path) else { return false };
    let mut changed = false;
    let mut in_icon = false;
    let mut out = String::with_capacity(text.len() + 16);
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') { in_icon = t == "[Icon]"; }
        if in_icon && t.starts_with("icon size") && t.contains('=') {
            let cur = t.split_once('=').map(|(_, v)| v.trim()).unwrap_or("");
            if cur != desired {
                out.push_str(&format!("icon size={desired}\n"));
                changed = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if !changed { return false; }
    if fs::write(conf_path, out).is_err() { return false; }
    if let Ok(main_proxy) = Builder::<Proxy<'static>>::new(conn)
        .destination(DOCK_BUS_NAME)
        .and_then(|b| b.path("/org/cairodock/CairoDock"))
        .and_then(|b| b.interface(DOCK_BUS_NAME))
        .and_then(|b| b.cache_properties(CacheProperties::No).build())
    {
        let _ = main_proxy.call_method("Reload", &("type=Module-Instance & module=WayfireSwitcher",));
    }
    true
}

fn toggle_expo(sock: &str) {
    let _ = ipc_call(sock, "expo/toggle", json!({}));
}

fn toggle_popup(applet_dir: &Path) {
    let script = applet_dir.join("wf-grid-popup.py");
    let _ = process::Command::new("python3")
        .arg(&script)
        .env_remove("GTK_MODULES")
        .env("UBUNTU_MENUPROXY", "0")
        .spawn();
}

/// Render a crisp monochrome grid SVG with aspect ratio max(1, cols/rows)
/// so wide layouts (like 4x1 or 3x2) keep every workspace cell cleanly square.
fn render_svg(st: WsState, style: i64, box_aspect: f64) -> String {
    let h_svg = 22.0_f64;

    if style == 2 {
        // Single rounded badge with active workspace number (always 1:1, never stretched)
        let num = st.index() + 1;
        let w_svg = (h_svg * box_aspect.max(1.0)).round();
        let ox = (w_svg - 22.0) * 0.5;
        let rx = ox + 2.5;
        let cx = ox + 11.0;
        return format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w_svg:.0}" height="22" viewBox="0 0 {w_svg:.0} 22"><rect x="{rx:.2}" y="2.5" width="17" height="17" rx="4.5" fill="#f2f2f2" fill-opacity="0.16" stroke="#f2f2f2" stroke-opacity="0.45" stroke-width="1.2"/><text x="{cx:.2}" y="15.2" text-anchor="middle" font-family="Inter, sans-serif" font-size="11.5" font-weight="700" fill="#f2f2f2">{num}</text></svg>"##
        );
    }

    if style == 1 {
        // Clickable linear strip: 1..N numbered pills in a single horizontal row
        let total = st.total();
        let active_idx = st.index();
        let cell = 18.0_f64;
        let gap = 3.0_f64;
        let pad_left = 2.0_f64;
        let pad_right = 20.0_f64;
        let w_svg = (pad_left + pad_right + total as f64 * cell + (total as f64 - 1.0) * gap).round();
        let ry = (h_svg - cell) * 0.5;
        let mut items = String::new();
        for i in 0..total {
            let rx = pad_left + i as f64 * (cell + gap);
            let cx = rx + cell * 0.5;
            let num = i + 1;
            if i == active_idx {
                items.push_str(&format!(
                    r##"<rect x="{rx:.2}" y="{ry:.2}" width="{cell:.2}" height="{cell:.2}" rx="4.5" fill="#f2f2f2"/><text x="{cx:.2}" y="15.0" text-anchor="middle" font-family="Inter, sans-serif" font-size="11.0" font-weight="700" fill="#16161a">{num}</text>"##
                ));
            } else {
                items.push_str(&format!(
                    r##"<rect x="{rx:.2}" y="{ry:.2}" width="{cell:.2}" height="{cell:.2}" rx="4.5" fill="#f2f2f2" fill-opacity="0.14" stroke="#f2f2f2" stroke-opacity="0.22" stroke-width="0.8"/><text x="{cx:.2}" y="15.0" text-anchor="middle" font-family="Inter, sans-serif" font-size="10.5" font-weight="600" fill="#f2f2f2" fill-opacity="0.82">{num}</text>"##
                ));
            }
        }
        return format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w_svg:.0}" height="{h_svg:.0}" viewBox="0 0 {w_svg:.0} {h_svg:.0}">{items}</svg>"#
        );
    }

    // Style 0: Monochrome grid tiles (cols x rows, centered and never stretched)
    let grid_ratio = (st.w as f64 / st.h as f64).max(1.0);
    let w_svg = (h_svg * box_aspect.max(grid_ratio)).round();
    let grid_w = (h_svg * grid_ratio).round();
    let ox = (w_svg - grid_w) * 0.5;
    let pad = 2.5_f64;
    let area_w = grid_w - 2.0 * pad;
    let area_h = h_svg - 2.0 * pad;
    let gap = 2.0_f64;
    let cw = (area_w - gap * (st.w as f64 - 1.0)) / st.w as f64;
    let ch = (area_h - gap * (st.h as f64 - 1.0)) / st.h as f64;
    let r = (cw.min(ch) * 0.25).clamp(0.8, 4.0);

    let mut items = String::new();
    for row in 0..st.h {
        for col in 0..st.w {
            let rx = ox + pad + col as f64 * (cw + gap);
            let ry = pad + row as f64 * (ch + gap);
            if col == st.x && row == st.y {
                items.push_str(&format!(
                    r##"<rect x="{rx:.2}" y="{ry:.2}" width="{cw:.2}" height="{ch:.2}" rx="{r:.2}" fill="#f2f2f2"/>"##
                ));
            } else {
                items.push_str(&format!(
                    r##"<rect x="{rx:.2}" y="{ry:.2}" width="{cw:.2}" height="{ch:.2}" rx="{r:.2}" fill="#f2f2f2" fill-opacity="0.28"/>"##
                ));
            }
        }
    }
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w_svg:.0}" height="{h_svg:.0}" viewBox="0 0 {w_svg:.0} {h_svg:.0}">{items}</svg>"#
    )
}

enum Event {
    WsChanged(WsState),
    Click,
    MiddleClick,
    Scroll(bool),
    Reload,
    Stop,
}

fn applet_proxy(conn: &Connection, path: &OwnedObjectPath) -> zbus::Result<Proxy<'static>> {
    Builder::new(conn)
        .destination(DOCK_BUS_NAME)?
        .path(path.clone())?
        .interface(APPLET_IFACE)?
        .cache_properties(CacheProperties::No)
        .build()
}


fn enforce_single_instance(name: &str) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    let pid_path = std::path::PathBuf::from(dir).join(format!("{name}.pid"));
    let my_pid = std::process::id();
    if let Ok(contents) = std::fs::read_to_string(&pid_path) {
        if let Ok(old_pid) = contents.trim().parse::<u32>() {
            if old_pid != 0 && old_pid != my_pid {
                unsafe {
                    kill(old_pid as i32, 15);
                }
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
        }
    }
    let _ = std::fs::write(&pid_path, format!("{my_pid}
"));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    enforce_single_instance("wayfire-switcher");
    let args: Vec<String> = env::args().collect();
    if args.len() < 4 {
        eprintln!("WayfireSwitcher is started by Cairo-Dock.");
        process::exit(2);
    }
    let id = args[1].clone();
    let bus_path = OwnedObjectPath::try_from(args[2].clone())?;
    let conf_path = PathBuf::from(&args[3]);
    let dock_pid = args.get(6).and_then(|p| p.parse::<u32>().ok());
    let applet_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let sock = find_wayfire_socket().ok_or("WAYFIRE_SOCKET not found")?;

    let out_dir = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(env::temp_dir);

    let conn = Connection::session()?;
    let proxy = applet_proxy(&conn, &bus_path)?;
    let (tx, rx) = mpsc::channel();

    // Thread 1: Cairo-Dock D-Bus signals
    {
        let conn = conn.clone();
        let bus_path = bus_path.clone();
        let tx = tx.clone();
        thread::spawn(move || {
            let Ok(p) = applet_proxy(&conn, &bus_path) else {
                let _ = tx.send(Event::Stop);
                return;
            };
            let Ok(signals) = p.receive_all_signals() else {
                let _ = tx.send(Event::Stop);
                return;
            };
            for msg in signals {
                let member = msg.header().member().map(|m| m.as_str().to_string());
                let ev = match member.as_deref() {
                    Some("on_stop_module") => Event::Stop,
                    Some("on_reload_module") => Event::Reload,
                    Some("on_click") => Event::Click,
                    Some("on_middle_click") => Event::MiddleClick,
                    Some("on_scroll") => {
                        let up: bool = msg.body().deserialize().unwrap_or(true);
                        Event::Scroll(up)
                    }
                    _ => continue,
                };
                if tx.send(ev).is_err() { break; }
            }
            let _ = tx.send(Event::Stop);
        });
    }

    // Thread 2: Wayfire IPC live workspace event watcher
    {
        let sock = sock.clone();
        let tx = tx.clone();
        thread::spawn(move || loop {
            if let Ok(mut stream) = UnixStream::connect(&sock) {
                let _ = ipc_send(&mut stream, &json!({
                    "method": "window-rules/events/watch",
                    "data": { "events": ["wset-workspace-changed"] }
                }));
                let _ = ipc_recv(&mut stream);
                while let Ok(ev) = ipc_recv(&mut stream) {
                    if ev.get("event").and_then(|v| v.as_str()) == Some("wset-workspace-changed") {
                        if let Some(st) = query_ws(&sock) {
                            if tx.send(Event::WsChanged(st)).is_err() { return; }
                        }
                    }
                }
            }
            thread::sleep(Duration::from_secs(2));
        });
    }

    let mut cfg = load_config(&conf_path);
    let mut st = query_ws(&sock).unwrap_or_default();
    let mut flip = false;
    let mut last_scroll = Instant::now() - SCROLL_DEBOUNCE;

    let draw = |proxy: &Proxy, st: WsState, style: i64, flip: &mut bool| -> zbus::Result<()> {
        *flip = !*flip;
        let name = format!("wf-switcher-{id}-{}.svg", usize::from(*flip));
        let path = out_dir.join(&name);
        let tmp = out_dir.join(format!(".{name}.tmp"));
        let aspect = match (applet_get_f64(proxy, "width"), applet_get_f64(proxy, "height")) {
            (Some(w), Some(h)) if w > 1.0 && h > 1.0 => w / h,
            _ => 1.0,
        };
        if fs::write(&tmp, render_svg(st, style, aspect)).and_then(|_| fs::rename(&tmp, &path)).is_ok() {
            proxy.call_method("SetIcon", &(path.to_string_lossy().as_ref(),))?;
            let label = format!("Workspace {} ({},{})", st.index() + 1, st.x + 1, st.y + 1);
            proxy.call_method("SetLabel", &(label.as_str(),))?;
        }
        Ok(())
    };

    sync_icon_size(&conn, &conf_path, st, cfg.display_style);
    draw(&proxy, st, cfg.display_style, &mut flip)?;

    loop {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::WsChanged(new_st)) => {
                if new_st != st {
                    let grid_changed = new_st.w != st.w || new_st.h != st.h;
                    st = new_st;
                    if grid_changed { sync_icon_size(&conn, &conf_path, st, cfg.display_style); }
                    if draw(&proxy, st, cfg.display_style, &mut flip).is_err() { break; }
                }
            }
            Ok(Event::Click) => {
                if cfg.display_style == 1 {
                    if let (Some(cx), Some(ix), Some(iw)) = (
                        query_cursor_x(&sock),
                        applet_get_f64(&proxy, "x"),
                        applet_get_f64(&proxy, "width"),
                    ) {
                        if iw > 1.0 {
                            let total = st.total();
                            let w_svg = 22.0 + total as f64 * 18.0 + (total as f64 - 1.0) * 3.0;
                            let pad_l = iw * (2.0 / w_svg);
                            let pad_r = iw * (20.0 / w_svg);
                            let inner_w = (iw - pad_l - pad_r).max(1.0);
                            let left = ix - iw * 0.5 + pad_l;
                            let rel = ((cx - left) / inner_w).clamp(0.0, 0.9999);
                            let idx = (rel * total as f64).floor() as i64;
                            set_ws(&sock, st, idx % st.w, idx / st.w);
                            continue;
                        }
                    }
                }
                if cfg.click_action == 1 {
                    toggle_expo(&sock);
                } else {
                    toggle_popup(&applet_dir);
                }
            }
            Ok(Event::MiddleClick) => {
                if cfg.click_action == 1 {
                    toggle_popup(&applet_dir);
                } else {
                    toggle_expo(&sock);
                }
            }
            Ok(Event::Scroll(up)) => {
                if last_scroll.elapsed() >= SCROLL_DEBOUNCE {
                    last_scroll = Instant::now();
                    let delta = if up { -1 } else { 1 };
                    let total = st.total();
                    let next = (st.index() + delta).rem_euclid(total);
                    set_ws(&sock, st, next % st.w, next / st.w);
                }
            }
            Ok(Event::Reload) => {
                cfg = load_config(&conf_path);
                if let Some(new_st) = query_ws(&sock) { st = new_st; }
                sync_icon_size(&conn, &conf_path, st, cfg.display_style);
                if draw(&proxy, st, cfg.display_style, &mut flip).is_err() { break; }
            }
            Ok(Event::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(pid) = dock_pid {
                    if !Path::new(&format!("/proc/{pid}")).exists() { break; }
                }
            }
        }
    }

    for f in 0..2 {
        let _ = fs::remove_file(out_dir.join(format!("wf-switcher-{id}-{f}.svg")));
    }
    Ok(())
}
