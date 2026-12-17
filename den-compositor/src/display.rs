//! Per-screen scale, set from den-settings over IPC and kept in `~/.config/den/display.conf`:
//!
//! ```text
//! eDP-1 = 1.25
//! HDMI-A-1 = 1
//! ```

use std::path::PathBuf;

use smithay::{
    desktop::layer_map_for_output,
    output::{Output, Scale},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::{compositor::SurfaceData, fractional_scale::with_fractional_scale},
};

use crate::state::Den;

fn config_path() -> Option<PathBuf> {
    crate::keyboard::config_path().map(|p| p.with_file_name("display.conf"))
}

/// `name = scale` lines; `#` starts a comment. Unknown or out-of-range values are skipped.
fn parse(s: &str) -> Vec<(String, f64)> {
    s.lines()
        .filter_map(|l| l.split('#').next()?.split_once('='))
        .filter_map(|(name, value)| Some((name.trim().to_owned(), value.trim().parse::<f64>().ok()?)))
        .filter(|(name, scale)| !name.is_empty() && valid(*scale))
        .collect()
}

fn valid(scale: f64) -> bool {
    (0.5..=4.0).contains(&scale)
}

fn saved() -> Vec<(String, f64)> {
    config_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|s| parse(&s)).unwrap_or_default()
}

/// The saved scale for a screen, 1 when there is none.
pub fn saved_scale(name: &str) -> f64 {
    saved().into_iter().find(|(n, _)| n == name).map_or(1.0, |(_, s)| s)
}

fn save(name: &str, scale: f64) -> std::io::Result<()> {
    let path = config_path().ok_or_else(|| std::io::Error::other("no HOME"))?;
    let mut all = saved();
    all.retain(|(n, _)| n != name);
    all.push((name.to_owned(), scale));
    let text: String = all.iter().map(|(n, s)| format!("{n} = {s}\n")).collect();
    std::fs::create_dir_all(path.parent().expect("has a parent"))?;
    std::fs::write(path, text)
}

/// Tells a surface on `output` which scale to render at (fractional where supported, else whole).
pub fn send_scale(surface: &WlSurface, states: &SurfaceData, output: &Output) {
    let scale = output.current_scale();
    with_fractional_scale(states, |f| f.set_preferred_scale(scale.fractional_scale()));
    smithay::wayland::compositor::send_surface_state(surface, states, scale.integer_scale(), output.current_transform());
}

/// Every mode a screen's connector offers, as `ScreenInfo::modes` lists them; only DRM screens have it.
pub struct Modes(pub Vec<[i32; 3]>);

/// `display.<connector>.mode`: `WxH@mHz` or `WxH`.
fn parse_mode(s: &str) -> Option<(i32, i32, Option<i32>)> {
    let (size, refresh) = match s.split_once('@') {
        Some((size, r)) => (size, Some(r.trim().parse().ok()?)),
        None => (s, None),
    };
    let (w, h) = size.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?, refresh))
}

/// The wanted mode among `offered` (highest first): exact, else the highest refresh at that size.
pub fn pick_mode(wanted: &str, offered: &[[i32; 3]]) -> Option<[i32; 3]> {
    let (w, h, refresh) = parse_mode(wanted)?;
    let sized = || offered.iter().filter(|m| m[0] == w && m[1] == h);
    sized().find(|m| Some(m[2]) == refresh).or_else(|| sized().next()).copied()
}

impl Den {
    /// A new screen starts at its saved scale.
    pub fn apply_saved_scale(&mut self, output: &Output) {
        let scale = saved_scale(&output.name());
        output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
    }

    /// From den-settings: change and remember a screen's scale.
    pub fn set_scale(&mut self, name: &str, scale: f64) {
        if !valid(scale) {
            return; // IPC input
        }
        let Some(output) = self.space.outputs().find(|o| o.name() == name).cloned() else { return };
        output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
        if let Err(e) = save(name, scale) {
            tracing::warn!("could not save the scale of {name}: {e}");
        }
        tracing::info!("screen {name} at scale {scale}");
        self.arrange_outputs();
    }

    /// Lays the screens out left to right in the order the space knows them (the primary first),
    /// by their logical width, which changes with their scale.
    pub fn arrange_outputs(&mut self) {
        let mut x = 0;
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            output.change_current_state(None, None, None, Some((x, 0).into()));
            self.space.map_output(&output, (x, 0));
            layer_map_for_output(&output).arrange();
            x += self.space.output_geometry(&output).map_or(0, |g| g.size.w);
        }
        self.rescue_offscreen();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scales() {
        let s = "# mine\neDP-1 = 1.25\nHDMI-A-1=2 # tv\nbad = x\nhuge = 9\n = 1\n";
        assert_eq!(parse(s), vec![("eDP-1".to_owned(), 1.25), ("HDMI-A-1".to_owned(), 2.0)]);
    }

    #[test]
    fn picks_modes() {
        let offered = [[2560, 1600, 120000], [2560, 1600, 60000], [1920, 1200, 59950]];
        assert_eq!(pick_mode("2560x1600@60000", &offered), Some([2560, 1600, 60000]));
        assert_eq!(pick_mode("2560x1600", &offered), Some([2560, 1600, 120000]));
        assert_eq!(pick_mode("2560x1600@90000", &offered), Some([2560, 1600, 120000]), "highest at that size");
        assert_eq!(pick_mode("1920x1200@60000", &offered), Some([1920, 1200, 59950]));
        assert_eq!(pick_mode("800x600", &offered), None);
        assert_eq!(pick_mode("2560x1600@fast", &offered), None);
        assert_eq!(pick_mode("big", &offered), None);
    }
}
