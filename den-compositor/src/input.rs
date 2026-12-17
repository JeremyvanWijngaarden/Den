//! Keyboard and pointer handling, title bar interaction and key bindings.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent, KeyState,
        KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
    },
    input::{
        keyboard::{keysyms, FilterResult},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    utils::SERIAL_COUNTER,
};

use crate::{
    deco::{self, Hit},
    state::Den,
};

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
                    self.space.map_element(window, (pos - grab).to_i32_round(), true);
                }
                let under = self.surface_under(pos);
                let pointer = self.seat.get_pointer().expect("pointer");
                pointer.motion(self, under, &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time: event.time_msec() });
                pointer.frame(self);
            }

            InputEvent::PointerButton { event } => {
                let pointer = self.seat.get_pointer().expect("pointer");
                let state = event.state();
                if state == ButtonState::Released {
                    self.moving = None;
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

    /// Mouse press: title bar buttons, start a drag, or focus what was clicked.
    fn press(&mut self, pos: smithay::utils::Point<f64, smithay::utils::Logical>) {
        // Title bars first, top to bottom; a window body above a bar blocks it.
        for window in self.space.elements().rev().cloned().collect::<Vec<_>>() {
            let Some(loc) = self.space.element_location(&window) else { continue };
            if deco::is_ssd(&window) {
                if let Some(hit) = deco::hit(&window, loc, pos) {
                    self.focus(Some(&window));
                    match hit {
                        Hit::Close => window.toplevel().expect("wayland window").send_close(),
                        Hit::Maximize => self.toggle_maximize(&window),
                        // shortcut: minimise does nothing until the dock can restore windows.
                        Hit::Minimize => {}
                        Hit::Bar => self.moving = Some((window.clone(), pos - loc.to_f64())),
                    }
                    return;
                }
            }
            if self.space.element_bbox(&window).is_some_and(|b| b.to_f64().contains(pos)) {
                break;
            }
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
