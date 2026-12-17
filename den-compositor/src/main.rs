//! Den compositor. Started from a TTY (or a display manager) it drives the screen itself;
//! started inside another desktop it runs nested in a window.
//!
//! `den-compositor -c den-shell` starts the shell inside it.
//! Keys: Super+Return terminal, Super+Q close window, Super+1..4 workspace,
//! Super+Shift+1..4 move window there, Super+Tab overview, Super+L or Super+Shift+L lock,
//! Alt+Tab / Alt+Shift+Tab switch windows, Super+Space search, Super+Escape quit,
//! Print screenshot of an area, Shift+Print of the whole screen.

mod anim;
mod cursor;
mod deco;
mod display;
mod input;
mod ipc;
mod keyboard;
mod lock;
mod overview;
mod render;
mod shot;
mod settings;
mod state;
mod switcher;
mod text;
mod udev;
mod ui;
mod windows;
mod xwayland;

use smithay::reexports::{calloop::EventLoop, wayland_server::Display};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let mut event_loop: EventLoop<'static, state::Den> = EventLoop::try_new()?;
    let mut state = state::Den::new(&mut event_loop, Display::new()?);
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some() {
        render::init_winit(&mut event_loop, &mut state)?;
    } else {
        udev::init_udev(&mut event_loop, &mut state)?;
    }
    // Saved screenshots come back here to go on the clipboard.
    let (done, saved) = smithay::reexports::calloop::channel::channel();
    event_loop.handle().insert_source(saved, |event, _, state| {
        if let smithay::reexports::calloop::channel::Event::Msg(png) = event {
            state.offer_png(png);
        }
    })?;
    state.shot_done = Some(done);
    if let Err(e) = ipc::listen(&event_loop, &mut state) {
        tracing::warn!("no IPC socket, the shell will show static state: {e}");
    }
    tracing::info!("listening on WAYLAND_DISPLAY={}", state.socket_name.to_string_lossy());

    // Before the session command below, so it and everything it starts gets DISPLAY.
    xwayland::start(&event_loop.handle(), &mut state);

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, cmd] = args.as_slice() {
        if flag == "-c" || flag == "--command" {
            state.spawn(cmd);
        }
    }

    event_loop.run(None, &mut state, |state| {
        // Also here, not only after a frame: a hidden nested window draws none.
        state.tick_anims();
        state.sync_x11();
        if std::mem::take(&mut state.dirty) {
            if let Some(wake) = &state.wake {
                wake.ping();
            }
        }
        ipc::broadcast(state);
        let _ = state.display_handle.flush_clients();
    })?;
    if let Some(path) = &state.ipc.path {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}
