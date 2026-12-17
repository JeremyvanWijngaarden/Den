//! Keyboard and pointer handling, title bar interaction and key bindings.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, PointerMotionEvent, AxisSource, ButtonState, Event, GestureBeginEvent, GestureEndEvent,
        GesturePinchUpdateEvent, GestureSwipeUpdateEvent, InputBackend, InputEvent, KeyState, KeyboardKeyEvent, PointerAxisEvent,
        PointerButtonEvent,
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
    Switch { backwards: bool },
    SwitchDone,
    SwitchCancel,
    Overview,
    CloseOverview,
    Lock,
    Vt(i32),
    Screenshot,
    /// keyboard.style = mac: Super+key acts as Ctrl+key.
    Ctrl(char),
}

fn osd_command(sym: u32) -> Option<&'static str> {
    Some(match sym {
        keysyms::KEY_XF86AudioRaiseVolume => "den-shell --osd volume-up",
        keysyms::KEY_XF86AudioLowerVolume => "den-shell --osd volume-down",
        keysyms::KEY_XF86AudioMute => "den-shell --osd volume-mute",
        keysyms::KEY_XF86MonBrightnessUp => "den-shell --osd brightness-up",
        keysyms::KEY_XF86MonBrightnessDown => "den-shell --osd brightness-down",
        keysyms::KEY_XF86KbdBrightnessUp => "den-shell --osd keyboard-up",
        keysyms::KEY_XF86KbdBrightnessDown => "den-shell --osd keyboard-down",
        _ => return None,
    })
}

impl Den {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        self.dirty = true;
        self.input_seen();
        match event {
            InputEvent::Keyboard { event } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time_msec(&event);
                let pressed = event.state() == KeyState::Pressed;
                let keyboard = self.seat.get_keyboard().expect("keyboard");
                if self.is_locked() && pressed {
                    // Restarts the lock screen if it died; otherwise a no-op.
                    self.lock_session();
                }
                let action = keyboard.input(self, event.key_code(), event.state(), serial, time, |den, mods, key| {
                    // Ctrl+Alt+F1..F12 arrive as these keysyms; allowed even while locked (other VTs log in on their own).
                    let sym = key.modified_sym().raw();
                    if pressed && (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&sym) {
                        return FilterResult::Intercept(Some(Action::Vt((sym - keysyms::KEY_XF86Switch_VT_1 + 1) as i32)));
                    }
                    // Volume and brightness keys work everywhere, also on the lock screen; the shell shows the OSD.
                    // shortcut: one step per press, no key repeat; repeat in Den if holding a key should keep going.
                    if let Some(osd) = osd_command(sym) {
                        return FilterResult::Intercept(pressed.then_some(Action::Spawn(osd)));
                    }
                    if den.is_locked() {
                        return FilterResult::Forward;
                    }
                    let raw = key.raw_syms().first().map_or(0, |k| k.raw());
                    let tab = matches!(raw, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab);
                    if den.switcher.is_some() {
                        // While Alt+Tab is up every key is ours; letting go of Alt picks the window.
                        return FilterResult::Intercept(if !mods.alt {
                            Some(Action::SwitchDone)
                        } else if pressed && tab {
                            Some(Action::Switch { backwards: mods.shift })
                        } else if pressed && raw == keysyms::KEY_Escape {
                            Some(Action::SwitchCancel)
                        } else {
                            None
                        });
                    }
                    if pressed && tab && mods.alt && !mods.logo {
                        return FilterResult::Intercept(Some(Action::Switch { backwards: mods.shift }));
                    }
                    if pressed && tab && mods.logo {
                        return FilterResult::Intercept(Some(Action::Overview));
                    }
                    if pressed && den.overview_open() && raw == keysyms::KEY_Escape {
                        return FilterResult::Intercept(Some(Action::CloseOverview));
                    }
                    // Print: pick an area in the shell; Shift+Print: the whole screen at once.
                    if raw == keysyms::KEY_Print {
                        return FilterResult::Intercept(pressed.then_some(if mods.shift { Action::Screenshot } else { Action::Spawn("den-shell --shot") }));
                    }
                    if !(pressed && mods.logo) {
                        return FilterResult::Forward;
                    }
                    if den.settings.str("keyboard.style", "mac") == "mac" && !(mods.ctrl || mods.alt || mods.shift) {
                        let ctrl = match raw {
                            keysyms::KEY_z => Some('z'),
                            keysyms::KEY_x => Some('x'),
                            keysyms::KEY_c => Some('c'),
                            keysyms::KEY_v => Some('v'),
                            keysyms::KEY_a => Some('a'),
                            _ => None,
                        };
                        if let Some(c) = ctrl {
                            return FilterResult::Intercept(Some(Action::Ctrl(c)));
                        }
                    }
                    // Digits by their unshifted key, so Super+Shift+1 still reads as 1.
                    if (keysyms::KEY_1..keysyms::KEY_1 + den.workspaces() as u32).contains(&raw) {
                        let n = (raw - keysyms::KEY_1) as usize;
                        return FilterResult::Intercept(Some(if mods.shift { Action::MoveTo(n) } else { Action::Workspace(n) }));
                    }
                    match key.modified_sym().raw() {
                        keysyms::KEY_Return => FilterResult::Intercept(Some(Action::Spawn("kitty"))),
                        keysyms::KEY_space => FilterResult::Intercept(Some(Action::Spawn("den-shell --launcher"))),
                        keysyms::KEY_q => FilterResult::Intercept(Some(Action::CloseFocused)),
                        // Super+Shift+L too: nested in KDE, the host takes Super+L for its own lock.
                        keysyms::KEY_l | keysyms::KEY_L => FilterResult::Intercept(Some(Action::Lock)),
                        keysyms::KEY_Escape => FilterResult::Intercept(Some(Action::Quit)),
                        _ => FilterResult::Forward,
                    }
                });
                match action.flatten() {
                    Some(Action::Switch { backwards }) => self.switcher_step(backwards),
                    Some(Action::SwitchDone) => self.switcher_finish(),
                    Some(Action::SwitchCancel) => self.switcher_cancel(),
                    Some(Action::Overview) => self.toggle_overview(),
                    Some(Action::Lock) => self.lock_session(),
                    Some(Action::Vt(n)) => {
                        if let Some(session) = &mut self.session {
                            if let Err(e) = smithay::backend::session::Session::change_vt(session, n) {
                                tracing::warn!("could not switch to VT {n}: {e}");
                            }
                        }
                    }
                    Some(Action::CloseOverview) => self.toggle_overview(),
                    Some(Action::Spawn(cmd)) => self.spawn(cmd),
                    Some(Action::Screenshot) => self.screenshot(None),
                    Some(Action::Ctrl(c)) => self.press_ctrl(c),
                    Some(Action::Workspace(n)) => self.switch_workspace(n),
                    Some(Action::MoveTo(n)) => {
                        if let Some(w) = keyboard.current_focus().and_then(|s| self.window_for(&s)) {
                            self.move_to_workspace(&w, n);
                        }
                    }
                    Some(Action::CloseFocused) => {
                        if let Some(w) = keyboard.current_focus().and_then(|s| self.window_for(&s)) {
                            self.close_window(&w);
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
                self.pointer_moved(pos, event.time_msec());
            }

            // libinput (DRM session): relative motion; it may cross onto a neighbouring screen, else stays on this one.
            InputEvent::PointerMotion { event } => {
                let pointer = self.seat.get_pointer().expect("pointer");
                let mut pos = pointer.current_location() + event.delta();
                let output = self.output_at(pos).unwrap_or_else(|| self.pointer_output());
                let Some(geo) = self.space.output_geometry(&output) else { return };
                pos.x = pos.x.clamp(geo.loc.x as f64, (geo.loc.x + geo.size.w - 1) as f64);
                pos.y = pos.y.clamp(geo.loc.y as f64, (geo.loc.y + geo.size.h - 1) as f64);
                self.pointer_moved(pos, event.time_msec());
            }

            InputEvent::PointerButton { event } => {
                let pointer = self.seat.get_pointer().expect("pointer");
                let state = event.state();
                if self.is_locked() {
                    // Straight to the lock screen; no title bars, layers or Den UI.
                    self.focus_lock_surface();
                    pointer.button(self, &ButtonEvent { button: event.button_code(), state, serial: SERIAL_COUNTER.next_serial(), time: event.time_msec() });
                    pointer.frame(self);
                    return;
                }
                if self.overview_open() {
                    let pos = pointer.current_location();
                    match state {
                        ButtonState::Pressed => self.overview_press(pos),
                        ButtonState::Released => self.overview_release(pos),
                    }
                    return;
                }
                if state == ButtonState::Released {
                    self.moving = None;
                    self.end_resize();
                } else {
                    self.dismiss_popups(pointer.current_location());
                    if !pointer.is_grabbed() {
                        self.press(pointer.current_location());
                    }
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

            InputEvent::GestureSwipeBegin { event } => {
                self.gesture = Some(crate::settings::Gesture { fingers: event.fingers(), pinch: false, delta: Point::default(), scale: 1.0 });
            }
            InputEvent::GestureSwipeUpdate { event } => {
                if let Some(g) = &mut self.gesture {
                    g.delta += event.delta();
                }
            }
            InputEvent::GesturePinchBegin { event } => {
                self.gesture = Some(crate::settings::Gesture { fingers: event.fingers(), pinch: true, delta: Point::default(), scale: 1.0 });
            }
            InputEvent::GesturePinchUpdate { event } => {
                if let Some(g) = &mut self.gesture {
                    g.delta += event.delta();
                    g.scale = event.scale();
                }
            }
            InputEvent::GestureSwipeEnd { event } => {
                if let Some(g) = self.gesture.take().filter(|_| !event.cancelled()) {
                    self.gesture_done(g);
                }
            }
            InputEvent::GesturePinchEnd { event } => {
                if let Some(g) = self.gesture.take().filter(|_| !event.cancelled()) {
                    self.gesture_done(g);
                }
            }

            _ => {}
        }
    }

    fn pointer_moved(&mut self, pos: Point<f64, Logical>, time: u32) {
        if self.is_locked() {
            self.cursor_override = None;
            let under = self.surface_under(pos);
            let pointer = self.seat.get_pointer().expect("pointer");
            pointer.motion(self, under, &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time });
            pointer.frame(self);
            return;
        }
        self.hot_corner(pos);
        if self.overview_open() {
            self.overview_motion(pos);
            self.cursor_override = Some(CursorIcon::Default);
            let pointer = self.seat.get_pointer().expect("pointer");
            pointer.motion(self, None, &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time });
            pointer.frame(self);
            return;
        }
        if let Some((window, grab)) = self.moving.clone() {
            let loc = self.keep_bar_visible(&window, (pos - grab).to_i32_round());
            self.space.map_element(window, loc, true);
        }
        self.resize_motion(pos);
        let under = self.surface_under(pos);
        self.cursor_override = self.our_cursor(pos, under.is_some());
        let pointer = self.seat.get_pointer().expect("pointer");
        pointer.motion(self, under, &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time });
        pointer.frame(self);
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
    /// A press outside every grabbing menu closes them all, as clicking away from a menu does.
    fn dismiss_popups(&mut self, pos: Point<f64, Logical>) {
        self.grabbed.retain(|p| p.alive());
        let under = self.surface_under(pos).map(|(s, _)| s);
        if under.is_some_and(|s| self.grabbed.iter().any(|p| *p.wl_surface() == s)) {
            return;
        }
        for popup in self.grabbed.drain(..) {
            popup.send_popup_done();
        }
    }

    fn press(&mut self, pos: Point<f64, Logical>) {
        if let Some((window, loc, hit)) = self.frame_hit(pos) {
            self.focus(Some(&window));
            match hit {
                FrameHit::Edge(edge) => {
                    self.cursor_override = Some(edge_cursor(edge));
                    self.start_resize(&window, edge, pos);
                }
                FrameHit::Bar(Hit::Close) => self.close_window(&window),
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
