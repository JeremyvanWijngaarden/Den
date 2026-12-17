//! Den's own settings, written by den-settings and read by den-compositor and den-shell:
//! `~/.config/den/settings.conf`, one `key = value` per line; a line starting with `#` is a comment
//! (only there: `appearance.accent = #6fbf9a` keeps its `#`).
//!
//! A missing key means its default. After saving, den-settings sends [`crate::Command::ReloadSettings`]
//! to the compositor; the shell watches the file itself.
//!
//! # Keys
//!
//! | key | values (default first) | read by |
//! |---|---|---|
//! | `appearance.theme` | `dark` `light` `auto` (light 07:00–19:00) | shell: apps' colour scheme (gsettings, GTK 3 ini) |
//! | `appearance.accent` | `#6fbf9a` or any `#rrggbb` | shell CSS, compositor UI |
//! | `appearance.font` | `Inter` | shell CSS |
//! | `effects.blur` | `true` `false` | compositor |
//! | `effects.animations` | `true` `false` (false: no window/workspace animation at all) | compositor |
//! | `effects.shadows` | `true` `false` | compositor (window shadows) |
//! | `windows.radius` | `12` (px, 0–24) | compositor (window corners) |
//! | `dock.size` | `54` (tile px, 32–80) | shell |
//! | `dock.magnify` | `true` `false` | shell |
//! | `dock.position` | `bottom` `left` `right` | shell |
//! | `dock.autohide` | `false` `true` | shell |
//! | `dock.dots` | `true` `false` (dot under running apps) | shell |
//! | `dock.recent` | `false` `true` (running apps that are not pinned get tiles) | shell |
//! | `bar.autohide` | `false` `true` | shell |
//! | `bar.workspaces` | `true` `false` (workspace dots in the bar) | shell |
//! | `bar.clock` | `day-date-time` `date-time` `time` | shell |
//! | `workspaces.count` | `4` (1–9) | compositor |
//! | `corner.top_left` … `corner.bottom_right` | `none` `overview` `launcher` `lock` (default: `top_right = overview`, rest `none`) | compositor |
//! | `display.<connector>.mode` | `<w>x<h>@<mHz>` (e.g. `2560x1600@120000`) or `<w>x<h>` (highest refresh); absent: preferred mode | compositor |
//! | `display.nightlight` | `false` `true` (warm colours 20:00–07:00) | compositor |
//! | `display.vrr` | `false` `true` | compositor |
//! | `wallpaper` | `den` `duin` `fjord` `heide` `mist`, or an absolute image path | shell (background), compositor overview |
//! | `wallpaper.accent` | `false` `true` (picking a built-in wallpaper also sets `appearance.accent`) | den-settings |
//! | `wallpaper.rotate` | `never` `hourly` `daily` (through the five built-in ones) | shell |
//! | `wallpaper.lock` | `true` `false` (lock screen shows the wallpaper) | shell |
//! | `wallpaper.overview_blur` | `true` `false` | compositor |
//! | `idle.screen_off` | `10` (minutes, 0 = never) | compositor |
//! | `idle.lock` | `0` (seconds after the screen goes off, -1 = never) | compositor |
//! | `lock.clock` `lock.media` `lock.notifications` `lock.user` | `true` `false` | shell lock screen |
//! | `lock.fingerprint` | `false` `true` (fingerprint unlocks too) | shell lock screen |
//! | `notify.preview` | `unlocked` `always` `never` (show the message text) | shell |
//! | `notify.lock` | `true` `false` (notifications on the lock screen) | shell |
//! | `notify.app.<app>` | `banner-sound` `banner` `list` `off` | shell |
//! | `dnd` | `false` `true` | shell (also its own toggle) |
//! | `dnd.schedule` | `false` `true`, with `dnd.from` `22:00`, `dnd.to` `07:00` | shell |
//! | `dnd.fullscreen` | `true` `false` (while a window is maximised and focused) | shell |
//! | `dnd.allow.<app>` | `false` `true` (banners still show) | shell |
//! | `dnd.repeat` | `false` `true` (same app twice within 3 minutes gets through) | shell |
//! | `sound.alert` | `bell` or a sound name from the freedesktop sound theme | shell (notification sound) |
//! | `sound.feedback` | `true` `false` (click when the volume keys change the volume) | shell |
//! | `sound.startup` | `false` `true` | den-session |
//! | `welcome.startup` | `true` `false` | den-session |
//! | `keyboard.repeat_rate` | `25` (per second, 1–60) | compositor |
//! | `keyboard.repeat_delay` | `600` (ms, 150–1000) | compositor |
//! | `keyboard.style` | `mac` `pc` (mac: Super+Z/X/C/V/A act as Ctrl+…) | compositor |
//! | `pointer.speed` | `0` (-1 to 1) | compositor (libinput) |
//! | `pointer.natural_scroll` | `true` `false` | compositor (libinput) |
//! | `touchpad.tap` | `true` `false` | compositor (libinput) |
//! | `touchpad.right_click` | `two-finger` `corner` | compositor (libinput) |
//! | `gesture.swipe3_up` `gesture.swipe3_side` `gesture.pinch4` | `overview` `workspace` `launcher` `none` (defaults: `overview`, `workspace`, `launcher`) | compositor |
//!
//! The keyboard layout and Caps Lock stay in `keyboard.conf`; screen scale in `display.conf`.

use std::collections::BTreeMap;
use std::path::PathBuf;

pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("den/settings.conf"))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings(BTreeMap<String, String>);

impl Settings {
    /// The saved settings; empty (all defaults) when there is no file.
    pub fn load() -> Self {
        path().and_then(|p| std::fs::read_to_string(p).ok()).map(|s| Self::parse(&s)).unwrap_or_default()
    }

    pub fn parse(s: &str) -> Self {
        Self(
            s.lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                .filter(|(k, _)| !k.is_empty())
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    pub fn str<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.get(key).unwrap_or(default)
    }

    pub fn bool(&self, key: &str, default: bool) -> bool {
        self.get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
    }

    /// A number, clamped to `min..=max`; the default when missing or not a number.
    pub fn num(&self, key: &str, default: f64, min: f64, max: f64) -> f64 {
        self.get(key).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).map_or(default, |v| v.clamp(min, max))
    }

    /// Keys starting with `prefix`, with the prefix cut off (e.g. `notify.app.` → app names).
    pub fn with_prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.0.iter().filter_map(move |(k, v)| Some((k.strip_prefix(prefix)?, v.as_str())))
    }

    pub fn set(&mut self, key: &str, value: impl ToString) {
        // A line break would start a new key; values never need one.
        let value = value.to_string().replace(['\n', '\r'], "");
        self.0.insert(key.to_owned(), value.trim().to_owned());
    }

    pub fn to_text(&self) -> String {
        self.0.iter().map(|(k, v)| format!("{k} = {v}\n")).collect()
    }

    /// Write the file whole, through a temporary file so readers never see half of it.
    pub fn save(&self) -> std::io::Result<()> {
        let path = path().ok_or_else(|| std::io::Error::other("no HOME"))?;
        std::fs::create_dir_all(path.parent().expect("has a parent"))?;
        let tmp = path.with_extension("conf.tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let s = Settings::parse("# Den\ndock.size = 60\ndock.magnify=false\n  # dock.dots = false\n bad line\n= x\nappearance.accent = #c493d8\n");
        assert_eq!(s.get("appearance.accent"), Some("#c493d8"));
        assert_eq!(s.num("dock.size", 54.0, 32.0, 80.0), 60.0);
        assert!(!s.bool("dock.magnify", true));
        assert!(s.bool("dock.dots", true));
        assert_eq!(s.num("dock.size", 0.0, 32.0, 40.0), 40.0);
        assert_eq!(s.str("bar.clock", "time"), "time");
        let mut t = s.clone();
        t.set("notify.app.Mail", "banner\nx");
        assert_eq!(Settings::parse(&t.to_text()), t);
        assert_eq!(t.with_prefix("notify.app.").collect::<Vec<_>>(), [("Mail", "bannerx")]);
    }
}
