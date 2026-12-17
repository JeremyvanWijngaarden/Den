//! Den compositor. Runs nested in a window on your current desktop for now.
//!
//! `den-compositor -c den-shell` starts the shell inside it.
//! Keys: Super+Return terminal, Super+Q close window, Super+Escape quit.

mod deco;
mod input;
mod render;
mod state;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let mut event_loop: EventLoop<state::Den> = EventLoop::try_new()?;
    let mut state = state::Den::new(&mut event_loop, Display::new()?);
    render::init_winit(&mut event_loop, &mut state)?;
    tracing::info!("listening on WAYLAND_DISPLAY={}", state.socket_name.to_string_lossy());

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, cmd] = args.as_slice() {
        if flag == "-c" || flag == "--command" {
            spawn(cmd, &state.socket_name);
        }
    }

    event_loop.run(None, &mut state, |state| {
        let _ = state.display_handle.flush_clients();
    })?;
    Ok(())
}

/// Starts a client on our socket and reaps it when it exits.
pub fn spawn(cmd: &str, socket: &std::ffi::OsStr) {
    match std::process::Command::new("sh").arg("-c").arg(cmd).env("WAYLAND_DISPLAY", socket).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => tracing::warn!("could not start {cmd}: {e}"),
    }
}
