//! Window management: workspaces, minimising, interactive resize and first placement.

use smithay::{
    desktop::Window,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::{self, ResizeEdge},
    utils::{Logical, Point, Size},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

use crate::{
    deco::{self, TITLE_H},
    state::{window_id, Den},
};

const MIN_SIZE: (i32, i32) = (240, 120);

/// A window that is not in the space: on another workspace, or minimised.
pub struct Hidden {
    pub window: Window,
    pub workspace: usize,
    pub loc: Point<i32, Logical>,
    pub minimized: bool,
}

/// An interactive resize, from the moment the pointer grabs an edge until the client's last commit.
pub struct Resize {
    window: Window,
    edges: u32,
    start_pos: Point<f64, Logical>,
    start_loc: Point<i32, Logical>,
    start_size: Size<i32, Logical>,
    released: bool,
}

// xdg_toplevel resize edges are bit flags.
const TOP: u32 = 1;
const BOTTOM: u32 = 2;
const LEFT: u32 = 4;
const RIGHT: u32 = 8;

/// Marks windows that already got their first position.
struct Placed;

/// (app_id, title) of a window.
pub fn toplevel_info(window: &Window) -> Option<(String, String)> {
    if let Some(x) = window.x11_surface() {
        return Some((x.class(), x.title()));
    }
    with_states(window.toplevel()?.wl_surface(), |s| {
        let data = s.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
        Some((data.app_id.clone().unwrap_or_default(), data.title.clone().unwrap_or_default()))
    })
}

/// Asks a window (Wayland or X11) to close.
pub fn close(window: &Window) {
    if let Some(t) = window.toplevel() {
        t.send_close();
    } else if let Some(x) = window.x11_surface() {
        let _ = x.close();
    }
}

/// New size for a resize that started at `start` and has moved by `delta`.
fn resized(start: Size<i32, Logical>, edges: u32, delta: Point<f64, Logical>) -> Size<i32, Logical> {
    let (dx, dy) = (delta.x.round() as i32, delta.y.round() as i32);
    let mut w = start.w;
    let mut h = start.h;
    if edges & LEFT != 0 {
        w -= dx;
    }
    if edges & RIGHT != 0 {
        w += dx;
    }
    if edges & TOP != 0 {
        h -= dy;
    }
    if edges & BOTTOM != 0 {
        h += dy;
    }
    (w.max(MIN_SIZE.0), h.max(MIN_SIZE.1)).into()
}

impl Den {
    pub fn focus_top(&mut self) {
        let top = self.space.elements().last().cloned();
        self.focus(top.as_ref());
    }

    pub fn hide(&mut self, window: &Window, workspace: usize, minimized: bool) {
        let loc = self.space.element_location(window).unwrap_or_default();
        self.space.unmap_elem(window);
        self.hidden.push(Hidden { window: window.clone(), workspace, loc, minimized });
    }

    /// Hides the current workspace's windows and shows workspace `n`'s, keeping their stacking.
    /// After a screen is unplugged: windows whose centre is on no screen move to the primary one.
    pub fn rescue_offscreen(&mut self) {
        let home = self.zone(&self.output()).loc;
        let lost = |den: &Self, w: &Window, loc: Point<i32, Logical>| {
            den.output_at(loc.to_f64() + w.geometry().size.to_f64().downscale(2.0).to_point()).is_none()
        };
        for w in self.space.elements().cloned().collect::<Vec<_>>() {
            if self.space.element_location(&w).is_some_and(|loc| lost(self, &w, loc)) {
                self.space.map_element(w, home, false);
            }
        }
        let moved: Vec<bool> = self.hidden.iter().map(|h| lost(self, &h.window, h.loc)).collect();
        for (h, lost) in self.hidden.iter_mut().zip(moved) {
            if lost {
                h.loc = home;
            }
        }
    }

    pub fn switch_workspace(&mut self, n: usize) {
        if n == self.workspace || n >= self.workspaces() {
            return;
        }
        let outgoing: Vec<(Window, Point<i32, Logical>)> =
            self.space.elements().filter_map(|w| Some((w.clone(), self.space.element_location(w)?))).collect();
        for (w, _) in &outgoing {
            self.hide(w, self.workspace, false);
        }
        self.anims.clear(); // a half-minimised window just stays on its workspace
        let dir = if n > self.workspace { 1.0 } else { -1.0 };
        let width = self.space.output_geometry(&self.output()).map_or(0.0, |g| g.size.w as f64);
        if !self.reduce_motion && self.animations() {
            self.slide = Some(crate::anim::Slide { timer: crate::anim::Timer::new(280.0), dir, width, outgoing });
        }
        self.workspace = n;
        let (show, keep): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.hidden).into_iter().partition(|h| h.workspace == n && !h.minimized);
        self.hidden = keep;
        for h in show {
            self.space.map_element(h.window, h.loc, false);
        }
        self.focus_top();
    }

    pub fn move_to_workspace(&mut self, window: &Window, n: usize) {
        if n != self.workspace && n < self.workspaces() {
            self.hide(window, n, false);
            self.focus_top();
        }
    }

    /// Shrinks the window into the dock; `tick_anims` hides it when that is done.
    pub fn minimize(&mut self, window: &Window) {
        self.animate(window, crate::anim::Kind::Minimize { workspace: self.workspace });
        let next = self.space.elements().rev().find(|w| self.anim_for(w).is_none_or(|a| matches!(a.kind, crate::anim::Kind::Open))).cloned();
        self.focus(next.as_ref());
    }

    /// The window menu commands act on: the focused one, else the top one.
    pub fn target_window(&self) -> Option<Window> {
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        focus.and_then(|s| self.window_for(&s)).or_else(|| self.space.elements().last().cloned())
    }

    /// Ctrl+`key` into the focused window, as if typed (Wijzig: undo, cut, copy, paste, select all).
    // shortcut: physical US key positions, so on AZERTY Ctrl+A lands on Q; map through the keymap when that matters.
    pub fn press_ctrl(&mut self, key: char) {
        let code = match key {
            'z' => 44,
            'x' => 45,
            'c' => 46,
            'v' => 47,
            'a' => 30,
            _ => return, // IPC input
        };
        let Some(window) = self.target_window() else { return };
        self.focus(Some(&window));
        const CTRL: u32 = 29;
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        let time = self.start_time.elapsed().as_millis() as u32;
        // evdev codes; xkb counts from 8.
        use smithay::backend::input::KeyState;
        // A held Super (keyboard.style = mac) is let go around it, so the app sees Ctrl+key and not Super+Ctrl+key.
        let supers: Vec<u32> = keyboard.pressed_keys().into_iter().map(|k| k.raw() - 8).filter(|k| matches!(k, 125 | 126)).collect();
        let keys = supers.iter().map(|k| (*k, KeyState::Released))
            .chain([(CTRL, KeyState::Pressed), (code, KeyState::Pressed), (code, KeyState::Released), (CTRL, KeyState::Released)])
            .chain(supers.iter().map(|k| (*k, KeyState::Pressed)));
        for (code, state) in keys.collect::<Vec<_>>() {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            keyboard.input::<(), _>(self, (code + 8).into(), state, serial, time, |_, _, _| smithay::input::keyboard::FilterResult::Forward);
        }
    }

    /// Fades the window out; `tick_anims` asks the app to close when that is done.
    // shortcut: only closes Den starts (Super+Q, the ✕) animate; an app quitting itself vanishes at once. Snapshot the window's last frame to animate those too.
    pub fn close_window(&mut self, window: &Window) {
        self.animate(window, crate::anim::Kind::Close);
    }

    /// Brings a window forward by id: un-minimises it and switches to its workspace if needed.
    pub fn activate(&mut self, id: u32) {
        self.anims.retain(|a| window_id(&a.window) != id); // e.g. stop a minimise half-way
        if let Some(i) = self.hidden.iter().position(|h| window_id(&h.window) == id) {
            self.hidden[i].minimized = false;
            if self.hidden[i].workspace == self.workspace {
                let h = self.hidden.remove(i);
                self.space.map_element(h.window.clone(), h.loc, false);
                self.animate(&h.window, crate::anim::Kind::Open);
            } else {
                self.switch_workspace(self.hidden[i].workspace);
            }
        }
        let window = self.space.elements().find(|w| window_id(w) == id).cloned();
        if let Some(w) = window {
            self.focus(Some(&w));
        }
    }

    pub fn start_resize(&mut self, window: &Window, edges: ResizeEdge, pos: Point<f64, Logical>) {
        if let Some(toplevel) = window.toplevel() {
            if toplevel.current_state().states.contains(xdg_toplevel::State::Maximized) {
                return;
            }
            toplevel.with_pending_state(|s| s.states.set(xdg_toplevel::State::Resizing));
            toplevel.send_pending_configure();
        } else if window.x11_surface().is_none_or(|x| x.is_maximized()) {
            return;
        }
        self.resizing = Some(Resize {
            window: window.clone(),
            edges: u32::from(edges),
            start_pos: pos,
            start_loc: self.space.element_location(window).unwrap_or_default(),
            start_size: window.geometry().size,
            released: false,
        });
    }

    pub fn resize_motion(&mut self, pos: Point<f64, Logical>) {
        let Some(r) = self.resizing.as_ref().filter(|r| !r.released) else { return };
        let size = resized(r.start_size, r.edges, pos - r.start_pos);
        if let Some(toplevel) = r.window.toplevel() {
            toplevel.with_pending_state(|s| s.size = Some(size));
            toplevel.send_pending_configure();
        } else if let Some(x) = r.window.x11_surface() {
            let _ = x.configure(smithay::utils::Rectangle::new(x.geometry().loc, size));
        }
    }

    pub fn end_resize(&mut self) {
        let Some(r) = self.resizing.as_mut() else { return };
        r.released = true;
        if let Some(toplevel) = r.window.toplevel() {
            toplevel.with_pending_state(|s| s.states.unset(xdg_toplevel::State::Resizing));
            toplevel.send_pending_configure();
        }
    }

    pub fn is_resizing(&self) -> bool {
        self.resizing.as_ref().is_some_and(|r| !r.released)
    }

    /// On commit: keep the edge opposite the grabbed one still, since the new size only lands now.
    pub fn resize_commit(&mut self, window: &Window) {
        let Some(r) = self.resizing.as_ref().filter(|r| &r.window == window) else { return };
        let size = window.geometry().size;
        let mut loc = r.start_loc;
        if r.edges & LEFT != 0 {
            loc.x += r.start_size.w - size.w;
        }
        if r.edges & TOP != 0 {
            loc.y += r.start_size.h - size.h;
        }
        let done = r.released;
        if self.space.element_location(window).is_some() {
            self.space.map_element(window.clone(), loc, false);
        }
        if done {
            self.resizing = None;
        }
    }

    /// `loc` moved down if needed so the window's title bar stays below the bar and reachable.
    pub fn keep_bar_visible(&self, window: &Window, loc: Point<i32, Logical>) -> Point<i32, Logical> {
        let centre = loc.to_f64() + window.geometry().size.to_f64().downscale(2.0).to_point();
        let zone = self.zone(&self.output_at(centre).unwrap_or_else(|| self.output()));
        let top = zone.loc.y + if deco::is_ssd(window) { TITLE_H } else { 0 };
        (loc.x, loc.y.max(top)).into()
    }

    /// On commit: a window that switched to server-side decorations after it was placed may
    /// now have its title bar under the top bar.
    pub fn fix_bar_overlap(&mut self, window: &Window) {
        let Some(loc) = self.space.element_location(window) else { return };
        let fixed = self.keep_bar_visible(window, loc);
        if fixed != loc && self.moving.is_none() {
            self.space.map_element(window.clone(), fixed, false);
        }
    }

    /// On a window's first commit with a size: shrink it to fit the free area, then centre it,
    /// stepping each further window a little so they don't stack exactly.
    pub fn place_new(&mut self, window: &Window) {
        let Some(toplevel) = window.toplevel() else { return };
        let size = window.geometry().size;
        if size.w <= 0 || size.h <= 0 || !window.user_data().insert_if_missing(|| Placed) {
            return;
        }
        if toplevel.current_state().states.contains(xdg_toplevel::State::Maximized) {
            return;
        }
        let zone = self.zone(&self.output_for_window(window));
        let bar = if deco::is_ssd(window) { TITLE_H } else { 0 };
        let room: Size<i32, Logical> = (zone.size.w, zone.size.h - bar).into();
        let fit: Size<i32, Logical> = (size.w.min(room.w), size.h.min(room.h)).into();
        if fit != size {
            toplevel.with_pending_state(|s| s.size = Some(fit));
            toplevel.send_pending_configure();
        }
        let step = (self.space.elements().filter(|w| *w != window).count() % 6) as i32 * 32;
        let x = (zone.loc.x + (room.w - fit.w) / 2 + step).min(zone.loc.x + room.w - fit.w);
        let y = (zone.loc.y + bar + (room.h - fit.h) / 2 + step).min(zone.loc.y + bar + room.h - fit.h);
        self.space.map_element(window.clone(), (x, y), false);
        self.animate(window, crate::anim::Kind::Open);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_math() {
        let start: Size<i32, Logical> = (800, 600).into();
        assert_eq!(resized(start, RIGHT | BOTTOM, (50.0, 20.0).into()), (850, 620).into());
        assert_eq!(resized(start, LEFT, (50.0, 20.0).into()), (750, 600).into());
        assert_eq!(resized(start, TOP | LEFT, (-10.0, -30.0).into()), (810, 630).into());
        assert_eq!(resized(start, LEFT, (2000.0, 0.0).into()), (MIN_SIZE.0, 600).into());
        assert_eq!(u32::from(ResizeEdge::TopLeft), TOP | LEFT, "protocol edges are bit flags");
    }
}
