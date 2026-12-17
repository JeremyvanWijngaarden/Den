//! Screen locking with ext-session-lock.
//!
//! Den itself decides the session is locked (Super+L or the IPC `lock` command); from that moment
//! no window, layer or Den UI is drawn or gets input. The lock screen (`den-shell --lock`) is
//! started on a private connection, and only that connection can see the lock protocol, so no
//! other app can lock or unlock the session. If the lock screen dies the session stays locked and
//! the next key press starts a new one.

use std::{
    os::{fd::AsFd, unix::net::UnixStream},
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use smithay::{
    delegate_session_lock,
    output::Output,
    reexports::{rustix, wayland_server::protocol::wl_output::WlOutput},
    utils::SERIAL_COUNTER,
    wayland::session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
};

use crate::state::{ClientState, Den};

#[derive(Default)]
pub struct Lock {
    /// False once the lock screen process has exited.
    locker_running: Arc<AtomicBool>,
    /// One lock surface per output.
    surfaces: Vec<(Output, LockSurface)>,
    /// Confirmation to send once a frame without any client content has been shown.
    confirm: Option<SessionLocker>,
}

/// The lock screen binary: `den-shell` next to our own executable, else from PATH.
fn shell_path() -> PathBuf {
    let sibling = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("den-shell")));
    sibling.filter(|p| p.exists()).unwrap_or_else(|| "den-shell".into())
}

impl Den {
    pub fn is_locked(&self) -> bool {
        self.lock.is_some()
    }

    /// Locks now and makes sure a lock screen is running. Safe to call when already locked.
    pub fn lock_session(&mut self) {
        if self.lock.is_none() {
            self.overview = None;
            self.switcher = None;
            self.moving = None;
            self.end_resize();
            self.lock = Some(Lock::default());
            let keyboard = self.seat.get_keyboard().expect("keyboard");
            keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
            tracing::info!("session locked");
        }
        let running = self.lock.as_ref().is_some_and(|l| l.locker_running.load(Ordering::Relaxed));
        if !running {
            if let Err(e) = self.spawn_locker() {
                // Stays locked with a blank screen; the next key press tries again.
                tracing::error!("could not start the lock screen: {e}");
            }
        }
    }

    fn spawn_locker(&mut self) -> std::io::Result<()> {
        let (ours, theirs) = UnixStream::pair()?;
        let client_state = Arc::new(ClientState { locker: true, ..Default::default() });
        self.display_handle.insert_client(ours, client_state)?;
        // The child gets its end as WAYLAND_SOCKET; it must survive exec, ours stays close-on-exec.
        rustix::io::fcntl_setfd(theirs.as_fd(), rustix::io::FdFlags::empty())?;
        let fd = std::os::fd::AsRawFd::as_raw_fd(&theirs);
        let mut command = Command::new(shell_path());
        command.arg("--lock").env("WAYLAND_SOCKET", fd.to_string()).env("WAYLAND_DISPLAY", &self.socket_name);
        // The lock screen shows the layout; on a TTY nothing else tells it.
        command.env("XKB_DEFAULT_LAYOUT", &self.layout_name);
        let mut child = command.spawn()?;
        drop(theirs);

        let running = Arc::new(AtomicBool::new(true));
        if let Some(lock) = &mut self.lock {
            lock.locker_running = running.clone();
            lock.surfaces.clear();
        }
        std::thread::spawn(move || {
            let _ = child.wait();
            running.store(false, Ordering::Relaxed);
        });
        Ok(())
    }

    /// Called after a frame is on screen: a pending lock is now safe to confirm.
    pub fn confirm_lock(&mut self) {
        if let Some(confirm) = self.lock.as_mut().and_then(|l| l.confirm.take()) {
            confirm.lock();
        }
    }

    pub fn lock_surfaces(&self) -> impl Iterator<Item = &(Output, LockSurface)> {
        self.lock.iter().flat_map(|l| &l.surfaces).filter(|(_, s)| s.alive())
    }

    pub fn lock_surface_on(&self, output: &Output) -> Option<&LockSurface> {
        self.lock_surfaces().find(|(o, _)| o == output).map(|(_, s)| s)
    }

    /// Keyboard to the lock surface under the pointer (else any), if there is one.
    pub fn focus_lock_surface(&mut self) {
        let surface = self
            .lock_surface_on(&self.pointer_output())
            .or_else(|| self.lock_surfaces().next().map(|(_, s)| s))
            .map(|s| s.wl_surface().clone());
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
    }
}

impl SessionLockHandler for Den {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // Only our own lock screen can reach this (see the global filter).
        if self.lock.is_none() {
            self.lock = Some(Lock { locker_running: Arc::new(AtomicBool::new(true)), ..Default::default() });
        }
        if let Some(lock) = &mut self.lock {
            lock.confirm = Some(confirmation);
        }
    }

    fn unlock(&mut self) {
        tracing::info!("session unlocked");
        self.lock = None;
        let top = self.space.elements().last().cloned();
        self.focus(top.as_ref());
    }

    fn new_surface(&mut self, surface: LockSurface, wl_output: WlOutput) {
        let Some(output) = Output::from_resource(&wl_output) else { return };
        let size = self.space.output_geometry(&output).map(|g| g.size).unwrap_or_default();
        surface.with_pending_state(|s| s.size = Some((size.w as u32, size.h as u32).into()));
        // Clients only keep drawing surfaces that are on an output; nothing else sends this for lock surfaces.
        output.enter(surface.wl_surface());
        if let Some(lock) = &mut self.lock {
            lock.surfaces.retain(|(o, _)| *o != output);
            lock.surfaces.push((output, surface));
        }
        self.focus_lock_surface();
    }
}

delegate_session_lock!(Den);
