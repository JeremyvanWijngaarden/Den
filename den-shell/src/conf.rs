//! Den's settings.conf, live: the shell re-reads it whenever den-settings saves, and calls back
//! whoever watches it. Also the parts of it that are plain functions of the settings and the clock.

use den_ipc::settings::Settings;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static NOW: RefCell<Settings> = RefCell::new(Settings::load());
    /// (follows the clock too, callback)
    static WATCHERS: RefCell<Vec<(bool, Rc<dyn Fn(&Settings)>)>> = RefCell::default();
    static MONITOR: RefCell<Option<gio::FileMonitor>> = const { RefCell::new(None) };
}

/// Reads the current settings.
pub fn with<R>(f: impl FnOnce(&Settings) -> R) -> R {
    NOW.with_borrow(f)
}

/// Calls `f` now and again after every change.
pub fn watch(f: impl Fn(&Settings) + 'static) {
    with(&f);
    WATCHERS.with_borrow_mut(|w| w.push((false, Rc::new(f))));
}

/// Like [`watch`], and also once a minute: for what follows the clock.
pub fn watch_timed(f: impl Fn(&Settings) + 'static) {
    with(&f);
    WATCHERS.with_borrow_mut(|w| w.push((true, Rc::new(f))));
}

fn notify(timed_only: bool) {
    let watchers = WATCHERS.with_borrow(Clone::clone);
    let now = with(Clone::clone);
    for (timed, f) in watchers {
        if timed || !timed_only {
            f(&now);
        }
    }
}

/// Watches the file. The directory, not the file: saving renames a new file into place.
pub fn start() {
    let Some(path) = den_ipc::settings::path() else { return };
    let dir = path.parent().expect("has a parent");
    let _ = std::fs::create_dir_all(dir);
    match gio::File::for_path(dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
        Ok(monitor) => {
            monitor.connect_changed(|_, _, _, _| {
                let fresh = Settings::load();
                if NOW.with_borrow(|s| *s != fresh) {
                    NOW.set(fresh);
                    notify(false);
                }
            });
            MONITOR.set(Some(monitor));
        }
        Err(e) => eprintln!("den-shell: not watching settings: {e}"),
    }
    // Light/dark by hour, wallpaper rotation and the Niet storen schedule follow the clock.
    glib::timeout_add_seconds_local(60, || {
        notify(true);
        glib::ControlFlow::Continue
    });
}

/// Saves one key, keeping the rest of the file as it is on disk.
pub fn save(key: &str, value: impl ToString) {
    let mut s = Settings::load();
    s.set(key, value);
    if let Err(e) = s.save() {
        eprintln!("den-shell: could not save {key}: {e}");
    }
}

/// Minutes since local midnight.
pub fn minute_of_day() -> u32 {
    glib::DateTime::now_local().map_or(0, |n| (n.hour() * 60 + n.minute()) as u32)
}

/// `HH:MM` in minutes since midnight.
pub fn parse_hm(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Whether `now` lies in `from..to` (minutes since midnight), which may cross midnight.
pub fn in_window(from: u32, to: u32, now: u32) -> bool {
    if from <= to { (from..to).contains(&now) } else { now >= from || now < to }
}

/// `appearance.theme` at `minute` of the day: dark, or light (auto: light 07:00–19:00).
pub fn dark(s: &Settings, minute: u32) -> bool {
    match s.str("appearance.theme", "dark") {
        "light" => false,
        "auto" => !in_window(7 * 60, 19 * 60, minute),
        _ => true,
    }
}

/// `appearance.accent` as `#rrggbb`, else Den's own (older files hold it without the `#`).
pub fn accent(s: &Settings) -> String {
    let a = s.str("appearance.accent", "6fbf9a").trim_start_matches('#');
    let ok = a.len() == 6 && a.chars().all(|c| c.is_ascii_hexdigit());
    format!("#{}", if ok { a.to_ascii_lowercase() } else { "6fbf9a".into() })
}

/// `appearance.font`, safe inside a CSS string.
pub fn font(s: &Settings) -> String {
    let f: String = s.str("appearance.font", "Inter").chars().filter(|c| !matches!(c, '"' | '\\' | ';' | '{' | '}')).collect();
    if f.trim().is_empty() { "Inter".into() } else { f.trim().to_owned() }
}

/// The bar's clock in `bar.clock`'s format: "do 17 dec  14:32", "17 dec  14:32" or "14:32".
pub fn clock_text(format: &str, now: &glib::DateTime) -> String {
    let time = format!("{:02}:{:02}", now.hour(), now.minute());
    let date = format!("{} {}", now.day_of_month(), crate::MONTHS[now.month() as usize - 1]);
    match format {
        "time" => time,
        "date-time" => format!("{date}  {time}"),
        _ => format!("{} {date}  {time}", crate::DAYS[now.day_of_week() as usize - 1]),
    }
}

pub const WALLPAPERS: [&str; 5] = ["den", "duin", "fjord", "heide", "mist"];

/// The wallpaper to show: `wallpaper`, or with `wallpaper.rotate` the built-in one this hour or day
/// is at, counting on from the chosen one. `local_secs`: local time in seconds since 1970.
pub fn wallpaper(s: &Settings, local_secs: i64) -> String {
    let chosen = s.str("wallpaper", "den");
    let period = match s.str("wallpaper.rotate", "never") {
        "hourly" => 3600,
        "daily" => 86400,
        _ => return chosen.to_owned(),
    };
    let start = WALLPAPERS.iter().position(|w| *w == chosen).unwrap_or(0) as i64;
    WALLPAPERS[(start + local_secs.div_euclid(period)).rem_euclid(5) as usize].to_owned()
}

/// GTK 3's settings.ini with `gtk-application-prefer-dark-theme` set, the rest kept.
pub fn gtk3_ini(text: &str, dark: bool) -> String {
    let line = format!("gtk-application-prefer-dark-theme={dark}");
    let mut out: Vec<String> = text.lines().filter(|l| !l.trim_start().starts_with("gtk-application-prefer-dark-theme")).map(str::to_owned).collect();
    match out.iter().position(|l| l.trim() == "[Settings]") {
        Some(i) => out.insert(i + 1, line),
        None => out.splice(0..0, ["[Settings]".to_owned(), line]).for_each(drop),
    }
    out.join("\n") + "\n"
}

pub fn local_secs() -> i64 {
    glib::DateTime::now_local().map_or(0, |n| n.to_unix() + n.utc_offset().as_seconds())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_crosses_midnight() {
        let (from, to) = (parse_hm("22:00").unwrap(), parse_hm("07:00").unwrap());
        assert!(in_window(from, to, 23 * 60));
        assert!(in_window(from, to, 0));
        assert!(in_window(from, to, 6 * 60 + 59));
        assert!(!in_window(from, to, 7 * 60));
        assert!(!in_window(from, to, 12 * 60));
        assert!(in_window(9 * 60, 17 * 60, 12 * 60));
        assert!(!in_window(9 * 60, 17 * 60, 20 * 60));
        assert_eq!(parse_hm("24:00"), None);
        assert_eq!(parse_hm("7:05"), Some(425));
    }

    #[test]
    fn theme_by_hour() {
        let s = |t: &str| Settings::parse(&format!("appearance.theme = {t}"));
        assert!(dark(&Settings::default(), 12 * 60));
        assert!(!dark(&s("light"), 0));
        assert!(!dark(&s("auto"), 12 * 60));
        assert!(dark(&s("auto"), 19 * 60));
        assert!(dark(&s("auto"), 6 * 60));
    }

    #[test]
    fn accent_and_font_are_safe() {
        assert_eq!(accent(&Settings::parse("appearance.accent = AABBCC")), "#aabbcc");
        let mut t = Settings::default();
        t.set("appearance.accent", "#c493d8");
        assert_eq!(accent(&Settings::parse(&t.to_text())), "#c493d8");
        assert_eq!(accent(&Settings::parse("appearance.accent = red; }")), "#6fbf9a");
        assert_eq!(font(&Settings::parse("appearance.font = Noto Sans\"; } *{")), "Noto Sans  *");
        assert_eq!(font(&Settings::default()), "Inter");
    }

    #[test]
    fn gtk3_ini_keeps_the_rest() {
        assert_eq!(gtk3_ini("", true), "[Settings]\ngtk-application-prefer-dark-theme=true\n");
        let ini = "[Settings]\ngtk-theme-name=Breeze\ngtk-application-prefer-dark-theme=true\n";
        assert_eq!(gtk3_ini(ini, false), "[Settings]\ngtk-application-prefer-dark-theme=false\ngtk-theme-name=Breeze\n");
    }

    #[test]
    fn clock_formats() {
        let d = glib::DateTime::from_local(2026, 12, 17, 9, 5, 0.0).unwrap();
        assert_eq!(clock_text("day-date-time", &d), "do 17 dec  09:05");
        assert_eq!(clock_text("date-time", &d), "17 dec  09:05");
        assert_eq!(clock_text("time", &d), "09:05");
    }

    #[test]
    fn rotation_counts_on_from_the_chosen_one() {
        let s = |t: &str| Settings::parse(t);
        assert_eq!(wallpaper(&s("wallpaper = /x.png"), 99999), "/x.png");
        assert_eq!(wallpaper(&s("wallpaper = fjord\nwallpaper.rotate = daily"), 0), "fjord");
        assert_eq!(wallpaper(&s("wallpaper = fjord\nwallpaper.rotate = daily"), 86400 * 4), "duin");
        assert_eq!(wallpaper(&s("wallpaper.rotate = hourly"), 3600 + 5), "duin");
    }
}
