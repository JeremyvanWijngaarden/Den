//! Den's notification daemon (org.freedesktop.Notifications): a banner top right, and the
//! Meldingencentrum with the day's date and every notification since login.

use gtk::prelude::*;
use gtk::{gio, glib, Align};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use den_ipc::settings::Settings;

use super::{button, conf, hbox, icon, label, layer_window, panel_in, play, vbox, FG, MONTHS};

const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";
const XML: &str = r#"<node><interface name="org.freedesktop.Notifications">
  <method name="GetCapabilities"><arg type="as" direction="out"/></method>
  <method name="Notify">
    <arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
    <arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/>
    <arg type="u" direction="out"/>
  </method>
  <method name="CloseNotification"><arg type="u" direction="in"/></method>
  <method name="GetServerInformation">
    <arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/>
  </method>
  <signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
  <signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface></node>"#;
const BELL: &str = "M6 16V11a6 6 0 0 1 12 0v5l2 2H4zM10 20a2 2 0 0 0 4 0";
const WEEKDAYS: [&str; 7] = ["maandag", "dinsdag", "woensdag", "donderdag", "vrijdag", "zaterdag", "zondag"];
const MONTHS_LONG: [&str; 12] =
    ["januari", "februari", "maart", "april", "mei", "juni", "juli", "augustus", "september", "oktober", "november", "december"];
/// Reasons in NotificationClosed, from the spec.
const DISMISSED: u32 = 2;
const CLOSED: u32 = 3;
/// Older notifications fall off the end.
const KEEP: usize = 50;
/// With `dnd.repeat`, a second notification from the same app within this many seconds gets through.
const REPEAT_SECS: i64 = 180;

/// `notify.app.<app>`: banner with sound, banner, only in the Meldingencentrum, or dropped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    BannerSound,
    Banner,
    List,
    Off,
}

fn mode(s: &Settings, app: &str) -> Mode {
    match s.get(&format!("notify.app.{app}")) {
        Some("banner") => Mode::Banner,
        Some("list") => Mode::List,
        Some("off") => Mode::Off,
        _ => Mode::BannerSound,
    }
}

/// An app's name as it appears in settings keys and in the notify-apps list.
fn app_key(app: &str) -> String {
    app.replace(['=', '#', '\n', '\r'], "").trim().to_owned()
}

/// Niet storen at `minute` of the day: switched on, or within its schedule.
fn dnd_now(s: &Settings, minute: u32) -> bool {
    let at = |k: &str, d: u32| conf::parse_hm(s.str(k, "")).unwrap_or(d);
    s.bool("dnd", false) || (s.bool("dnd.schedule", false) && conf::in_window(at("dnd.from", 22 * 60), at("dnd.to", 7 * 60), minute))
}

/// The focused window fills the screen (maximised or fullscreen), as Den last reported.
fn focused_maximized() -> bool {
    crate::HUB.with_borrow(|h| h.as_ref().is_some_and(|h| h.state.borrow().windows.iter().any(|w| w.focused && w.maximized)))
}

/// Adds the app to ~/.cache/den/notify-apps (one name per line), so den-settings can list it.
fn remember(app: &str) {
    let path = glib::user_cache_dir().join("den/notify-apps");
    let known = std::fs::read_to_string(&path).unwrap_or_default();
    if app.is_empty() || known.lines().any(|l| l == app) {
        return;
    }
    let _ = std::fs::create_dir_all(path.parent().expect("has a parent"));
    if let Err(e) = std::fs::write(&path, format!("{known}{app}\n")) {
        eprintln!("den-shell: could not write {}: {e}", path.display());
    }
}

/// What the lock screen (another process) shows: `app\tsummary\tbody` per line, newest first, in
/// $XDG_RUNTIME_DIR/den/lock-notes. The text only with `notify.preview = always`.
pub fn lock_file() -> std::path::PathBuf {
    glib::user_runtime_dir().join("den/lock-notes")
}

#[derive(Clone)]
struct Note {
    id: u32,
    app: String,
    /// An icon name or file path, as the app sent it (or its desktop file's icon).
    icon: Option<gio::Icon>,
    summary: String,
    body: String,
    has_default: bool,
    when: glib::DateTime,
}

pub struct Notes {
    list: RefCell<Vec<Note>>,
    next: Cell<u32>,
    conn: RefCell<Option<gio::DBusConnection>>,
    listeners: RefCell<Vec<Box<dyn Fn()>>>,
    banner: gtk::ApplicationWindow,
    /// Bumped per banner, so an old timeout doesn't hide a newer one.
    shown: Cell<u32>,
    center: RefCell<Option<gtk::ApplicationWindow>>,
}

impl Notes {
    pub fn start(app: &gtk::Application) -> Rc<Notes> {
        let banner = layer_window(app, "den-banner", Layer::Overlay, &[Edge::Top, Edge::Right]);
        banner.set_margin(Edge::Top, 8);
        banner.set_margin(Edge::Right, 12);
        banner.set_keyboard_mode(KeyboardMode::None);
        let notes = Rc::new(Notes {
            list: RefCell::default(),
            next: Cell::new(1),
            conn: RefCell::default(),
            listeners: RefCell::default(),
            banner,
            shown: Cell::new(0),
            center: RefCell::default(),
        });
        let n = notes.clone();
        conf::watch(move |_| n.write_lock_file());
        let n = notes.clone();
        gio::bus_own_name(
            gio::BusType::Session,
            IFACE,
            gio::BusNameOwnerFlags::NONE,
            move |conn, _| n.serve(conn),
            |_, _| {},
            // Another daemon (Plasma, mako, dunst) already has the name: Den then shows nothing new.
            |_, name| eprintln!("den-shell: {name} is taken by another notification daemon"),
        );
        notes
    }

    fn serve(self: &Rc<Self>, conn: gio::DBusConnection) {
        let info = gio::DBusNodeInfo::for_xml(XML).expect("valid introspection XML");
        let iface = info.lookup_interface(IFACE).expect("interface in XML");
        let n = self.clone();
        let registered = conn
            .register_object(PATH, &iface)
            .method_call(move |_, _, _, _, method, params, call| match method {
                "GetCapabilities" => call.return_value(Some(&(vec!["body", "actions", "persistence"],).to_variant())),
                "GetServerInformation" => call.return_value(Some(&("Den", "Den", env!("CARGO_PKG_VERSION"), "1.2").to_variant())),
                "CloseNotification" => {
                    if let Some((id,)) = params.get::<(u32,)>() {
                        n.close(id, CLOSED);
                    }
                    call.return_value(None);
                }
                "Notify" => match params.get::<(String, u32, String, String, String, Vec<String>, HashMap<String, glib::Variant>, i32)>() {
                    Some(args) => call.return_value(Some(&(n.notify(args),).to_variant())),
                    None => call.return_error(gio::DBusError::InvalidArgs, "bad Notify arguments"),
                },
                _ => call.return_error(gio::DBusError::UnknownMethod, method),
            })
            .build();
        if let Err(e) = registered {
            eprintln!("den-shell: could not serve notifications: {e}");
        }
        *self.conn.borrow_mut() = Some(conn);
    }

    fn notify(
        self: &Rc<Self>,
        (app, replaces, app_icon, summary, body, actions, hints, timeout): (String, u32, String, String, String, Vec<String>, HashMap<String, glib::Variant>, i32),
    ) -> u32 {
        // Values usually arrive unboxed; unbox the odd one that is still a "v".
        let hint = |k: &str| hints.get(k).map(|v| if v.type_() == glib::VariantTy::VARIANT { v.as_variant().unwrap_or_else(|| v.clone()) } else { v.clone() });
        let critical = hint("urgency").and_then(|v| v.get::<u8>()) == Some(2);
        let desktop = hint("desktop-entry").and_then(|v| v.get::<String>()).and_then(|d| {
            let id = format!("{d}.desktop");
            gio::AppInfo::all().into_iter().find(|a| a.id().is_some_and(|i| i == id))
        });
        let path_or_name = |s: &str| -> Option<gio::Icon> {
            if s.is_empty() {
                None
            } else if let Some(p) = s.strip_prefix("file://").or(s.starts_with('/').then_some(s)) {
                Some(gio::FileIcon::new(&gio::File::for_path(p)).upcast())
            } else {
                Some(gio::ThemedIcon::new(s).upcast())
            }
        };
        let icon = path_or_name(&app_icon)
            .or_else(|| hint("image-path").and_then(|v| v.get::<String>()).and_then(|s| path_or_name(&s)))
            .or_else(|| desktop.as_ref().and_then(|d| d.icon()));
        let app = if app.is_empty() { desktop.map_or_else(|| "Melding".into(), |d| d.name().to_string()) } else { app };
        let key = app_key(&app);
        remember(&key);
        let id = if replaces != 0 && self.list.borrow().iter().any(|n| n.id == replaces) {
            replaces
        } else {
            let id = self.next.get();
            self.next.set(id.wrapping_add(1).max(1));
            id
        };
        let now = glib::DateTime::now_local().expect("local time");
        let (mode, dnd, allowed, repeats, sound) = conf::with(|s| {
            (mode(s, &key), dnd_now(s, conf::minute_of_day()) || (s.bool("dnd.fullscreen", true) && focused_maximized()), s.bool(&format!("dnd.allow.{key}"), false), s.bool("dnd.repeat", false), s.str("sound.alert", "bell").to_owned())
        });
        if mode == Mode::Off {
            return id;
        }
        let repeat = repeats && self.list.borrow().iter().any(|n| n.app == app && now.difference(&n.when).as_seconds() < REPEAT_SECS);
        let through = critical || !dnd || allowed || repeat;
        let note = Note {
            id,
            app,
            icon,
            summary,
            body,
            has_default: actions.chunks(2).any(|a| a[0] == "default"),
            when: now,
        };
        {
            let mut list = self.list.borrow_mut();
            list.retain(|n| n.id != id);
            list.insert(0, note.clone());
            list.truncate(KEEP);
        }
        let center_open = self.center.borrow().as_ref().is_some_and(|c| c.is_visible());
        if through && mode == Mode::BannerSound {
            play(&sound);
        }
        if through && mode != Mode::List && !center_open {
            let ms = match timeout {
                _ if critical => None,
                0 => None,
                t if t < 0 => Some(5000),
                t => Some(t as u32),
            };
            self.show_banner(&note, ms);
        }
        self.changed();
        id
    }

    fn show_banner(self: &Rc<Self>, note: &Note, ms: Option<u32>) {
        let card = self.card(note, 0);
        card.add_css_class("banner");
        panel_in(&card);
        self.banner.set_child(Some(&card));
        self.banner.present();
        let shown = self.shown.get() + 1;
        self.shown.set(shown);
        // shortcut: one banner at a time, a newer one replaces it; stack them if bursts get lost.
        if let Some(ms) = ms {
            // An expired banner stays in the Meldingencentrum, so its app is not told it closed.
            let n = self.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(ms.into()), move || {
                if n.shown.get() == shown {
                    n.banner.set_visible(false);
                }
            });
        }
    }

    fn hide_banner(&self, id: u32) {
        if self.banner.is_visible() && self.banner.child().is_some_and(|c| c.widget_name() == id.to_string()) {
            self.banner.set_visible(false);
        }
    }

    /// Removes a notification and tells its app why.
    fn close(&self, id: u32, reason: u32) {
        let had = {
            let mut list = self.list.borrow_mut();
            let len = list.len();
            list.retain(|n| n.id != id);
            list.len() != len
        };
        self.hide_banner(id);
        if had {
            self.signal("NotificationClosed", (id, reason).to_variant());
            self.changed();
        }
    }

    fn clear(&self) {
        let ids: Vec<u32> = self.list.borrow().iter().map(|n| n.id).collect();
        for id in ids {
            self.close(id, DISMISSED);
        }
    }

    /// A click on a notification: its app's default action, if it has one, then it is done.
    fn activate(&self, id: u32) {
        if self.list.borrow().iter().any(|n| n.id == id && n.has_default) {
            self.signal("ActionInvoked", (id, "default").to_variant());
        }
        self.close(id, DISMISSED);
    }

    fn signal(&self, name: &str, args: glib::Variant) {
        if let Some(conn) = self.conn.borrow().as_ref() {
            let _ = conn.emit_signal(None, PATH, IFACE, name, Some(&args));
        }
    }

    fn changed(&self) {
        for f in self.listeners.borrow().iter() {
            f();
        }
        self.write_lock_file();
    }

    fn write_lock_file(&self) {
        let path = lock_file();
        let (shown, text) = conf::with(|s| (s.bool("lock.notifications", true) && s.bool("notify.lock", true), s.str("notify.preview", "unlocked") == "always"));
        if !shown {
            let _ = std::fs::remove_file(&path);
            return;
        }
        let flat = |t: &str| t.replace(['\t', '\n', '\r'], " ");
        let lines: String = self
            .list
            .borrow()
            .iter()
            .map(|n| format!("{}\t{}\t{}\n", flat(&n.app), flat(&n.summary), if text { flat(&n.body) } else { String::new() }))
            .collect();
        let _ = std::fs::create_dir_all(path.parent().expect("has a parent"));
        if let Err(e) = std::fs::write(&path, lines) {
            eprintln!("den-shell: could not write {}: {e}", path.display());
        }
    }

    /// One notification as in the design; `more` others from the same app stack behind it.
    fn card(self: &Rc<Self>, note: &Note, more: usize) -> gtk::Box {
        let card = hbox(10, "note");
        card.set_widget_name(&note.id.to_string());
        let tile = gtk::Box::builder().css_classes(["note-tile"]).valign(Align::Start).build();
        let img = match &note.icon {
            Some(i) => gtk::Image::from_gicon(i),
            None => icon(BELL, FG, 17),
        };
        img.set_pixel_size(if note.icon.is_some() { 26 } else { 17 });
        img.set_hexpand(true);
        tile.append(&img);
        card.append(&tile);

        let text = vbox(1, "");
        text.set_hexpand(true);
        let head = hbox(8, "");
        let title = label(&note.app, "note-title");
        title.set_hexpand(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        head.append(&title);
        head.append(&label(&ago(&note.when), "note-when"));
        let close = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["note-close"]).valign(Align::Center).build();
        close.update_property(&[gtk::accessible::Property::Label("Melding sluiten")]);
        let (n, id) = (self.clone(), note.id);
        close.connect_clicked(move |_| n.close(id, DISMISSED));
        head.append(&close);
        text.append(&head);
        let body = if conf::with(|s| s.str("notify.preview", "unlocked") == "never") { "" } else { &note.body };
        let line = match (note.summary.is_empty(), body.is_empty()) {
            (false, false) => format!("{} \u{2014} {body}", note.summary),
            (false, true) => note.summary.clone(),
            (true, false) => body.to_owned(),
            (true, true) => "Nieuwe melding".to_owned(),
        };
        let body = label(&line, "note-body");
        body.set_wrap(true);
        body.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body.set_lines(3);
        body.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.append(&body);
        if more > 0 {
            text.append(&label(&format!("+{more} meer van {}", note.app), "note-more"));
            card.add_css_class("stacked");
        }
        card.append(&text);

        let click = gtk::GestureClick::new();
        let (n, id) = (self.clone(), note.id);
        // The close button claims its own clicks, so this only sees clicks on the rest of the card.
        click.connect_released(move |_, _, _, _| n.activate(id));
        card.add_controller(click);
        card
    }
}

/// "nu", "2 min", "1 uur", "Gisteren" or "12 dec".
fn ago(when: &glib::DateTime) -> String {
    let now = glib::DateTime::now_local().expect("local time");
    let mins = now.difference(when).as_minutes();
    let days = now.day_of_year() - when.day_of_year() + 365 * (now.year() - when.year());
    match mins {
        m if m < 1 => "nu".into(),
        m if m < 60 => format!("{m} min"),
        _ if days == 0 => format!("{} uur", mins / 60),
        _ if days == 1 => "Gisteren".into(),
        _ => format!("{} {}", when.day_of_month(), MONTHS[when.month() as usize - 1]),
    }
}

/// The Meldingencentrum panel. It opens from the clock.
pub fn center(app: &gtk::Application, notes: &Rc<Notes>) -> gtk::ApplicationWindow {
    let win = layer_window(app, "den-notifications", Layer::Overlay, &[Edge::Top, Edge::Right]);
    win.set_margin(Edge::Top, 8);
    win.set_margin(Edge::Right, 12);
    win.set_keyboard_mode(KeyboardMode::OnDemand);
    let keys = gtk::EventControllerKey::new();
    let w = win.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            w.set_visible(false);
        }
        glib::Propagation::Proceed
    });
    win.add_controller(keys);

    let panel = vbox(10, "nc");
    panel.set_size_request(380, 520);
    panel.update_property(&[gtk::accessible::Property::Label("Meldingencentrum")]);
    panel_in(&panel);

    // Today
    let today = hbox(14, "nc-today");
    let date = vbox(0, "");
    date.set_size_request(92, -1);
    let weekday = label("", "nc-weekday");
    let day = label("", "nc-day");
    let month = label("", "nc-month");
    date.append(&weekday);
    date.append(&day);
    date.append(&month);
    today.append(&date);
    // shortcut: no calendar source yet; read Evolution Data Server or an .ics file once Den has an agenda.
    let events = label("Geen afspraken", "nc-month");
    events.set_valign(Align::Start);
    events.set_margin_top(4);
    today.append(&events);
    panel.append(&today);

    let head = hbox(0, "nc-head");
    let h = label("Meldingen", "nc-heading");
    h.set_hexpand(true);
    head.append(&h);
    let clear = button(&label("Wis alles", ""), "Wis alles", "nc-clear");
    let n = notes.clone();
    clear.connect_clicked(move |_| n.clear());
    head.append(&clear);
    panel.append(&head);

    let list = vbox(10, "");
    let scroll = gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    panel.append(&scroll);
    win.set_child(Some(&panel));

    let fill = {
        let (n, list, clear) = (notes.clone(), list.clone(), clear.clone());
        move || {
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            // Newest first, one card per app with the rest stacked behind it.
            let notes = n.list.borrow().clone();
            let mut seen: Vec<&str> = Vec::new();
            for note in &notes {
                if seen.contains(&note.app.as_str()) {
                    continue;
                }
                seen.push(&note.app);
                let more = notes.iter().filter(|o| o.app == note.app).count() - 1;
                list.append(&n.card(note, more));
            }
            if notes.is_empty() {
                let empty = label("Geen meldingen", "nc-empty");
                empty.set_xalign(0.5);
                list.append(&empty);
            }
            clear.set_visible(!notes.is_empty());
        }
    };
    let f = fill.clone();
    let w = win.clone();
    notes.listeners.borrow_mut().push(Box::new(move || {
        if w.is_visible() {
            f();
        }
    }));
    // Dates and "2 min" are fresh each time it opens.
    let n = notes.clone();
    win.connect_map(move |_| {
        let now = glib::DateTime::now_local().expect("local time");
        weekday.set_text(&WEEKDAYS[now.day_of_week() as usize - 1].to_uppercase());
        day.set_text(&now.day_of_month().to_string());
        month.set_text(MONTHS_LONG[now.month() as usize - 1]);
        n.banner.set_visible(false);
        fill();
    });
    *notes.center.borrow_mut() = Some(win.clone());
    win
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_and_schedule() {
        let s = Settings::parse("notify.app.Mail = list\nnotify.app.Spel = off\nnotify.app.Chat = banner\nnotify.app.X = loud\ndnd.schedule = true\ndnd.from = 23:30");
        assert_eq!(mode(&s, "Mail"), Mode::List);
        assert_eq!(mode(&s, "Spel"), Mode::Off);
        assert_eq!(mode(&s, "Chat"), Mode::Banner);
        assert_eq!(mode(&s, "X"), Mode::BannerSound);
        assert_eq!(mode(&s, "Nieuw"), Mode::BannerSound);
        assert!(dnd_now(&s, 23 * 60 + 45));
        assert!(dnd_now(&s, 60));
        assert!(!dnd_now(&s, 23 * 60));
        assert!(!dnd_now(&Settings::default(), 60));
        assert_eq!(app_key(" Mail=#x\n"), "Mailx");
    }

    #[test]
    fn ago_reads_like_the_design() {
        let now = glib::DateTime::now_local().unwrap();
        assert_eq!(ago(&now), "nu");
        assert_eq!(ago(&now.add_minutes(-2).unwrap()), "2 min");
        assert_eq!(ago(&now.add_days(-1).unwrap()), "Gisteren");
    }
}
