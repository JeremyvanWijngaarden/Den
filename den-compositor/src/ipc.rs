//! Unix-socket IPC: sends the shell window/workspace state, takes its commands. Format: `den_ipc`.

use std::{
    io::{ErrorKind, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
};

use den_ipc::{Command, State, WindowInfo};
use smithay::{
    desktop::Window,
    reexports::calloop::{generic::Generic, EventLoop, Interest, LoopHandle, Mode, PostAction},
    utils::IsAlive,
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

use crate::state::{window_id, Den, WORKSPACES};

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
    state.hidden.retain(|(w, ..)| w.alive());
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
    let info = |w: &Window, workspace: usize| {
        let toplevel = w.toplevel()?;
        let (app_id, title) = with_states(toplevel.wl_surface(), |s| {
            let data = s.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
            Some((data.app_id.clone().unwrap_or_default(), data.title.clone().unwrap_or_default()))
        })?;
        let focused = focused.as_ref() == Some(toplevel.wl_surface());
        Some(WindowInfo { id: window_id(w), app_id, title, workspace, focused })
    };
    let mut windows: Vec<WindowInfo> = state
        .space
        .elements()
        .filter_map(|w| info(w, state.workspace))
        .chain(state.hidden.iter().filter_map(|(w, ws, _)| info(w, *ws)))
        .collect();
    windows.sort_by_key(|w| w.id);
    State { workspaces: WORKSPACES, active: state.workspace, windows }
}
