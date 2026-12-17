//! What Den does with `settings.conf` (see `den_ipc::settings` for every key): loaded once into
//! `Den::settings`, read again on `Command::ReloadSettings`. Also hot corners, touchpad gestures
//! and going idle, which only exist to carry out settings.

use std::time::Instant;

use smithay::utils::{IsAlive, Logical, Point, Rectangle};

use crate::state::Den;

/// A touchpad gesture in progress: fingers, how far it swiped, how far it pinched.
pub struct Gesture {
    pub fingers: u32,
    pub pinch: bool,
    pub delta: Point<f64, Logical>,
    pub scale: f64,
}

/// Swipe travel (libinput's pointer units) and pinch change before a gesture counts.
const SWIPE: f64 = 100.0;
const PINCH: f64 = 0.25;

/// (repeat rate per second, delay in ms) for clients.
pub fn repeat(s: &den_ipc::settings::Settings) -> (i32, i32) {
    (s.num("keyboard.repeat_rate", 25.0, 1.0, 60.0) as i32, s.num("keyboard.repeat_delay", 600.0, 150.0, 1000.0) as i32)
}

/// `#rrggbb` as straight RGBA 0..=1.
pub fn hex_color(s: &str) -> Option<[f32; 4]> {
    let hex = s.strip_prefix('#').filter(|h| h.len() == 6)?;
    let v = u32::from_str_radix(hex, 16).ok()?;
    let c = |shift: u32| ((v >> shift) & 0xff) as f32 / 255.0;
    Some([c(16), c(8), c(0), 1.0])
}

/// The screen corner `pos` is in, as named in `corner.<name>`.
pub fn corner_at(screen: Rectangle<i32, Logical>, pos: Point<f64, Logical>) -> Option<&'static str> {
    // The pointer stops on the screen's last pixel, so 2 px is "in the corner".
    const REACH: f64 = 2.0;
    let left = pos.x < screen.loc.x as f64 + REACH;
    let right = pos.x >= (screen.loc.x + screen.size.w) as f64 - REACH;
    let top = pos.y < screen.loc.y as f64 + REACH;
    let bottom = pos.y >= (screen.loc.y + screen.size.h) as f64 - REACH;
    match (top, bottom, left, right) {
        (true, _, true, _) => Some("top_left"),
        (true, _, _, true) => Some("top_right"),
        (_, true, true, _) => Some("bottom_left"),
        (_, true, _, true) => Some("bottom_right"),
        _ => None,
    }
}

/// The `gesture.*` key a finished gesture stands for, and its direction (+1 next, -1 previous).
fn gesture_key(g: &Gesture) -> Option<(&'static str, i32)> {
    let Point { x, y, .. } = g.delta;
    match (g.pinch, g.fingers) {
        (true, 4) if (g.scale - 1.0).abs() >= PINCH => Some(("gesture.pinch4", 1)),
        // Fingers to the left bring the workspace on the right, as the content follows them.
        (false, 3) if x.abs() > y.abs() && x.abs() >= SWIPE => Some(("gesture.swipe3_side", if x < 0.0 { 1 } else { -1 })),
        (false, 3) if y <= -SWIPE => Some(("gesture.swipe3_up", 1)),
        _ => None,
    }
}

/// 20:00–07:00, when the night light is warm.
pub fn is_night(hour: u32) -> bool {
    !(7..20).contains(&hour)
}

/// The local hour, from `date` (std has no time zones and Den adds no crate for one).
pub fn local_hour() -> Option<u32> {
    let out = std::process::Command::new("date").arg("+%H").output().ok()?;
    String::from_utf8(out.stdout).ok()?.trim().parse().ok()
}

impl Den {
    pub fn workspaces(&self) -> usize {
        self.settings.num("workspaces.count", 4.0, 1.0, 9.0) as usize
    }

    pub fn accent(&self) -> [f32; 4] {
        self.settings.get("appearance.accent").and_then(hex_color).unwrap_or(crate::ui::ACCENT)
    }

    /// False: windows and workspaces change at once, without any animation.
    pub fn animations(&self) -> bool {
        self.settings.bool("effects.animations", true)
    }

    /// Re-reads settings.conf and keyboard.conf and applies them; the DRM backend does its part on `reload`.
    pub fn reload_settings(&mut self) {
        self.settings = den_ipc::settings::Settings::load();
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        let (rate, delay) = repeat(&self.settings);
        keyboard.change_repeat_info(rate, delay);
        let layout = crate::keyboard::Layout::load();
        match keyboard.set_xkb_config(self, layout.xkb()) {
            Ok(()) => self.layout_name = layout.name(),
            Err(e) => tracing::warn!("keyboard layout {layout:?} does not load ({e:?}), keeping the old one"),
        }
        // Fewer workspaces: the windows on the dropped ones move to the last one left.
        let last = self.workspaces() - 1;
        if self.workspace > last {
            self.switch_workspace(last);
        }
        for h in &mut self.hidden {
            h.workspace = h.workspace.min(last);
        }
        if let Some(reload) = &self.reload {
            reload.ping();
        }
        self.dirty = true;
        tracing::info!("settings reloaded");
    }

    /// `overview`, `launcher`, `lock` or `workspace` (by `dir`, wrapping); anything else does nothing.
    fn run_action(&mut self, action: &str, dir: i32) {
        match action {
            "overview" => self.toggle_overview(),
            "launcher" => self.spawn("den-shell --launcher"),
            "lock" => self.lock_session(),
            "workspace" => {
                let n = self.workspaces() as i32;
                self.switch_workspace((self.workspace as i32 + dir).rem_euclid(n) as usize);
            }
            _ => {}
        }
    }

    /// Runs a corner's action when the pointer arrives in it; again only after it has left.
    pub fn hot_corner(&mut self, pos: Point<f64, Logical>) {
        let corner = self.output_at(pos).and_then(|o| self.space.output_geometry(&o)).and_then(|g| corner_at(g, pos));
        if corner == self.hot_corner {
            return;
        }
        self.hot_corner = corner;
        // Not while dragging a window into a corner.
        let Some(corner) = corner.filter(|_| self.moving.is_none() && !self.is_resizing()) else { return };
        let default = if corner == "top_right" { "overview" } else { "none" };
        let action = self.settings.str(&format!("corner.{corner}"), default).to_owned();
        self.run_action(&action, 1);
    }

    pub fn gesture_done(&mut self, g: Gesture) {
        if self.is_locked() {
            return;
        }
        // Swiping down leaves the overview, whatever opened it.
        if !g.pinch && g.fingers == 3 && g.delta.y >= SWIPE && g.delta.y > g.delta.x.abs() && self.overview_open() {
            self.toggle_overview();
            return;
        }
        let Some((key, dir)) = gesture_key(&g) else { return };
        let default = match key {
            "gesture.swipe3_up" => "overview",
            "gesture.swipe3_side" => "workspace",
            _ => "launcher",
        };
        let action = self.settings.str(key, default).to_owned();
        self.run_action(&action, dir);
    }

    pub fn input_seen(&mut self) {
        self.last_input = Instant::now();
        self.screens_off = false;
    }

    /// Every second: screens off after `idle.screen_off` minutes without input, lock `idle.lock` seconds later.
    pub fn idle_tick(&mut self) {
        // Nested, the host desktop handles idle.
        if self.session.is_none() {
            return;
        }
        // shortcut: an inhibitor counts even when its window is hidden; check visibility if that keeps screens on by mistake.
        self.inhibitors.retain(|s| s.alive());
        if !self.inhibitors.is_empty() {
            self.last_input = Instant::now();
            return;
        }
        let off = self.settings.num("idle.screen_off", 10.0, 0.0, 24.0 * 60.0) * 60.0;
        if off == 0.0 {
            return;
        }
        let idle = self.last_input.elapsed().as_secs_f64();
        if idle >= off && !self.screens_off {
            tracing::info!("idle: screens off");
            self.screens_off = true;
            self.dirty = true;
        }
        let lock = self.settings.num("idle.lock", 0.0, -1.0, 24.0 * 3600.0);
        if lock >= 0.0 && idle >= off + lock && !self.is_locked() {
            self.lock_session();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(hex_color("#ff0080"), Some([1.0, 0.0, 128.0 / 255.0, 1.0]));
        assert_eq!(hex_color("6fbf9a"), None);
        assert_eq!(hex_color("#6fbf9"), None);
        assert_eq!(hex_color("#zzzzzz"), None);
    }

    #[test]
    fn corners() {
        let screen = Rectangle::new((1920, 0).into(), (2560, 1600).into());
        let at = |x: f64, y: f64| corner_at(screen, (x, y).into());
        assert_eq!(at(1920.0, 0.0), Some("top_left"));
        assert_eq!(at(4479.0, 0.0), Some("top_right"));
        assert_eq!(at(1920.0, 1599.0), Some("bottom_left"));
        assert_eq!(at(4479.0, 1599.0), Some("bottom_right"));
        assert_eq!(at(4479.0, 800.0), None);
        assert_eq!(at(3000.0, 0.0), None);
    }

    #[test]
    fn gestures() {
        let g = |pinch, fingers, x, y, scale| gesture_key(&Gesture { fingers, pinch, delta: (x, y).into(), scale });
        assert_eq!(g(false, 3, 0.0, -150.0, 1.0), Some(("gesture.swipe3_up", 1)));
        assert_eq!(g(false, 3, -150.0, 20.0, 1.0), Some(("gesture.swipe3_side", 1)));
        assert_eq!(g(false, 3, 150.0, 20.0, 1.0), Some(("gesture.swipe3_side", -1)));
        assert_eq!(g(false, 3, 30.0, -20.0, 1.0), None, "too short");
        assert_eq!(g(false, 4, 0.0, -150.0, 1.0), None, "four-finger swipes are not ours");
        assert_eq!(g(true, 4, 0.0, 0.0, 0.6), Some(("gesture.pinch4", 1)));
        assert_eq!(g(true, 2, 0.0, 0.0, 0.6), None);
    }

    #[test]
    fn night() {
        assert!(is_night(20) && is_night(23) && is_night(0) && is_night(6));
        assert!(!is_night(7) && !is_night(12) && !is_night(19));
    }
}
