//! Keyboard and pointer handling, title bar interaction and key bindings.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent, KeyState,
        KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
    },
    desktop::Window,
    input::{
        keyboard::{keysyms, FilterResult},
        pointer::{AxisFrame, ButtonEvent, CursorIcon, MotionEvent},
    },
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge,
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::shell::wlr_layer::Layer,
};

use crate::{
    deco::{self, Hit},
    state::Den,
};

/// What a pointer is on, outside a window's own surfaces.
enum FrameHit {
    Edge(ResizeEdge),
    Bar(Hit),
}

fn edge_cursor(edge: ResizeEdge) -> CursorIcon {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorIcon::NsResize,
        ResizeEdge::Left | ResizeEdge::Right => CursorIcon::EwResize,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorIcon::NwseResize,
        _ => CursorIcon::NeswResize,
    }
}

enum Action {
    Spawn(&'static str),
    CloseFocused,
    Workspace(usize),
    MoveTo(usize),
    Quit,
}

impl Den {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        match event {
            InputEvent::Keyboard { event } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time_msec(&event);
                let pressed = event.state() == KeyState::Pressed;
                let keyboard = self.seat.get_keyboard().expect("keyboard");
                let action = keyboard.input(self, event.key_code(), event.state(), serial, time, |_, mods, key| {
                    if !(pressed && mods.logo) {
                        return FilterResult::Forward;
                    }
                    // Digits by their unshifted key, so Super+Shift+1 still reads as 1.
                    let raw = key.raw_syms().first().map_or(0, |k| k.raw());
                    if (keysyms::KEY_1..keysyms::KEY_1 + crate::state::WORKSPACES as u32).contains(&raw) {
                        let n = (raw - keysyms::KEY_1) as usize;
                        return FilterResult::Intercept(if mods.shift { Action::MoveTo(n) } else { Action::Workspace(n) });
                    }
                    match key.modified_sym().raw() {
                        keysyms::KEY_Return => FilterResult::Intercept(Action::Spawn("kitty")),
                        keysyms::KEY_q => FilterResult::Intercept(Action::CloseFocused),
                        keysyms::KEY_Escape => FilterResult::Intercept(Action::Quit),
                        _ => FilterResult::Forward,
                    }
                });
                match action {
                    Some(Action::Spawn(cmd)) => self.spawn(cmd),
                    Some(Action::Workspace(n)) => self.switch_workspace(n),
                    Some(Action::MoveTo(n)) => {
                        if let Some(w) = keyboard.current_focus().and_then(|s| self.window_for(&s)) {
                            self.move_to_workspace(&w, n);
                        }
                    }
                    Some(Action::CloseFocused) => {
                        if let Some(w) = keyboard.current_focus().and_then(|s| self.window_for(&s)) {
                            w.toplevel().expect("wayland window").send_close();
                        }
                    }
                    Some(Action::Quit) => self.loop_signal.stop(),
                    None => {}
                }
            }

            InputEvent::PointerMotionAbsolute { event } => {
                let output = self.output();
                let Some(geo) = self.space.output_geometry(&output) else { return };
                let pos = event.position_transformed(geo.size) + geo.loc.to_f64();
                if let Some((window, grab)) = self.moving.clone() {
                    let loc = self.keep_bar_visible(&window, (pos - grab).to_i32_round());
                    self.space.map_element(window, loc, true);
                }
                self.resize_motion(pos);
                let under = self.surface_under(pos);
                self.cursor_override = self.our_cursor(pos, under.is_some());
                let pointer = self.seat.get_pointer().expect("pointer");
                pointer.motion(self, under, &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time: event.time_msec() });
                pointer.frame(self);
            }

            InputEvent::PointerButton { event } => {
                let pointer = self.seat.get_pointer().expect("pointer");
                let state = event.state();
                if state == ButtonState::Released {
                    self.moving = None;
                    self.end_resize();
                } else if !pointer.is_grabbed() {
                    self.press(pointer.current_location());
                }
                pointer.button(self, &ButtonEvent { button: event.button_code(), state, serial: SERIAL_COUNTER.next_serial(), time: event.time_msec() });
                pointer.frame(self);
            }

            InputEvent::PointerAxis { event } => {
                let source = event.source();
                let mut frame = AxisFrame::new(event.time_msec()).source(source);
                for axis in [Axis::Horizontal, Axis::Vertical] {
                    let amount = event.amount(axis).unwrap_or_else(|| event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0);
                    if amount != 0.0 {
                        frame = frame.value(axis, amount);
                        if let Some(v120) = event.amount_v120(axis) {
                            frame = frame.v120(axis, v120 as i32);
                        }
                    } else if source == AxisSource::Finger {
                        frame = frame.stop(axis);
                    }
                }
                let pointer = self.seat.get_pointer().expect("pointer");
                pointer.axis(self, frame);
                pointer.frame(self);
            }

            _ => {}
        }
    }

    /// Title bar or resize border under `pos`, topmost window first; a window body or a
    /// bar/dock layer above it blocks it.
    fn frame_hit(&self, pos: Point<f64, Logical>) -> Option<(Window, Point<i32, Logical>, FrameHit)> {
        let over_layer = self
            .surface_under(pos)
            .and_then(|(s, _)| self.layer_for(&s))
            .is_some_and(|l| matches!(l.layer(), Layer::Top | Layer::Overlay));
        if over_layer {
            return None;
        }
        for window in self.space.elements().rev() {
            let Some(loc) = self.space.element_location(window) else { continue };
            if deco::is_ssd(window) {
                if let Some(edge) = deco::edge_at(deco::frame_rect(window, loc), pos) {
                    return Some((window.clone(), loc, FrameHit::Edge(edge)));
                }
                if let Some(hit) = deco::hit(window, loc, pos) {
                    return Some((window.clone(), loc, FrameHit::Bar(hit)));
                }
            }
            if self.space.element_bbox(window).is_some_and(|b| b.to_f64().contains(pos)) {
                return None;
            }
        }
        None
    }

    /// The cursor Den shows itself; None leaves it to the client under the pointer.
    fn our_cursor(&self, pos: Point<f64, Logical>, over_client: bool) -> Option<CursorIcon> {
        if self.is_resizing() {
            return self.cursor_override;
        }
        if self.moving.is_some() {
            return Some(CursorIcon::Grabbing);
        }
        match self.frame_hit(pos) {
            Some((.., FrameHit::Edge(edge))) => Some(edge_cursor(edge)),
            Some(_) => Some(CursorIcon::Default),
            None if !over_client => Some(CursorIcon::Default),
            None => None,
        }
    }

    /// Mouse press: resize borders, title bar buttons, start a drag, or focus what was clicked.
    fn press(&mut self, pos: Point<f64, Logical>) {
        if let Some((window, loc, hit)) = self.frame_hit(pos) {
            self.focus(Some(&window));
            match hit {
                FrameHit::Edge(edge) => {
                    self.cursor_override = Some(edge_cursor(edge));
                    self.start_resize(&window, edge, pos);
                }
                FrameHit::Bar(Hit::Close) => window.toplevel().expect("wayland window").send_close(),
                FrameHit::Bar(Hit::Maximize) => self.toggle_maximize(&window),
                FrameHit::Bar(Hit::Minimize) => self.minimize(&window),
                FrameHit::Bar(Hit::Bar) => self.moving = Some((window.clone(), pos - loc.to_f64())),
            }
            return;
        }

        match self.surface_under(pos) {
            Some((surface, _)) => {
                if let Some(layer) = self.layer_for(&surface) {
                    if layer.can_receive_keyboard_focus() {
                        let keyboard = self.seat.get_keyboard().expect("keyboard");
                        keyboard.set_focus(self, Some(layer.wl_surface().clone()), SERIAL_COUNTER.next_serial());
                    }
                } else if let Some((window, _)) = self.space.element_under(pos).map(|(w, l)| (w.clone(), l)) {
                    self.focus(Some(&window));
                }
            }
            None => self.focus(None),
        }
    }
}
