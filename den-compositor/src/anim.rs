//! Den's animations, timed and curved as in the design's Motion artboard.

use std::time::Instant;

use smithay::{
    desktop::{layer_map_for_output, Window},
    utils::{IsAlive, Logical, Point, Rectangle},
};

use crate::state::Den;

/// A CSS `cubic-bezier(x1, y1, x2, y2)` easing.
#[derive(Clone, Copy)]
pub struct Curve(f64, f64, f64, f64);

/// Window opening and overview: fast, with a slight overshoot.
pub const OPEN: Curve = Curve(0.2, 0.9, 0.3, 1.08);
pub const CLOSE: Curve = Curve(0.4, 0.0, 1.0, 1.0);
/// Minimise and workspace switch.
pub const MINI: Curve = Curve(0.55, 0.0, 0.2, 1.0);
pub const EASE_OUT: Curve = Curve(0.0, 0.0, 0.58, 1.0);
/// The desktop easing back behind the app launcher.
pub const SETTLE: Curve = Curve(0.2, 0.8, 0.2, 1.0);

/// The desktop shrinks to this while the app launcher is open (AppLauncher design).
const LAUNCHER_ZOOM: f64 = 0.97;
const ZOOM_MS: f64 = 300.0;

/// The desktop's zoom behind the app launcher, easing between 1 and `LAUNCHER_ZOOM`.
pub struct Zoom {
    from: f64,
    to: f64,
    timer: Timer,
    /// The screen the launcher is on.
    pub output: Option<smithay::output::Output>,
}

impl Default for Zoom {
    fn default() -> Self {
        Zoom { from: 1.0, to: 1.0, timer: Timer::new(0.0), output: None }
    }
}

impl Zoom {
    pub fn value(&self) -> f64 {
        self.from + (self.to - self.from) * SETTLE.at(self.timer.t())
    }

    fn aim(&mut self, to: f64) {
        if to != self.to {
            *self = Zoom { from: self.value(), to, timer: Timer::new(ZOOM_MS), output: self.output.take() };
        }
    }
}

impl Curve {
    /// The eased value at linear progress `x` (0..=1).
    pub fn at(self, x: f64) -> f64 {
        let Curve(x1, y1, x2, y2) = self;
        let bez = |a: f64, b: f64, t: f64| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t.powi(3);
        // x(t) rises monotonically for x1, x2 in 0..=1, so bisect for the t that gives x.
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..30 {
            let mid = (lo + hi) / 2.0;
            if bez(x1, x2, mid) < x { lo = mid } else { hi = mid }
        }
        bez(y1, y2, (lo + hi) / 2.0)
    }
}

/// Linear progress through a duration.
pub struct Timer {
    start: Instant,
    ms: f64,
}

impl Timer {
    pub fn new(ms: f64) -> Self {
        Self { start: Instant::now(), ms }
    }

    /// 0..=1, after `ms` milliseconds of the run (for parts that finish early, like a fade).
    pub fn within(&self, ms: f64) -> f64 {
        if self.ms <= 0.0 {
            return 1.0; // animations off: done at once
        }
        (self.start.elapsed().as_secs_f64() * 1000.0 / ms).clamp(0.0, 1.0)
    }

    pub fn t(&self) -> f64 {
        self.within(self.ms)
    }

    pub fn done(&self) -> bool {
        self.t() >= 1.0
    }
}

pub enum Kind {
    /// Grows out of the dock.
    Open,
    /// Shrinks into the dock, then is hidden on `workspace`.
    Minimize { workspace: usize },
    /// Shrinks to 94% and fades, then Den asks the app to close.
    Close,
}

pub struct WindowAnim {
    pub window: Window,
    pub kind: Kind,
    pub timer: Timer,
    /// Verminder beweging: a 140 ms fade in place instead.
    pub fade_only: bool,
}

/// Fades replace every movement while this is on; den-settings turns it on and off.
const REDUCE_MS: f64 = 140.0;

fn reduce_flag() -> Option<std::path::PathBuf> {
    crate::keyboard::config_path().map(|p| p.with_file_name("reduce-motion"))
}

pub fn saved_reduce_motion() -> bool {
    reduce_flag().is_some_and(|p| p.exists())
}

/// A workspace switch: the old windows slide out while the new ones slide in.
pub struct Slide {
    pub timer: Timer,
    /// +1 when moving to a higher workspace (content moves left).
    pub dir: f64,
    pub width: f64,
    /// The outgoing windows and where they were.
    pub outgoing: Vec<(Window, Point<i32, Logical>)>,
}

impl Slide {
    /// Horizontal offset of the incoming windows; the outgoing ones sit one screen width further.
    pub fn offset(&self) -> f64 {
        self.dir * self.width * (1.0 - MINI.at(self.timer.t()))
    }
}

/// How a window is drawn at this moment: scale, centre and opacity.
pub struct Look {
    pub scale: f64,
    pub centre: Point<f64, Logical>,
    pub alpha: f32,
}

const DOCK_SCALE: f64 = 0.06;

fn lerp(a: f64, b: f64, e: f64) -> f64 {
    a + (b - a) * e
}

fn lerp_point(a: Point<f64, Logical>, b: Point<f64, Logical>, e: f64) -> Point<f64, Logical> {
    (lerp(a.x, b.x, e), lerp(a.y, b.y, e)).into()
}

impl WindowAnim {
    /// The look of a window whose frame is `frame`, given where the dock is.
    pub fn look(&self, frame: Rectangle<i32, Logical>, dock: Point<f64, Logical>) -> Look {
        let centre = frame.loc.to_f64() + frame.size.to_f64().downscale(2.0).to_point();
        let t = self.timer.t();
        if self.fade_only {
            let alpha = if matches!(self.kind, Kind::Open) { EASE_OUT.at(t) } else { 1.0 - EASE_OUT.at(t) };
            return Look { scale: 1.0, centre, alpha: alpha as f32 };
        }
        match self.kind {
            Kind::Open => {
                let e = OPEN.at(t);
                // Opacity is done in 160 of the 340 ms.
                Look { scale: lerp(DOCK_SCALE, 1.0, e), centre: lerp_point(dock, centre, e), alpha: EASE_OUT.at(self.timer.within(160.0)) as f32 }
            }
            Kind::Minimize { .. } => {
                let e = MINI.at(t);
                Look { scale: lerp(1.0, DOCK_SCALE, e), centre: lerp_point(centre, dock, e), alpha: lerp(1.0, 0.2, e) as f32 }
            }
            Kind::Close => {
                let e = CLOSE.at(t);
                Look { scale: lerp(1.0, 0.94, e), centre, alpha: (1.0 - e) as f32 }
            }
        }
    }
}

impl Den {
    pub fn animate(&mut self, window: &Window, kind: Kind) {
        let ms = match kind {
            // tick_anims finishes it before the next frame, doing what it leads up to.
            _ if !self.animations() => 0.0,
            _ if self.reduce_motion => REDUCE_MS,
            Kind::Open => 340.0,
            Kind::Minimize { .. } => 420.0,
            Kind::Close => 180.0,
        };
        self.anims.retain(|a| a.window != *window);
        self.anims.push(WindowAnim { window: window.clone(), kind, timer: Timer::new(ms), fade_only: self.reduce_motion });
    }

    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
        let Some(flag) = reduce_flag() else { return };
        let saved = if on {
            flag.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&flag, ""))
        } else {
            std::fs::remove_file(&flag).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
        };
        if let Err(e) = saved {
            tracing::warn!("could not save Verminder beweging: {e}");
        }
    }

    pub fn anim_for(&self, window: &Window) -> Option<&WindowAnim> {
        self.anims.iter().find(|a| a.window == *window)
    }

    /// Where windows grow from and shrink to: the dock's centre, else the bottom of the primary screen.
    pub fn dock_centre(&self) -> Point<f64, Logical> {
        let output = self.output();
        let screen = self.space.output_geometry(&output).unwrap_or_default();
        let map = layer_map_for_output(&output);
        let dock = map.layers().find(|l| l.namespace() == "den-dock").and_then(|l| map.layer_geometry(l));
        match dock {
            // The dock layer is full width with room above the tiles, so aim at the tiles: ~40 px up from its bottom.
            Some(g) => (screen.loc + g.loc).to_f64() + Point::from((g.size.w as f64 / 2.0, g.size.h as f64 - 40.0)),
            None => (screen.loc.x as f64 + screen.size.w as f64 / 2.0, (screen.loc.y + screen.size.h) as f64).into(),
        }
    }

    /// Ends finished animations, doing what they lead up to. Called after every frame.
    pub fn tick_anims(&mut self) {
        let (done, running): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.anims).into_iter().partition(|a| a.timer.done() || !a.window.alive());
        self.anims = running;
        for a in done {
            match a.kind {
                Kind::Open => {}
                Kind::Minimize { workspace } => {
                    if self.space.elements().any(|w| *w == a.window) {
                        self.hide(&a.window, workspace, true);
                    }
                }
                Kind::Close => crate::windows::close(&a.window),
            }
        }
        if self.slide.as_ref().is_some_and(|s| s.timer.done()) {
            self.slide = None;
        }
        // The launcher drops its keyboard grab the moment it starts closing, so the desktop eases back with it.
        let launcher = self.space.outputs().find(|o| {
            layer_map_for_output(o).layers().any(|l| {
                l.namespace() == "den-apps" && l.cached_state().keyboard_interactivity != smithay::wayland::shell::wlr_layer::KeyboardInteractivity::None
            })
        }).cloned();
        if let Some(o) = &launcher {
            self.zoom.output = Some(o.clone());
        }
        self.zoom.aim(if launcher.is_some() && !self.reduce_motion && self.animations() { LAUNCHER_ZOOM } else { 1.0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_hit_their_ends_and_overshoot() {
        for c in [OPEN, CLOSE, MINI, EASE_OUT] {
            assert!(c.at(0.0).abs() < 1e-6);
            assert!((c.at(1.0) - 1.0).abs() < 1e-6);
        }
        // OPEN's y2 > 1 springs past the target before settling.
        assert!((1..20).map(|i| OPEN.at(i as f64 / 20.0)).any(|v| v > 1.0));
        // ease-out is ahead of linear halfway.
        assert!(EASE_OUT.at(0.5) > 0.5);
    }

    #[test]
    fn zoom_starts_where_it_is() {
        let mut z = Zoom::default();
        assert_eq!(z.value(), 1.0);
        z.aim(LAUNCHER_ZOOM);
        assert!((z.value() - 1.0).abs() < 0.01, "no jump when the launcher opens");
        // Turning back mid-way eases from the current value, not from the far end.
        z.aim(1.0);
        assert!((z.value() - 1.0).abs() < 0.01);
    }
}
