//! Den compositor. Runs nested in a window on your current desktop for now.
//!
//! `den-compositor -c den-shell` starts the shell inside it.
//! Keys: Super+Return terminal, Super+Q close window, Super+1..4 workspace,
//! Super+Shift+1..4 move window there, Super+Escape quit.

mod deco;
mod input;
mod ipc;
mod render;
mod state;
mod text;
mod windows;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let mut event_loop: EventLoop<state::Den> = EventLoop::try_new()?;
    let mut state = state::Den::new(&mut event_loop, Display::new()?);
    render::init_winit(&mut event_loop, &mut state)?;
    if let Err(e) = ipc::listen(&event_loop, &mut state) {
        tracing::warn!("no IPC socket, the shell will show static state: {e}");
    }
    tracing::info!("listening on WAYLAND_DISPLAY={}", state.socket_name.to_string_lossy());

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, cmd] = args.as_slice() {
        if flag == "-c" || flag == "--command" {
            state.spawn(cmd);
        }
    }

    event_loop.run(None, &mut state, |state| {
        ipc::broadcast(state);
        let _ = state.display_handle.flush_clients();
    })?;
    if let Some(path) = &state.ipc.path {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}
