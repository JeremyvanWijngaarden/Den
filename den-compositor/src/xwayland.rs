//! X11 apps (JetBrains IDEs set to X11, Toolbox, Steam) through Den's own Xwayland.
//!
//! Den is the X window manager, so an app's own minimise, maximise, move and resize buttons
//! reach it, and the clipboard is shared both ways.
// shortcut: X11 apps draw at 1x and are scaled up (sharp only at 100%); upgrade with smithay's client
// scale once its X11Wm converts geometry for it.
// shortcut: X11 fullscreen requests maximise instead, as Den has no fullscreen yet.

use std::os::fd::OwnedFd;
use std::process::Stdio;

use smithay::{
    desktop::Window,
    input::keyboard::KeyboardTarget,
    reexports::calloop::LoopHandle,
    utils::{Logical, Rectangle, SERIAL_COUNTER},
    wayland::selection::{
        data_device::{clear_data_device_selection, request_data_device_client_selection, set_data_device_selection},
        SelectionTarget,
    },
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        xwm::{Reorder, ResizeEdge as XEdge, XwmId},
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
    },
};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;

use crate::state::{Den, Selection};

/// Starts Xwayland; X11 apps Den starts get DISPLAY once this returns.
pub fn start(handle: &LoopHandle<'static, Den>, state: &mut Den) {
    let spawned = XWayland::spawn(&state.display_handle, None, std::iter::empty::<(String, String)>(), true, Stdio::null(), Stdio::null(), |_| ());
    let (xwayland, client) = match spawned {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!("no X11 apps: Xwayland did not start: {e}");
            return;
        }
    };
    state.xdisplay = Some(xwayland.display_number());
    let h = handle.clone();
    let inserted = handle.insert_source(xwayland, move |event, _, state| match event {
        XWaylandEvent::Ready { x11_socket, .. } => match X11Wm::start_wm(h.clone(), x11_socket, client.clone()) {
            Ok(wm) => state.xwm = Some(wm),
            Err(e) => tracing::warn!("no X11 window manager: {e}"),
        },
        XWaylandEvent::Error => tracing::warn!("Xwayland stopped during startup"),
    });
    if let Err(e) = inserted {
        tracing::warn!("could not watch Xwayland: {e}");
    }
}

impl Den {
    fn x_window(&self, surface: &X11Surface) -> Option<Window> {
        let is = |w: &Window| w.x11_surface() == Some(surface);
        self.space.elements().find(|w| is(w)).or_else(|| self.hidden.iter().map(|h| &h.window).find(|w| is(w))).cloned()
    }

    /// Tells X where Den put its windows, so their menus open in the right place.
    pub fn sync_x11(&mut self) {
        for w in self.space.elements() {
            let (Some(x), Some(loc)) = (w.x11_surface(), self.space.element_location(w)) else { continue };
            let geo = x.geometry();
            if geo.loc != loc {
                let _ = x.configure(Rectangle::new(loc, geo.size));
            }
        }
    }

    /// Keyboard focus for an X11 window: X's own input focus, on top of the Wayland one.
    pub fn focus_x11(&mut self, x: &X11Surface) {
        if let Some(wm) = self.xwm.as_mut() {
            let _ = wm.raise_window(x);
        }
        let seat = self.seat.clone();
        KeyboardTarget::enter(x, &seat, self, Vec::new(), SERIAL_COUNTER.next_serial());
    }

    /// The X11 menus and tooltips (override-redirect) on top, front first, for drawing and clicks.
    pub fn x_overlays(&self) -> impl Iterator<Item = &X11Surface> {
        self.x_overlays.iter().rev()
    }
}

impl XWaylandShellHandler for Den {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }
}

impl XwmHandler for Den {
    fn xwm_state(&mut self, _: XwmId) -> &mut X11Wm {
        self.xwm.as_mut().expect("X11 window manager running")
    }

    fn new_window(&mut self, _: XwmId, _: X11Surface) {}
    fn new_override_redirect_window(&mut self, _: XwmId, _: X11Surface) {}

    /// A new X11 window: centred in the free area like Wayland ones, then focused.
    fn map_window_request(&mut self, _: XwmId, x: X11Surface) {
        if x.set_mapped(true).is_err() {
            return;
        }
        let window = Window::new_x11_window(x.clone());
        let zone = self.zone(&self.output());
        let bar = if crate::deco::is_ssd(&window) { crate::deco::TITLE_H } else { 0 };
        let size = x.geometry().size;
        let fit: smithay::utils::Size<i32, Logical> = (size.w.min(zone.size.w), size.h.min(zone.size.h - bar)).into();
        let loc: smithay::utils::Point<i32, Logical> = (zone.loc.x + (zone.size.w - fit.w) / 2, zone.loc.y + bar + (zone.size.h - bar - fit.h) / 2).into();
        let _ = x.configure(Rectangle::new(loc, fit));
        self.space.map_element(window.clone(), loc, true);
        self.animate(&window, crate::anim::Kind::Open);
        self.focus(Some(&window));
    }

    fn mapped_override_redirect_window(&mut self, _: XwmId, x: X11Surface) {
        self.x_overlays.retain(|o| *o != x);
        self.x_overlays.push(x);
    }

    fn unmapped_window(&mut self, _: XwmId, x: X11Surface) {
        self.x_overlays.retain(|o| *o != x);
        if let Some(window) = self.x_window(&x) {
            self.space.unmap_elem(&window);
            self.hidden.retain(|h| h.window != window);
            if self.seat.get_keyboard().and_then(|k| k.current_focus()) == x.wl_surface() {
                let next = self.space.elements().last().cloned();
                self.focus(next.as_ref());
            }
        }
        if !x.is_override_redirect() {
            let _ = x.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, xwm: XwmId, x: X11Surface) {
        self.unmapped_window(xwm, x);
    }

    /// Before mapping an app may size and place itself; after, Den keeps the place and allows the size.
    fn configure_request(&mut self, _: XwmId, x: X11Surface, nx: Option<i32>, ny: Option<i32>, w: Option<u32>, h: Option<u32>, _: Option<Reorder>) {
        let mut geo = x.geometry();
        let managed = self.x_window(&x).is_some();
        if !managed {
            geo.loc = (nx.unwrap_or(geo.loc.x), ny.unwrap_or(geo.loc.y)).into();
        }
        if !x.is_maximized() {
            geo.size = (w.map_or(geo.size.w, |w| w as i32), h.map_or(geo.size.h, |h| h as i32)).into();
        }
        let _ = x.configure(geo);
    }

    fn configure_notify(&mut self, _: XwmId, _: X11Surface, _: Rectangle<i32, Logical>, _: Option<smithay::xwayland::xwm::X11Window>) {}

    fn maximize_request(&mut self, _: XwmId, x: X11Surface) {
        if let Some(window) = self.x_window(&x).filter(|_| !x.is_maximized()) {
            self.toggle_maximize(&window);
        }
    }

    fn unmaximize_request(&mut self, _: XwmId, x: X11Surface) {
        if let Some(window) = self.x_window(&x).filter(|_| x.is_maximized()) {
            self.toggle_maximize(&window);
        }
    }

    fn fullscreen_request(&mut self, xwm: XwmId, x: X11Surface) {
        self.maximize_request(xwm, x);
    }

    fn unfullscreen_request(&mut self, xwm: XwmId, x: X11Surface) {
        self.unmaximize_request(xwm, x);
    }

    fn minimize_request(&mut self, _: XwmId, x: X11Surface) {
        if let Some(window) = self.x_window(&x).filter(|w| self.space.elements().any(|e| e == w)) {
            self.minimize(&window);
        }
    }

    fn move_request(&mut self, _: XwmId, x: X11Surface, _button: u32) {
        let Some(window) = self.x_window(&x) else { return };
        let pointer = self.seat.get_pointer().expect("pointer");
        let loc = self.space.element_location(&window).unwrap_or_default();
        self.moving = Some((window, pointer.current_location() - loc.to_f64()));
    }

    fn resize_request(&mut self, _: XwmId, x: X11Surface, _button: u32, edge: XEdge) {
        let Some(window) = self.x_window(&x) else { return };
        let edges = match edge {
            XEdge::Top => ResizeEdge::Top,
            XEdge::Bottom => ResizeEdge::Bottom,
            XEdge::Left => ResizeEdge::Left,
            XEdge::Right => ResizeEdge::Right,
            XEdge::TopLeft => ResizeEdge::TopLeft,
            XEdge::TopRight => ResizeEdge::TopRight,
            XEdge::BottomLeft => ResizeEdge::BottomLeft,
            XEdge::BottomRight => ResizeEdge::BottomRight,
        };
        let pos = self.seat.get_pointer().expect("pointer").current_location();
        self.start_resize(&window, edges, pos);
    }

    // Clipboard, X to Wayland: an X app copied; Wayland apps paste through Den, which asks X.
    fn allow_selection_access(&mut self, _: XwmId, _: SelectionTarget) -> bool {
        true
    }

    fn new_selection(&mut self, _: XwmId, target: SelectionTarget, mime_types: Vec<String>) {
        if target == SelectionTarget::Clipboard {
            set_data_device_selection(&self.display_handle, &self.seat, mime_types, Selection::X11);
        }
    }

    fn cleared_selection(&mut self, _: XwmId, target: SelectionTarget) {
        if target == SelectionTarget::Clipboard {
            clear_data_device_selection(&self.display_handle, &self.seat);
        }
    }

    // Wayland to X: an X app pastes what a Wayland app copied.
    fn send_selection(&mut self, _: XwmId, target: SelectionTarget, mime_type: String, fd: OwnedFd) {
        if target == SelectionTarget::Clipboard {
            if let Err(e) = request_data_device_client_selection(&self.seat, mime_type, fd) {
                tracing::debug!("no clipboard for X: {e:?}");
            }
        }
    }
}

smithay::delegate_xwayland_shell!(Den);
