//! Unix-socket IPC: sends the shell window/workspace state, takes its commands. Format: `den_ipc`.

use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::wayland::seat::WaylandFocus;
use std::{
    io::{ErrorKind, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
};

use den_ipc::{ScreenInfo, Command, State, WindowInfo};
use smithay::{
    desktop::Window,
    reexports::calloop::{generic::Generic, EventLoop, Interest, LoopHandle, Mode, PostAction},
    utils::IsAlive,
};

use crate::{
    state::{window_id, Den},
    windows::toplevel_info,
};

/// A client sending more than this without a newline is dropped.
const MAX_LINE: usize = 64 * 1024;

#[derive(Default)]
pub struct Ipc {
    clients: Vec<UnixStream>,
    last: Option<String>,
    pub path: Option<PathBuf>,
}

pub fn listen(event_loop: &EventLoop<'static, Den>, state: &mut Den) -> std::io::Result<()> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("den-{}.sock", state.socket_name.to_string_lossy()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    let handle = event_loop.handle();
    let inner = handle.clone();
    handle
        .insert_source(Generic::new(listener, Interest::READ, Mode::Level), move |_, listener, state| {
            while let Ok((stream, _)) = listener.accept() {
                add_client(&inner, state, stream);
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| std::io::Error::other(e.error.to_string()))?;
    state.ipc.path = Some(path);
    Ok(())
}

fn add_client(handle: &LoopHandle<'static, Den>, state: &mut Den, stream: UnixStream) {
    let Ok(writer) = stream.try_clone() else { return };
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let mut buf = Vec::new();
    let source = Generic::new(stream, Interest::READ, Mode::Level);
    let added = handle.insert_source(source, move |_, stream, state| {
        let mut s: &UnixStream = stream.as_ref();
        let mut chunk = [0u8; 4096];
        loop {
            match s.read(&mut chunk) {
                Ok(0) => return Ok(PostAction::Remove),
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return Ok(PostAction::Remove),
            }
        }
        while let Some(end) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            match serde_json::from_slice::<Command>(&line) {
                Ok(cmd) => state.run_command(cmd),
                Err(e) => tracing::warn!("ignoring IPC line: {e}"),
            }
        }
        Ok(if buf.len() > MAX_LINE { PostAction::Remove } else { PostAction::Continue })
    });
    if added.is_ok() {
        state.ipc.clients.push(writer);
        state.ipc.last = None; // make the next broadcast reach the newcomer
    }
}

/// Sends the current state to every client if it changed. Called once per event-loop pass.
pub fn broadcast(state: &mut Den) {
    state.hidden.retain(|h| h.window.alive());
    if state.ipc.clients.is_empty() {
        return;
    }
    let Ok(mut line) = serde_json::to_string(&snapshot(state)) else { return };
    if state.ipc.last.as_deref() == Some(line.as_str()) {
        return;
    }
    state.ipc.last = Some(line.clone());
    line.push('\n');
    // shortcut: a client that can't take a whole line at once is dropped; fine for snapshots of a few KB.
    state.ipc.clients.retain_mut(|c| c.write_all(line.as_bytes()).is_ok());
}

fn snapshot(state: &Den) -> State {
    let focused = state.seat.get_keyboard().and_then(|k| k.current_focus());
    let info = |w: &Window, workspace: usize, minimized: bool| {
        let (app_id, title) = toplevel_info(w)?;
        let focused = focused.is_some() && focused == w.wl_surface().map(|s| s.into_owned());
        let maximized = match w.toplevel() {
            Some(t) => {
                let states = t.current_state().states;
                states.contains(xdg_toplevel::State::Maximized) || states.contains(xdg_toplevel::State::Fullscreen)
            }
            None => w.x11_surface().is_some_and(|x| x.is_maximized() || x.is_fullscreen()),
        };
        Some(WindowInfo { id: window_id(w), app_id, title, workspace, focused, minimized, maximized })
    };
    let mut windows: Vec<WindowInfo> = state
        .space
        .elements()
        .filter_map(|w| info(w, state.workspace, false))
        .chain(state.hidden.iter().filter_map(|h| info(&h.window, h.workspace, h.minimized)))
        .collect();
    windows.sort_by_key(|w| w.id);
    let screens = state
        .space
        .outputs()
        .map(|o| {
            let mode = o.current_mode().unwrap_or(smithay::output::Mode { size: (0, 0).into(), refresh: 0 });
            let name = o.name();
            ScreenInfo {
                builtin: ["eDP", "LVDS", "DSI"].iter().any(|p| name.starts_with(p)),
                name,
                width: mode.size.w,
                height: mode.size.h,
                refresh: mode.refresh,
                scale: o.current_scale().fractional_scale(),
                modes: o.user_data().get::<crate::display::Modes>().map(|m| m.0.clone()).unwrap_or_default(),
            }
        })
        .collect();
    State { workspaces: state.workspaces(), active: state.workspace, windows, screens, reduce_motion: state.reduce_motion }
}
