//! Den shell: top bar, dock and control center as layer-shell surfaces.
//! `den-shell --lock` is the lock screen instead (started by den-compositor).

mod apps;
mod conf;
mod lock;
mod notify;
mod osd;
mod panels;
mod polkit;
mod shot;
mod tray;
mod wallpaper;

use gtk::prelude::*;
use gtk::{gio, glib, Align, Orientation};
use den_ipc::{settings::Settings, Command as DenCommand, State};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::rc::Rc;

const ACCENT: &str = "#6fbf9a";
const FG: &str = "#ecefed";
const WHITE: &str = "#ffffff";
const DARK: &str = "#0d211d";

const LOGO: &str = r#"<path d="M12 2.5L21.5 12L12 21.5L2.5 12z" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linejoin="round"/><path d="M12 8l4 4-4 4-4-4z" fill="currentColor"/>"#;
const WIFI: &str = "M2.5 9a14 14 0 0 1 19 0M5.5 12.5a9.5 9.5 0 0 1 13 0M8.6 16a5 5 0 0 1 6.8 0M12 19.5h.01";
const SPEAKER: &str = "M4 9.5h3.5L12 5.5v13l-4.5-4H4zM15.5 9a4 4 0 0 1 0 6M18.5 6.5a8 8 0 0 1 0 11";
const SEARCH: &str = "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13M15.5 15.5L20 20";
const SWITCHES: &str = "M7 4h10a3 3 0 0 1 0 6H7a3 3 0 0 1 0-6M7 14h10a3 3 0 0 1 0 6H7a3 3 0 0 1 0-6M16.5 7h.01M7.5 17h.01";
const SUN: &str = "M12 8a4 4 0 1 0 0 8a4 4 0 1 0 0-8M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4";
const MUSIC: &str = "M9 18V6l10-2v12M9 18a2.5 2.5 0 1 1-5 0a2.5 2.5 0 1 1 5 0M19 16a2.5 2.5 0 1 1-5 0a2.5 2.5 0 1 1 5 0";

/// Dock apps: (label, tile gradient top and bottom, sheen on its top half, art, art size, command,
/// Wayland app_id), as in the design. Art is SVG in a 24 box; the terminal's (empty) is a little screen.
/// The calendar tile sits after the first five. The app_id links a tile to its windows; Foto's opens a
/// folder in Dolphin, so it has none of its own.
const DOCK_APPS: &[(&str, &str, &str, f32, &str, i32, &str, &str)] = &[
    ("Bestanden", "#6db6f2", "#2b6fc0", 0.18, r##"<path d="M3 7.5A1.5 1.5 0 0 1 4.5 6H9l2 2h8.5A1.5 1.5 0 0 1 21 9.5v8A1.5 1.5 0 0 1 19.5 19h-15A1.5 1.5 0 0 1 3 17.5z" fill="#ffffff" fill-opacity="0.95" stroke-opacity="0.95" stroke="#ffffff" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/>"##, 32, "xdg-open ~", "org.kde.dolphin"),
    ("Terminal", "#3a4240", "#171c1b", 0.14, "", 0, "kitty", "kitty"),
    ("Browser", "#f2a25c", "#c4521f", 0.18, r##"<path d="M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M3 12h18M12 3c2.5 2.7 3.8 5.7 3.8 9s-1.3 6.3-3.8 9c-2.5-2.7-3.8-5.7-3.8-9S9.5 5.7 12 3" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"##, 32, "xdg-open https://", "google-chrome"),
    ("Mail", "#68b0f0", "#2569b8", 0.18, r##"<path d="M3.5 6h17v12h-17zM3.5 6.5l8.5 6.5 8.5-6.5" fill="#ffffff" fill-opacity="0.95" stroke="#2a6db8" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"##, 32, "xdg-open mailto:", "thunderbird"),
    ("Berichten", "#6fd69a", "#269358", 0.18, r##"<path d="M12 4c4.7 0 8.5 3.1 8.5 7s-3.8 7-8.5 7c-1 0-2-.1-2.9-.4L5 20l1.1-3.6C4.4 15 3.5 13.1 3.5 11c0-3.9 3.8-7 8.5-7z" fill="#ffffff" stroke="#ffffff" stroke-width="1" stroke-linecap="round" stroke-linejoin="round"/>"##, 32, "", ""),
    ("Muziek", "#ff7a94", "#d42f55", 0.18, r##"<path d="M9 18V6l10-2v12M9 18a2.5 2.5 0 1 1-5 0a2.5 2.5 0 1 1 5 0M19 16a2.5 2.5 0 1 1-5 0a2.5 2.5 0 1 1 5 0" fill="none" stroke="#ffffff" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"##, 32, "", ""),
    ("Foto\u{2019}s", "#ffffff", "#e4e9e7", 0.00, r##"<g transform="scale(0.6667)"><circle cx="24.5" cy="11.5" r="4.5" fill="#e2a96b"/><path d="M3 30l10-13 7 9 4-5 9 9z" fill="#3c8a6c"/><path d="M13 17l7 9-3.5 4H3z" fill="#2f6a55"/></g>"##, 36, "xdg-open ~/Pictures", ""),
    ("Code", "#7d8ff0", "#3446b0", 0.18, r##"<path d="M8 7l-5 5 5 5M16 7l5 5-5 5M14 4.5l-4 15" fill="none" stroke="#ffffff" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/>"##, 32, "", ""),
    ("Instellingen", "#a3aba8", "#5d6663", 0.18, r##"<path d="M12 8.5a3.5 3.5 0 1 0 0 7a3.5 3.5 0 1 0 0-7M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1" fill="none" stroke="#ffffff" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"##, 32, "den-settings", "dev.den.Settings"),
];
/// After the separator, on no tile: (label, art, size, command).
const DOCK_PLACES: &[(&str, &str, i32, &str)] = &[
    ("Downloads", r##"<defs><linearGradient id="dl" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#5aa7e8"/><stop offset="1" stop-color="#2f78c4"/></linearGradient></defs><g transform="scale(0.5) translate(0 2)"><rect x="6" y="2" width="34" height="40" rx="4" fill="#e9edeb" transform="rotate(-10 23 22)"/><rect x="9" y="1" width="34" height="40" rx="4" fill="#f6f8f7" transform="rotate(6 26 21)"/><rect x="2" y="14" width="44" height="30" rx="6" fill="url(#dl)"/><path d="M12 5v11M7 11l5 5 5-5" transform="translate(15 20) scale(0.75)" fill="none" stroke="#ffffff" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></g>"##, 48, "xdg-open ~/Downloads"),
    ("Prullenbak", r##"<g transform="scale(0.5714) translate(2 0)"><path d="M6 8h26l-3 31H9z" fill="#ebf0ee" fill-opacity="0.18" stroke="#f5f8f6" stroke-opacity="0.85" stroke-width="1.6" stroke-linejoin="round"/><path d="M12.5 13l1.5 22M19 13v22M25.5 13l-1.5 22M8 20h22M8.7 27h20.6" fill="none" stroke="#f5f8f6" stroke-opacity="0.5" stroke-width="1.1"/><rect x="4" y="5" width="30" height="4" rx="2" fill="#f5f8f6" fill-opacity="0.85"/></g>"##, 46, "xdg-open trash:///"),
];

const DAYS: [&str; 7] = ["ma", "di", "wo", "do", "vr", "za", "zo"];
const MONTHS: [&str; 12] = ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"];

fn main() -> glib::ExitCode {
    if std::env::args().any(|a| a == "--lock") {
        return lock::run_lock();
    }
    // `den-shell --launcher` (Super+Space) hands its command line to the running shell and exits.
    let app = gtk::Application::builder().application_id("dev.den.Shell").flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    app.connect_command_line(|app, cmd| {
        if app.windows().is_empty() {
            conf::start();
            load_css();
            follow_theme();
            wallpaper::start(app);
            polkit::start(app);
            let hub = Hub::connect();
            hub.on_change(|state| REDUCE.set(state.reduce_motion));
            let notes = notify::Notes::start(app);
            let nc = notify::center(app, &notes);
            let cc = control_center(app, &hub);
            bar(app, &cc, &nc, &hub);
            let apps = apps::Apps::new(app);
            dock(app, &hub, &apps);
            APPS.set(Some(apps));
            HUB.set(Some(hub));
        }
        let args = cmd.arguments();
        if args.iter().any(|a| a == "--launcher") {
            panels::launcher(app);
        }
        if args.iter().any(|a| a == "--apps") {
            APPS.with_borrow(|a| a.as_ref().map(|a| a.toggle()));
        }
        if args.iter().any(|a| a == "--shot") {
            HUB.with_borrow(|h| h.as_ref().map(|h| shot::pick(app, h)));
        }
        if let Some(what) = args.iter().skip_while(|a| *a != "--osd").nth(1) {
            osd::key(app, &what.to_string_lossy());
        }
        glib::ExitCode::SUCCESS
    });
    app.run()
}

thread_local! {
    /// Verminder beweging, as Den last reported it.
    static REDUCE: Cell<bool> = const { Cell::new(false) };
    /// The app launcher, for `den-shell --apps`.
    static APPS: RefCell<Option<Rc<apps::Apps>>> = const { RefCell::new(None) };
    /// The compositor link, for `den-shell --shot`.
    static HUB: RefCell<Option<Rc<Hub>>> = const { RefCell::new(None) };
    /// `dock.size` and `dock.magnify`.
    static DOCK_SIZE: Cell<f64> = const { Cell::new(54.0) };
    static MAGNIFY: Cell<bool> = const { Cell::new(true) };
}

/// Plays the design's panel opening each time `w` appears: 160 ms grow from 96% and fade in,
/// or only a 140 ms fade with Verminder beweging.
fn panel_in(w: &impl IsA<gtk::Widget>) {
    w.connect_map(|w| w.add_css_class(if REDUCE.get() { "fade-in" } else { "panel-in" }));
    w.connect_unmap(|w| {
        w.remove_css_class("panel-in");
        w.remove_css_class("fade-in");
    });
}

/// style.css with the accent, font and dock size from the settings, plus what is generated.
fn css(s: &Settings) -> String {
    let accent = conf::accent(s);
    let rgb: Vec<String> = [1, 3, 5].iter().map(|&i| u8::from_str_radix(&accent[i..i + 2], 16).unwrap_or(0).to_string()).collect();
    let mut css = include_str!("style.css")
        .replace("#6fbf9a", &accent)
        .replace("111, 191, 154", &rgb.join(", "))
        .replace("font-family: Inter,", &format!("font-family: \"{}\",", conf::font(s)));
    for (i, (_, top, bottom, sheen, ..)) in DOCK_APPS.iter().enumerate() {
        css += &format!(
            "window.den .tile-{i} {{ background-image: linear-gradient(180deg, rgba(255, 255, 255, {sheen}), rgba(255, 255, 255, 0) 50%), linear-gradient(180deg, {top}, {bottom}); }}\n"
        );
    }
    let n = s.num("dock.size", 54.0, 32.0, 80.0);
    let k = n / 54.0;
    css += &format!(
        "window.den .tile, window.den .calendar {{ min-width: {n}px; min-height: {n}px; border-radius: {r:.0}px; }}\n\
         .cal-day {{ font-size: {d:.0}px; }} .cal-month {{ font-size: {m:.1}px; }}\n\
         .dock-sep {{ min-height: {sep}px; }} .dock.side .dock-sep {{ min-width: {sep}px; }}\n",
        r = 13.0 * k,
        d = 27.0 * k,
        m = 9.0 * k,
        sep = n - 10.0,
    );
    if !s.bool("dock.dots", true) {
        css += ".dock-dot.running { background-color: transparent; }\n";
    }
    for (name, base, low, high) in wallpaper::BUILT_IN {
        css += &format!(
            ".wp-{name} {{ background-color: {base}; background-image: radial-gradient(circle farthest-side at 15% 90%, alpha({low}, 0.95), transparent), radial-gradient(circle farthest-side at 85% 10%, alpha({high}, 0.95), transparent); }}\n"
        );
    }
    css
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().expect("no display"),
        &provider,
        // Above the user's gtk.css (KDE writes Breeze there); every rule is scoped to window.den.
        gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
    );
    let last = RefCell::new(String::new());
    conf::watch(move |s| {
        let css = css(s);
        if *last.borrow() != css {
            provider.load_from_string(&css); // restyles everything, so only when it changed
            *last.borrow_mut() = css;
        }
    });
}

/// Apps follow `appearance.theme`: GTK 4 and the portal (Chrome, Electron, libadwaita) read gsettings,
/// GTK 3 its settings.ini. The shell itself stays dark.
fn follow_theme() {
    let last = Cell::new(None);
    conf::watch_timed(move |s| {
        let dark = conf::dark(s, conf::minute_of_day());
        if last.replace(Some(dark)) == Some(dark) {
            return;
        }
        run(&format!("gsettings set org.gnome.desktop.interface color-scheme {}", if dark { "prefer-dark" } else { "default" }));
        let ini = glib::user_config_dir().join("gtk-3.0/settings.ini");
        let text = std::fs::read_to_string(&ini).unwrap_or_default();
        let _ = std::fs::create_dir_all(ini.parent().expect("has a parent"));
        if let Err(e) = std::fs::write(&ini, conf::gtk3_ini(&text, dark)) {
            eprintln!("den-shell: could not write {}: {e}", ini.display());
        }
    });
}

/// Plays a sound from the freedesktop sound theme, by name.
fn play(name: &str) {
    let n = glib::shell_quote(name);
    let n = n.to_string_lossy();
    run(&format!("canberra-gtk-play -i {n} || pw-play /usr/share/sounds/freedesktop/stereo/{n}.oga"));
}

// ---------- compositor link ----------

/// Live window/workspace state from den-compositor over `$DEN_SOCKET`. Without it (e.g. on
/// another compositor) the shell still runs and shows the design's static defaults.
#[derive(Default)]
struct Hub {
    state: RefCell<State>,
    writer: RefCell<Option<UnixStream>>,
    listeners: RefCell<Vec<Box<dyn Fn(&State)>>>,
}

impl Hub {
    fn connect() -> Rc<Self> {
        let hub = Rc::new(Hub::default());
        let Some(path) = std::env::var_os(den_ipc::SOCKET_ENV) else { return hub };
        let (stream, reader) = match UnixStream::connect(&path).and_then(|s| Ok((s.try_clone()?, s))) {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("den-shell: no compositor link: {e}");
                return hub;
            }
        };
        *hub.writer.borrow_mut() = Some(stream);
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<State>(&line) {
                    Ok(state) => {
                        if tx.send_blocking(state).is_err() {
                            break;
                        }
                    }
                    Err(e) => eprintln!("den-shell: bad state line: {e}"),
                }
            }
        });
        let h = hub.clone();
        glib::spawn_future_local(async move {
            while let Ok(state) = rx.recv().await {
                for f in h.listeners.borrow().iter() {
                    f(&state);
                }
                *h.state.borrow_mut() = state;
            }
        });
        hub
    }

    fn on_change(&self, f: impl Fn(&State) + 'static) {
        self.listeners.borrow_mut().push(Box::new(f));
    }

    /// Sends a command; false when there is no compositor link.
    fn send(&self, cmd: DenCommand) -> bool {
        let mut writer = self.writer.borrow_mut();
        let Some(stream) = writer.as_mut() else { return false };
        let line = serde_json::to_string(&cmd).expect("command serializes") + "\n";
        if stream.write_all(line.as_bytes()).is_err() {
            *writer = None;
            return false;
        }
        true
    }
}

// ---------- small helpers ----------

fn svg(inner: &str, color: &str, size: i32) -> gtk::Image {
    let inner = inner.replace("currentColor", color);
    let src = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">{inner}</svg>"#);
    let img = gtk::Image::from_paintable(Some(&gtk::Svg::from_bytes(&glib::Bytes::from_owned(src))));
    img.set_pixel_size(size);
    img
}

/// A stroked line icon from one SVG path, like every icon in the design.
fn icon(d: &str, color: &str, size: i32) -> gtk::Image {
    svg(&format!(r#"<path d="{d}" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#), color, size)
}

fn hbox(spacing: i32, class: &str) -> gtk::Box {
    let b = gtk::Box::new(Orientation::Horizontal, spacing);
    if !class.is_empty() {
        b.add_css_class(class);
    }
    b
}

fn vbox(spacing: i32, class: &str) -> gtk::Box {
    let b = hbox(spacing, class);
    b.set_orientation(Orientation::Vertical);
    b
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    if !class.is_empty() {
        l.add_css_class(class);
    }
    l
}

fn button(child: &impl IsA<gtk::Widget>, name: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::builder().child(child).css_classes([class]).build();
    b.update_property(&[gtk::accessible::Property::Label(name)]);
    b
}

/// Fire-and-forget through `sh -c`; glib reaps the child.
fn run(cmd: &str) {
    if !cmd.is_empty() {
        let _ = glib::spawn_command_line_async(format!("sh -c {}", glib::shell_quote(cmd).to_string_lossy()));
    }
}

/// Runs a command and returns its trimmed stdout when it succeeds.
fn output(cmd: &str) -> Option<String> {
    let out = Command::new("sh").arg("-c").arg(cmd).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn layer_window(app: &gtk::Application, namespace: &str, layer: Layer, anchors: &[Edge]) -> gtk::ApplicationWindow {
    let win = gtk::ApplicationWindow::new(app);
    win.add_css_class("den");
    win.init_layer_shell();
    win.set_namespace(Some(namespace));
    win.set_layer(layer);
    for edge in anchors {
        win.set_anchor(*edge, true);
    }
    win
}

// ---------- top bar ----------

fn bar(app: &gtk::Application, cc: &gtk::ApplicationWindow, nc: &gtk::ApplicationWindow, hub: &Rc<Hub>) {
    let win = layer_window(app, "den-bar", Layer::Top, &[Edge::Top, Edge::Left, Edge::Right]);
    win.auto_exclusive_zone_enable();

    let menu = hbox(4, "");
    let logo_art = svg(LOGO, ACCENT, 16);
    follow_accent(&logo_art, |c| svg(LOGO, c, 16));
    let logo = button(&logo_art, "Systeemmenu", "bar-btn");
    let (a, h) = (app.clone(), hub.clone());
    logo.connect_clicked(move |_| panels::power_menu(&a, &h));
    menu.append(&logo);
    let app_name = label("Den", "app-name");
    menu.append(&app_name);
    let menus = bar_menus(&win, app, hub);
    for m in &menus {
        menu.append(m);
    }

    let status = hbox(6, "");
    let workspaces = hbox(4, "workspaces");
    workspaces.set_valign(Align::Center);
    workspaces.set_margin_end(8);
    let dots: Vec<gtk::Button> = ["ws-active", "ws", "ws", "ws-empty"]
        .iter()
        .enumerate()
        .map(|(i, class)| {
            let b = button(&hbox(0, ""), &format!("Werkruimte {}", i + 1), class);
            let hub = hub.clone();
            b.connect_clicked(move |_| {
                hub.send(DenCommand::Workspace(i));
            });
            workspaces.append(&b);
            b
        })
        .collect();
    status.append(&workspaces);
    hub.on_change(move |state| {
        for (i, dot) in dots.iter().enumerate() {
            let class = if i == state.active {
                "ws-active"
            } else if state.windows.iter().any(|w| w.workspace == i) {
                "ws"
            } else {
                "ws-empty"
            };
            dot.set_css_classes(&[class]);
        }
        app_name.set_text(&state.focused().map_or_else(|| "Den".to_owned(), |w| den_ipc::app_name(&w.app_id)));
    });

    let tray = tray::Tray::start();
    let sep = hbox(0, "tray-sep");
    sep.set_valign(Align::Center);
    tray.row.bind_property("visible", &sep, "visible").sync_create().build();
    status.append(&tray.row);
    status.append(&sep);
    std::mem::forget(tray); // lives as long as the bar
    if let Some(dir) = battery_dir() {
        status.append(&battery(dir));
    }
    let cc_btn = button(&icon(SWITCHES, FG, 16), "Bedieningspaneel", "bar-btn");
    for (name, d) in [("Wifi", WIFI), ("Geluid", SPEAKER)] {
        let b = button(&icon(d, FG, 16), name, "bar-btn");
        let (cc, n) = (cc.clone(), nc.clone());
        b.connect_clicked(move |_| {
            n.set_visible(false);
            toggle_window(&cc);
        });
        status.append(&b);
    }
    let search = button(&icon(SEARCH, FG, 16), "Zoeken", "bar-btn");
    let a = app.clone();
    search.connect_clicked(move |_| panels::launcher(&a));
    status.append(&search);
    let (c, n) = (cc.clone(), nc.clone());
    cc_btn.connect_clicked(move |_| {
        n.set_visible(false);
        toggle_window(&c);
    });
    let b = cc_btn.clone();
    cc.connect_visible_notify(move |w| {
        if w.is_visible() { b.add_css_class("on") } else { b.remove_css_class("on") }
    });
    status.append(&cc_btn);

    // The clock opens the Meldingencentrum, one panel at a time on the right.
    let clock = label("", "");
    let clock_btn = button(&clock, "Meldingencentrum", "clock");
    let (c, n) = (cc.clone(), nc.clone());
    clock_btn.connect_clicked(move |_| {
        c.set_visible(false);
        toggle_window(&n);
    });
    let b = clock_btn.clone();
    nc.connect_visible_notify(move |w| {
        if w.is_visible() { b.add_css_class("on") } else { b.remove_css_class("on") }
    });
    status.append(&clock_btn);
    tick(move |now| clock.set_text(&conf::with(|s| conf::clock_text(s.str("bar.clock", "day-date-time"), now))));

    let row = gtk::CenterBox::new();
    row.add_css_class("bar");
    row.set_start_widget(Some(&menu));
    row.set_end_widget(Some(&status));
    win.set_child(Some(&row));

    let (cc, nc) = (cc.clone(), nc.clone());
    let hider = Hider::new(app, &win, Edge::Top, move || cc.is_visible() || nc.is_visible() || menus.iter().any(|m| m.is_active()));
    let (w, h) = (win.clone(), hider.clone());
    conf::watch(move |s| {
        workspaces.set_visible(s.bool("bar.workspaces", true));
        let hide = s.bool("bar.autohide", false);
        if hide != hider.on.get() {
            // Hidden, it must not push windows down when it shows up.
            if hide { win.set_exclusive_zone(0) } else { win.auto_exclusive_zone_enable() }
            hider.set(hide);
        }
    });
    if !h.on.get() {
        w.present();
    }
}

/// Keeps an image in the accent colour, redrawn by `draw`.
fn follow_accent(img: &gtk::Image, draw: impl Fn(&str) -> gtk::Image + 'static) {
    let img = img.clone();
    conf::watch(move |s| img.set_paintable(draw(&conf::accent(s)).paintable().as_ref()));
}

/// Autohide for a panel along a screen edge: hidden until the pointer touches that edge (a 2 px strip
/// there), hidden again a moment after it leaves both, unless `busy` (a menu or panel of it is open).
struct Hider {
    win: gtk::ApplicationWindow,
    strip: gtk::ApplicationWindow,
    on: Cell<bool>,
    in_win: Cell<bool>,
    in_strip: Cell<bool>,
    busy: Box<dyn Fn() -> bool>,
}

impl Hider {
    fn new(app: &gtk::Application, win: &gtk::ApplicationWindow, edge: Edge, busy: impl Fn() -> bool + 'static) -> Rc<Hider> {
        let strip = layer_window(app, "den-edge", Layer::Overlay, &[]);
        strip.set_keyboard_mode(KeyboardMode::None);
        let line = hbox(0, "");
        line.set_size_request(2, 2);
        strip.set_child(Some(&line));
        let h = Rc::new(Hider {
            win: win.clone(),
            strip,
            on: Cell::new(false),
            in_win: Cell::new(false),
            in_strip: Cell::new(false),
            busy: Box::new(busy),
        });
        h.set_edge(edge);
        for (w, inside) in [(&h.strip, true), (win, false)] {
            let motion = gtk::EventControllerMotion::new();
            let hh = h.clone();
            motion.connect_enter(move |_, _, _| {
                hh.flag(inside).set(true);
                if inside && hh.on.get() {
                    hh.win.present();
                    hh.later(1500);
                }
            });
            let hh = h.clone();
            motion.connect_leave(move |_| {
                hh.flag(inside).set(false);
                hh.later(500);
            });
            w.add_controller(motion);
        }
        h
    }

    fn flag(&self, strip: bool) -> &Cell<bool> {
        if strip { &self.in_strip } else { &self.in_win }
    }

    /// The strip lies along `edge`.
    fn set_edge(&self, edge: Edge) {
        for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let across = matches!((edge, e), (Edge::Top | Edge::Bottom, Edge::Left | Edge::Right) | (Edge::Left | Edge::Right, Edge::Top | Edge::Bottom));
            self.strip.set_anchor(e, e == edge || across);
        }
    }

    fn set(&self, on: bool) {
        self.on.set(on);
        self.strip.set_visible(on);
        if on { self.win.set_visible(false) } else { self.win.present() }
    }

    fn later(self: &Rc<Self>, ms: u64) {
        let h = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
            if !h.on.get() || h.in_win.get() || h.in_strip.get() {
                return;
            }
            if (h.busy)() {
                h.later(1000);
            } else {
                h.win.set_visible(false);
            }
        });
    }
}

/// Shell, Wijzig, Weergave, Venster and Help: Den's own actions, on the focused window where it applies.
fn bar_menus(win: &gtk::ApplicationWindow, app: &gtk::Application, hub: &Rc<Hub>) -> Vec<gtk::MenuButton> {
    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, param: Option<&glib::VariantTy>, f: Box<dyn Fn(Option<&glib::Variant>)>| {
        let action = gio::SimpleAction::new(name, param);
        action.connect_activate(move |_, v| f(v));
        group.add_action(&action);
    };
    let send = |cmd: DenCommand| {
        let h = hub.clone();
        Box::new(move |_: Option<&glib::Variant>| { h.send(cmd.clone()); }) as Box<dyn Fn(Option<&glib::Variant>)>
    };
    let num = |v: Option<&glib::Variant>| v.and_then(|v| v.get::<i32>()).filter(|n| (0..4).contains(n)).map(|n| n as usize);
    add("settings", None, Box::new(|_| run("den-settings")));
    add("lock", None, send(DenCommand::Lock));
    let (a, h) = (app.clone(), hub.clone());
    add("power", None, Box::new(move |_| panels::power_menu(&a, &h)));
    let a = app.clone();
    add("search", None, Box::new(move |_| panels::launcher(&a)));
    add("terminal", None, Box::new(|_| run("kitty")));
    add("overview", None, send(DenCommand::Overview));
    add("minimize", None, send(DenCommand::Minimize));
    add("maximize", None, send(DenCommand::Maximize));
    add("close", None, send(DenCommand::Close));
    let h = hub.clone();
    add("ctrl", Some(glib::VariantTy::STRING), Box::new(move |v| {
        if let Some(c) = v.and_then(|v| v.str()).and_then(|s| s.chars().next()) {
            h.send(DenCommand::Ctrl(c));
        }
    }));
    let h = hub.clone();
    add("workspace", Some(glib::VariantTy::INT32), Box::new(move |v| {
        if let Some(n) = num(v) {
            h.send(DenCommand::Workspace(n));
        }
    }));
    let h = hub.clone();
    add("move", Some(glib::VariantTy::INT32), Box::new(move |v| {
        if let Some(n) = num(v) {
            h.send(DenCommand::MoveTo(n));
        }
    }));
    win.insert_action_group("den", Some(&group));

    // (label, detailed action, shortcut shown); an empty action starts a new section.
    let menu = |items: &[(&str, &str, &str)]| {
        let menu = gio::Menu::new();
        let mut section = gio::Menu::new();
        for (text, action, accel) in items {
            if action.is_empty() {
                menu.append_section(None, &section);
                section = gio::Menu::new();
                continue;
            }
            let item = gio::MenuItem::new(Some(text), Some(&format!("den.{action}")));
            if !accel.is_empty() {
                item.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            section.append_item(&item);
        }
        menu.append_section(None, &section);
        menu
    };
    let workspaces: Vec<(String, String, String)> =
        (0..4).map(|n| (format!("Werkruimte {}", n + 1), format!("workspace({n})"), format!("<Super>{}", n + 1))).collect();
    let moves: Vec<(String, String, String)> =
        (0..4).map(|n| (format!("Naar werkruimte {}", n + 1), format!("move({n})"), format!("<Super><Shift>{}", n + 1))).collect();
    fn borrow(v: &[(String, String, String)]) -> Vec<(&str, &str, &str)> {
        v.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())).collect()
    }
    let sep = ("", "", "");
    let menus = [
        ("Shell", menu(&[("Instellingen\u{2026}", "settings", ""), ("Zoeken\u{2026}", "search", "<Super>space"), sep, ("Vergrendelen", "lock", "<Super>l"), ("Afmelden\u{2026}", "power", "")])),
        ("Wijzig", menu(&[
            ("Ongedaan maken", "ctrl::z", "<Ctrl>z"),
            sep,
            ("Knippen", "ctrl::x", "<Ctrl>x"),
            ("Kopi\u{eb}ren", "ctrl::c", "<Ctrl>c"),
            ("Plakken", "ctrl::v", "<Ctrl>v"),
            sep,
            ("Alles selecteren", "ctrl::a", "<Ctrl>a"),
        ])),
        ("Weergave", menu(&[[("Overzicht", "overview", "<Super>Tab"), sep].as_slice(), &borrow(&workspaces)].concat())),
        ("Venster", menu(&[[("Minimaliseren", "minimize", ""), ("Maximaliseren", "maximize", ""), ("Sluiten", "close", "<Super>q"), sep].as_slice(), &borrow(&moves)].concat())),
        ("Help", menu(&[("Terminal openen", "terminal", "<Super>Return"), ("Zoeken", "search", "<Super>space"), ("Overzicht", "overview", "<Super>Tab"), ("Vergrendelen", "lock", "<Super>l")])),
    ];
    menus
        .into_iter()
        .map(|(name, model)| gtk::MenuButton::builder().label(name).menu_model(&model).css_classes(["menu-item"]).build())
        .collect()
}

fn toggle_window(win: &gtk::ApplicationWindow) {
    if win.is_visible() { win.set_visible(false) } else { win.present() }
}

/// Calls `f` now and then every second with the local time.
fn tick(f: impl Fn(&glib::DateTime) + 'static) {
    let update = move || {
        if let Ok(now) = glib::DateTime::now_local() {
            f(&now);
        }
        glib::ControlFlow::Continue
    };
    update();
    glib::timeout_add_seconds_local(1, update);
}

// ---------- dock ----------

fn dock(app: &gtk::Application, hub: &Rc<Hub>, apps: &Rc<apps::Apps>) {
    // Overlay, so it stays above the app launcher (Top) as in the design.
    // Full width and a fixed height: magnifying and bouncing then never resize the surface, which
    // cost a round trip to Den per pointer move and made the dock judder.
    // On the side it is as tall as the screen and as wide as that, its anchors follow dock.position.
    let win = layer_window(app, "den-dock", Layer::Overlay, &[]);

    let row = hbox(4, "dock");
    // Fill the window so the alignment (set with the position) puts the dock at its edge.
    row.set_vexpand(true);
    row.set_hexpand(true);
    // Tiles grow under the pointer (magnification), with their icon.
    let tiles: Rc<RefCell<Vec<(gtk::Widget, Option<(gtk::Image, i32)>)>>> = Rc::default();
    // Every app tile by app_id, for Den to aim open and minimise animations at.
    let icons: Rc<RefCell<Vec<(String, gtk::Widget)>>> = Rc::default();
    let apps_tile = apps::dock_tile(apps);
    apps.set_origin(&apps_tile, &win);
    let art = apps_tile.child().and_then(|c| c.downcast::<gtk::Image>().ok()).map(|i| (i, 30));
    tiles.borrow_mut().push((apps_tile.clone().upcast(), art));
    let (slot, _) = dock_slot(&apps_tile);
    row.append(&slot);
    for (i, (name, _, _, _, art, size, cmd, app_id)) in DOCK_APPS.iter().enumerate() {
        if i == 5 {
            row.append(&dock_slot(&calendar_tile()).0);
        }
        let (b, img) = if art.is_empty() {
            // The terminal: a little dark screen with a prompt (SVG here draws no text).
            let screen = hbox(0, "term");
            screen.append(&label(">_", "term-prompt"));
            (button(&screen, name, "tile"), None)
        } else {
            let img = svg(art, WHITE, *size);
            (button(&img, name, "tile"), Some((img, *size)))
        };
        b.set_tooltip_text(Some(name));
        tiles.borrow_mut().push((b.clone().upcast(), img));
        b.add_css_class(&format!("tile-{i}"));
        let (h, tile) = (hub.clone(), b.clone());
        b.connect_clicked(move |_| {
            if !focus_next(&h, app_id) && !cmd.is_empty() {
                run(cmd);
                bounce(&tile, if app_id.is_empty() { 1 } else { 10 });
            }
        });
        if !app_id.is_empty() {
            icons.borrow_mut().push((app_id.to_string(), b.clone().upcast()));
        }
        let (slot, dot) = dock_slot(&b);
        let tile = b.clone();
        hub.on_change(move |state| {
            if !app_id.is_empty() && state.windows.iter().any(|w| w.app_id == *app_id) {
                dot.add_css_class("running");
                tile.remove_css_class("launching"); // the first window is there
            } else {
                dot.remove_css_class("running");
            }
        });
        row.append(&slot);
    }
    // Running apps that are not pinned, as on macOS: between the pinned apps and the separator.
    let running = hbox(4, "");
    row.append(&running);
    let recent = running.clone();
    let (h, t, ic) = (hub.clone(), tiles.clone(), icons.clone());
    let shown: Rc<RefCell<Vec<(String, gtk::Box, gtk::Widget)>>> = Rc::default();
    hub.on_change(move |state| {
        let wanted = unpinned(state);
        shown.borrow_mut().retain(|(id, slot, tile)| {
            let keep = wanted.contains(id);
            if !keep {
                running.remove(slot);
                t.borrow_mut().retain(|(w, _)| w != tile);
                ic.borrow_mut().retain(|(_, w)| w != tile);
            }
            keep
        });
        for id in wanted {
            if shown.borrow().iter().any(|(s, ..)| *s == id) {
                continue;
            }
            let info = desktop_entry(&id);
            let name = info.as_ref().map_or_else(|| den_ipc::app_name(&id), |i| i.name().to_string());
            let img = info.as_ref().and_then(|i| i.icon()).map_or_else(|| gtk::Image::from_icon_name("application-x-executable"), |g| gtk::Image::from_gicon(&g));
            img.set_pixel_size((50.0 * DOCK_SIZE.get() / 54.0).round() as i32);
            let b = button(&img, &name, "tile");
            b.add_css_class("tile-place");
            b.set_tooltip_text(Some(&name));
            let (h, app) = (h.clone(), id.clone());
            b.connect_clicked(move |_| {
                focus_next(&h, &app);
            });
            let (slot, dot) = dock_slot(&b);
            dot.add_css_class("running");
            running.append(&slot);
            t.borrow_mut().push((b.clone().upcast(), Some((img, 50))));
            ic.borrow_mut().push((id.clone(), b.clone().upcast()));
            shown.borrow_mut().push((id, slot, b.upcast()));
        }
    });
    let sep = hbox(0, "dock-sep");
    sep.set_halign(Align::Center);
    row.append(&sep);
    for (name, art, size, cmd) in DOCK_PLACES {
        let img = svg(art, WHITE, *size);
        let b = button(&img, name, "tile");
        b.set_tooltip_text(Some(name));
        tiles.borrow_mut().push((b.clone().upcast(), Some((img, *size))));
        b.add_css_class("tile-place");
        b.connect_clicked(move |_| run(cmd));
        row.append(&dock_slot(&b).0);
    }
    magnify(&row, tiles.clone());

    // Room beside the dock for magnified tiles and the bounce; clicks there and beside it go to the windows below.
    let column = vbox(0, "");
    column.append(&row);
    win.set_child(Some(&column));
    let hider = Hider::new(app, &win, Edge::Bottom, || false);
    let (r, hub, hd) = (row.clone(), hub.clone(), hider.clone());
    win.connect_realize(move |win| {
        let (w, r, last, zone, hd) = (win.clone(), r.clone(), Cell::new([0; 4]), Cell::new(-1), hd.clone());
        let (icons, sent, h) = (icons.clone(), RefCell::new(Vec::new()), hub.clone());
        if let Some(clock) = win.frame_clock() {
            clock.connect_after_paint(move |_| {
                clip_input(&w, &r, &last);
                // At rest only: while magnified the tiles move with every pointer step.
                if r.state_flags().contains(gtk::StateFlags::PRELIGHT) {
                    return;
                }
                // Windows stop beside the dock at rest (magnified tiles may overlap them) with a small gap;
                // Den adds the margin. Not when it hides: showing up then must not move them.
                let side = r.orientation() == Orientation::Vertical;
                let want = if hd.on.get() { 0 } else if side { r.width() + 8 } else { r.height() + 8 };
                if zone.replace(want) != want {
                    w.set_exclusive_zone(want);
                }
                // Den aims at x from the bottom dock's middle; on the side it gets none and uses its fallback.
                let mid = w.width() / 2;
                let now: Vec<(String, i32)> = if side {
                    Vec::new()
                } else {
                    icons.borrow().iter().filter_map(|(id, t)| Some((id.clone(), t.compute_bounds(&w)?.center().x() as i32 - mid))).collect()
                };
                if *sent.borrow() != now && h.send(DenCommand::DockIcons(now.clone())) {
                    *sent.borrow_mut() = now;
                }
            });
        }
    });

    let (w, h) = (win.clone(), hider.clone());
    conf::watch(move |s| {
        DOCK_SIZE.set(s.num("dock.size", 54.0, 32.0, 80.0));
        MAGNIFY.set(s.bool("dock.magnify", true));
        rest(&tiles.borrow());
        recent.set_visible(s.bool("dock.recent", false));
        let edge = match s.str("dock.position", "bottom") {
            "left" => Edge::Left,
            "right" => Edge::Right,
            _ => Edge::Bottom,
        };
        let side = edge != Edge::Bottom;
        let o = if side { Orientation::Vertical } else { Orientation::Horizontal };
        row.set_orientation(o);
        recent.set_orientation(o);
        // shortcut: on the side the running dot stays under its tile, not beside it; move it if it looks off.
        if side { row.add_css_class("side") } else { row.remove_css_class("side") }
        sep.set_valign(if side { Align::Center } else { Align::Start });
        row.set_halign(match edge {
            Edge::Left => Align::Start,
            Edge::Right => Align::End,
            _ => Align::Center,
        });
        row.set_valign(if side { Align::Center } else { Align::End });
        // The dock at rest plus room for 155% tiles and the 20 px bounce.
        let room = (DOCK_SIZE.get() * 1.55) as i32 + 56;
        if side { column.set_size_request(room, -1) } else { column.set_size_request(-1, room) }
        for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let along = if side { matches!(e, Edge::Top | Edge::Bottom) } else { matches!(e, Edge::Left | Edge::Right) };
            win.set_anchor(e, e == edge || along);
            win.set_margin(e, if e == edge { 10 } else { 0 });
        }
        hider.set_edge(edge);
        let hide = s.bool("dock.autohide", false);
        if hide != hider.on.get() {
            hider.set(hide);
        }
    });
    if !h.on.get() {
        w.present();
    }
}

/// Only `area` of `win` takes pointer input. Updated after each paint, only when it changed.
fn clip_input(win: &gtk::ApplicationWindow, area: &impl IsA<gtk::Widget>, last: &Cell<[i32; 4]>) {
    let (Some(surface), Some(b)) = (win.surface(), area.compute_bounds(win)) else { return };
    let rect = [b.x() as i32, b.y() as i32, b.width().ceil() as i32, b.height().ceil() as i32];
    if last.replace(rect) != rect {
        let r = gtk::cairo::RectangleInt::new(rect[0], rect[1], rect[2], rect[3]);
        surface.set_input_region(Some(&gtk::cairo::Region::create_rectangle(&r)));
    }
}

/// The design's "App starten": the tile jumps (20 px, then 10 px) each second until the app's first
/// window shows up, or for at most `secs`. Not with Verminder beweging.
fn bounce(tile: &gtk::Button, secs: u32) {
    if REDUCE.get() {
        return;
    }
    tile.add_css_class("launching");
    let t = tile.clone();
    glib::timeout_add_seconds_local_once(secs, move || t.remove_css_class("launching"));
}

/// Dock magnification: up to 155% with a cosine fall-off over 150 px around the pointer.
/// Along the dock's own axis, from a vertical dock's top or a horizontal one's left: (length, pointer).
fn along(row: &gtk::Box, x: f64, y: f64) -> (f64, f64) {
    if row.orientation() == Orientation::Vertical { (row.height() as f64, y) } else { (row.width() as f64, x) }
}

fn magnify(row: &gtk::Box, tiles: Rc<RefCell<Vec<(gtk::Widget, Option<(gtk::Image, i32)>)>>>) {
    let centres: Rc<RefCell<Vec<f64>>> = Rc::default();
    let motion = gtk::EventControllerMotion::new();
    let (t, c, r) = (tiles.clone(), centres.clone(), row.clone());
    // Centres are measured at rest, relative to the dock's middle: the dock grows evenly both ways.
    motion.connect_enter(move |_, _, _| {
        let (len, _) = along(&r, 0.0, 0.0);
        let vertical = r.orientation() == Orientation::Vertical;
        *c.borrow_mut() = t
            .borrow()
            .iter()
            .filter_map(|(w, _)| w.compute_bounds(&r))
            .map(|b| if vertical { b.y() + b.height() / 2.0 } else { b.x() + b.width() / 2.0 } as f64 - len / 2.0)
            .collect();
    });
    let (t, c, r) = (tiles.clone(), centres.clone(), row.clone());
    motion.connect_motion(move |_, x, y| {
        if REDUCE.get() || !MAGNIFY.get() {
            return;
        }
        let (len, p) = along(&r, x, y);
        let hx = p - len / 2.0;
        let base = DOCK_SIZE.get();
        for ((tile, img), centre) in t.borrow().iter().zip(c.borrow().iter()) {
            let near = (1.0 - (hx - centre).abs() / 150.0).max(0.0);
            let s = 1.0 + 0.55 * (0.5 - 0.5 * (std::f64::consts::PI * near).cos());
            let size = (base * s).round() as i32;
            tile.set_size_request(size, size);
            if let Some((img, art)) = img {
                img.set_pixel_size((*art as f64 * base / 54.0 * s).round() as i32);
            }
        }
    });
    motion.connect_leave(move |_| rest(&tiles.borrow()));
    row.add_controller(motion);
}

/// Every tile back to `dock.size`, its art scaled along (art sizes are for the design's 54 px).
fn rest(tiles: &[(gtk::Widget, Option<(gtk::Image, i32)>)]) {
    let k = DOCK_SIZE.get() / 54.0;
    for (tile, img) in tiles {
        tile.set_size_request(-1, -1);
        if let Some((img, art)) = img {
            img.set_pixel_size((*art as f64 * k).round() as i32);
        }
    }
}

/// The laptop's own battery, if there is one (a mouse's battery reports scope "Device").
fn battery_dir() -> Option<std::path::PathBuf> {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default().trim().to_owned();
    std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().map(|e| e.path()).find(|p| {
        read(p.join("type")) == "Battery" && read(p.join("scope")) != "Device" && p.join("capacity").exists()
    })
}

/// Battery in the bar: an outline filled to the charge, green with a bolt while charging, red when
/// low; the percentage in its tooltip.
fn battery(dir: std::path::PathBuf) -> gtk::Image {
    let img = gtk::Image::new();
    img.add_css_class("bar-icon");
    let (i, shown) = (img.clone(), Cell::new(None));
    let update = move || {
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default().trim().to_owned();
        let pct: u32 = read("capacity").parse().unwrap_or(0);
        let charging = matches!(read("status").as_str(), "Charging" | "Full");
        // UPower signals about every second while charging; redraw only on a visible change.
        if shown.replace(Some((pct, charging))) == Some((pct, charging)) {
            return glib::ControlFlow::Continue;
        }
        let paintable = gtk::Svg::from_bytes(&glib::Bytes::from_owned(battery_svg(pct, charging)));
        i.set_paintable(Some(&paintable));
        let state = if charging { "laadt op" } else { "op batterij" };
        let text = format!("Batterij {pct}% ({state})");
        i.set_tooltip_text(Some(&text));
        i.update_property(&[gtk::accessible::Property::Label(&text)]);
        glib::ControlFlow::Continue
    };
    update();
    // Real time: UPower signals every change (charger in or out, each percent). Without UPower, a poll.
    let update = Rc::new(update);
    let u = update.clone();
    let watch = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).map(|bus| {
        bus.subscribe_to_signal(
            Some("org.freedesktop.UPower"),
            Some("org.freedesktop.DBus.Properties"),
            Some("PropertiesChanged"),
            Some("/org/freedesktop/UPower/devices/DisplayDevice"),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                u();
            },
        )
    });
    std::mem::forget(watch); // as long as the bar
    glib::timeout_add_seconds_local(60, move || update());
    img.set_pixel_size(22);
    img
}

fn battery_svg(pct: u32, charging: bool) -> String {
    let pct = pct.min(100);
    let accent = conf::with(conf::accent);
    let fill = if charging { accent.as_str() } else if pct <= 20 { "#e8604f" } else { FG };
    let w = (15.0 * pct as f64 / 100.0).max(1.5);
    let bolt = if charging { r##"<path d="M12.6 6.5l-3 5.2h2.4l-1 4.8 3.5-6h-2.6z" fill="#0d211d" stroke="#0d211d" stroke-width="0.6" stroke-linejoin="round"/>"## } else { "" };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="2" y="7" width="18" height="10" rx="2.5" fill="none" stroke="{FG}" stroke-opacity="0.6" stroke-width="1.3"/><rect x="20.8" y="10" width="1.6" height="4" rx="0.8" fill="{FG}" fill-opacity="0.6"/><rect x="3.5" y="8.5" width="{w:.1}" height="7" rx="1.3" fill="{fill}"/>{bolt}</svg>"##
    )
}

/// Brings an app's next window forward (cycling through them); false when it has none.
fn focus_next(hub: &Hub, app_id: &str) -> bool {
    let target = {
        let state = hub.state.borrow();
        let mine: Vec<_> = state.windows.iter().filter(|w| !app_id.is_empty() && w.app_id == app_id).collect();
        let next = mine.iter().position(|w| w.focused).map_or(0, |i| (i + 1) % mine.len().max(1));
        mine.get(next).map(|w| w.id)
    };
    target.is_some_and(|id| hub.send(DenCommand::Focus(id)))
}

/// App ids with windows open that have no pinned tile, in the order they opened.
fn unpinned(state: &State) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for w in &state.windows {
        let pinned = DOCK_APPS.iter().any(|a| a.7 == w.app_id);
        if !w.app_id.is_empty() && !pinned && !ids.contains(&w.app_id) {
            ids.push(w.app_id.clone());
        }
    }
    ids
}

/// The desktop entry for a window's app_id: by file name, or by StartupWMClass (X11 apps, JetBrains).
fn desktop_entry(app_id: &str) -> Option<gio::AppInfo> {
    let same = |s: &str| s.eq_ignore_ascii_case(app_id);
    let wm_class = |id: &str| {
        let file = glib::KeyFile::new();
        file.load_from_data_dirs(format!("applications/{id}"), glib::KeyFileFlags::NONE).ok()?;
        file.string("Desktop Entry", "StartupWMClass").ok()
    };
    let all = gio::AppInfo::all();
    let id = |a: &gio::AppInfo| a.id().map(|i| i.to_string()).unwrap_or_default();
    all.iter().find(|a| same(id(a).trim_end_matches(".desktop"))).or_else(|| all.iter().find(|a| wm_class(&id(a)).is_some_and(|c| same(&c)))).cloned()
}

/// A tile with the running-app dot under it; returns the slot and the dot.
fn dock_slot(tile: &impl IsA<gtk::Widget>) -> (gtk::Box, gtk::Box) {
    let slot = vbox(3, "");
    let dot = hbox(0, "dock-dot");
    dot.set_halign(Align::Center);
    slot.append(tile);
    slot.append(&dot);
    (slot, dot)
}

fn calendar_tile() -> gtk::Box {
    let tile = vbox(0, "calendar");
    let month = label("", "cal-month");
    let day = label("", "cal-day");
    month.set_xalign(0.5);
    day.set_xalign(0.5);
    tile.append(&month);
    tile.append(&day);
    tile.update_property(&[gtk::accessible::Property::Label("Agenda")]);
    tick(move |now| {
        month.set_text(&MONTHS[now.month() as usize - 1].to_uppercase());
        day.set_text(&now.day_of_month().to_string());
    });
    tile
}

// ---------- control center ----------

fn control_center(app: &gtk::Application, hub: &Rc<Hub>) -> gtk::ApplicationWindow {
    let win = layer_window(app, "den-control-center", Layer::Overlay, &[Edge::Top, Edge::Right]);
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

    let panel = vbox(10, "cc");
    panel_in(&panel);

    let top = gtk::Grid::builder().column_spacing(10).column_homogeneous(true).build();
    let toggles = vbox(6, "card");
    let wifi_on = output("nmcli radio wifi").is_some_and(|s| s == "enabled");
    let bt_on = output("bluetoothctl show").is_some_and(|s| s.contains("Powered: yes"));
    toggles.append(&toggle("Wifi", WIFI, wifi_on, "nmcli radio wifi on", "nmcli radio wifi off"));
    toggles.append(&toggle("Bluetooth", "M7 7l10 10-5 4V3l5 4L7 17", bt_on, "bluetoothctl power on", "bluetoothctl power off"));
    // shortcut: VPN and Nachtlicht only flip their look; wire them to a VPN profile and a gamma tool later.
    toggles.append(&toggle("VPN", "M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6z", false, "", ""));
    top.attach(&toggles, 0, 0, 1, 1);

    let quick = gtk::Grid::builder().column_spacing(10).row_spacing(10).column_homogeneous(true).build();
    let dnd = hbox(9, "");
    dnd.append(&circle(&icon("M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z", FG, 15)));
    dnd.append(&label("Niet storen", "title"));
    let dnd = button(&dnd, "Niet storen", "card-btn");
    // Kept in settings.conf, so it lasts and den-settings shows it.
    dnd.connect_clicked(|b| {
        flip_class(b, "on");
        conf::save("dnd", b.has_css_class("on"));
    });
    let b = dnd.clone();
    conf::watch(move |s| if s.bool("dnd", false) { b.add_css_class("on") } else { b.remove_css_class("on") });
    quick.attach(&dnd, 0, 0, 2, 1);
    let sun = icon(SUN, ACCENT, 18);
    follow_accent(&sun, |c| icon(SUN, c, 18));
    let night = tile_button("Nachtlicht", &sun);
    night.connect_clicked(|b| flip_class(b, "on"));
    quick.attach(&night, 0, 1, 1, 1);
    let shot = tile_button("Schermfoto", &icon("M4 8V5h3M17 5h3v3M20 16v3h-3M7 19H4v-3M9 12a3 3 0 1 0 6 0a3 3 0 1 0-6 0", FG, 18));
    shot.connect_clicked(|_| run("spectacle -r -b || grim"));
    quick.attach(&shot, 1, 1, 1, 1);
    top.attach(&quick, 1, 0, 1, 1);
    panel.append(&top);

    let brightness = || output(osd::BRIGHTNESS_GET).and_then(|s| parse_brightnessctl(&s));
    panel.append(&slider("Scherm", "M12 8a4 4 0 1 0 0 8a4 4 0 1 0 0-8M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2", brightness, |v| format!("brightnessctl set {v}%")));
    let volume = || output(osd::VOLUME_GET).and_then(|s| parse_wpctl(&s));
    panel.append(&slider("Geluid", "M4 9.5h3.5L12 5.5v13l-4.5-4H4zM15.5 9a4 4 0 0 1 0 6", volume, |v| format!("wpctl set-volume @DEFAULT_AUDIO_SINK@ {v}%")));
    panel.append(&media(&win));
    panel.append(&session_row(&win, hub));

    win.set_child(Some(&panel));
    win
}

/// Vergrendelen and Afmelden. Afmelden closes every app, so it takes a second click within 4 seconds.
fn session_row(win: &gtk::ApplicationWindow, hub: &Rc<Hub>) -> gtk::Box {
    let row = gtk::Box::builder().spacing(10).homogeneous(true).build();
    let pill = |d: &str, text: &str| {
        let b = hbox(9, "");
        b.append(&circle(&icon(d, FG, 15)));
        let l = label(text, "title");
        b.append(&l);
        (button(&b, text, "card-btn"), l)
    };
    let (lock, _) = pill("M7 11V8a5 5 0 0 1 10 0v3M6 11h12v9H6z", "Vergrendelen");
    let (h, w) = (hub.clone(), win.clone());
    lock.connect_clicked(move |_| {
        w.set_visible(false);
        h.send(DenCommand::Lock);
    });
    let (logout, text) = pill("M15 4h4v16h-4M10 8l-4 4 4 4M6 12h10", "Afmelden");
    let armed = Rc::new(Cell::new(false));
    let h = hub.clone();
    logout.connect_clicked(move |b| {
        if armed.get() {
            h.send(DenCommand::Quit);
            return;
        }
        armed.set(true);
        b.add_css_class("on");
        text.set_text("Nogmaals: alle apps sluiten");
        let (armed, b, text) = (armed.clone(), b.clone(), text.clone());
        glib::timeout_add_seconds_local_once(4, move || {
            armed.set(false);
            b.remove_css_class("on");
            text.set_text("Afmelden");
        });
    });
    row.append(&lock);
    row.append(&logout);
    row
}

fn flip_class(w: &impl IsA<gtk::Widget>, class: &str) {
    if w.has_css_class(class) { w.remove_css_class(class) } else { w.add_css_class(class) }
}

fn circle(child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let c = hbox(0, "circle");
    c.set_valign(Align::Center);
    c.set_hexpand(false); // set explicitly so the child's hexpand doesn't stretch the circle
    child.set_hexpand(true);
    c.append(child);
    c
}

fn tile_button(name: &str, img: &gtk::Image) -> gtk::Button {
    let inner = vbox(6, "");
    inner.set_valign(Align::Center);
    inner.append(img);
    let l = label(name, "small");
    l.set_xalign(0.5);
    inner.append(&l);
    button(&inner, name, "cc-tile")
}

fn toggle(name: &'static str, d: &'static str, on: bool, on_cmd: &'static str, off_cmd: &'static str) -> gtk::Button {
    let dot = circle(&icon(d, if on { DARK } else { FG }, 15));
    let sub = label(if on { "Aan" } else { "Uit" }, "sub");
    let text = vbox(0, "");
    text.set_valign(Align::Center);
    text.append(&label(name, "title"));
    text.append(&sub);
    let row = hbox(9, "");
    row.append(&dot);
    row.append(&text);
    if on {
        dot.add_css_class("on");
    }
    let b = button(&row, name, "toggle");
    b.connect_clicked(move |_| {
        let on = !dot.has_css_class("on");
        flip_class(&dot, "on");
        dot.remove(&dot.first_child().expect("icon"));
        dot.append(&icon(d, if on { DARK } else { FG }, 15));
        sub.set_text(if on { "Aan" } else { "Uit" });
        run(if on { on_cmd } else { off_cmd });
    });
    b
}

/// A titled slider card; hidden when the value can't be read (no backlight, no audio sink).
/// A level slider that reads `get` afresh each time the panel opens, since keys may have changed it.
fn slider(title: &str, d: &str, get: fn() -> Option<f64>, set_cmd: fn(u32) -> String) -> gtk::Box {
    let value = get();
    let card = vbox(8, "card");
    card.add_css_class("slider-card");
    card.set_visible(value.is_some());
    card.append(&label(title, "title"));
    let scale = gtk::Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    scale.set_value(value.unwrap_or(0.0));
    scale.add_css_class("cc-slider");
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    let syncing = Rc::new(Cell::new(false));
    let sync = syncing.clone();
    scale.connect_value_changed(move |s| {
        if !sync.get() {
            run(&set_cmd(s.value().round() as u32));
        }
    });
    let s = scale.clone();
    card.connect_map(move |_| {
        if let Some(v) = get() {
            syncing.set(true);
            s.set_value(v);
            syncing.set(false);
        }
    });
    let over = gtk::Overlay::new();
    over.set_child(Some(&scale));
    let img = icon(d, "#3a4440", 14);
    img.set_halign(Align::Start);
    img.set_valign(Align::Center);
    img.set_margin_start(6);
    img.set_can_target(false);
    over.add_overlay(&img);
    card.append(&over);
    card
}

fn media(win: &gtk::ApplicationWindow) -> gtk::Box {
    let card = hbox(12, "card");
    card.add_css_class("media");
    let art = hbox(0, "art");
    art.set_hexpand(false);
    let note = icon(MUSIC, DARK, 22);
    note.set_hexpand(true);
    art.append(&note);
    card.append(&art);
    let text = vbox(0, "");
    text.set_hexpand(true);
    text.set_valign(Align::Center);
    let title = label("Niets speelt af", "title");
    let artist = label("", "sub");
    artist.set_visible(false);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    artist.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&title);
    text.append(&artist);
    card.append(&text);
    let pause = button(&svg(r#"<path d="M7 5h3.5v14H7zM13.5 5H17v14h-3.5z" fill="currentColor"/>"#, FG, 18), "Pauzeren", "round-btn");
    pause.connect_clicked(|_| run("playerctl play-pause"));
    let next = button(&svg(r#"<path d="M5 5l9 7-9 7zM15 5h3v14h-3z" fill="currentColor"/>"#, FG, 18), "Volgende", "round-btn");
    next.connect_clicked(|_| run("playerctl next"));
    card.append(&pause);
    card.append(&next);

    // shortcut: polls playerctl every 2 s while the panel is open; switch to MPRIS over D-Bus when it matters.
    let win = win.clone();
    glib::timeout_add_seconds_local(2, move || {
        if win.is_visible() {
            let now = output("playerctl metadata --format '{{title}}\t{{artist}}'");
            let (t, a) = now.as_deref().and_then(|s| s.split_once('\t')).unwrap_or(("Niets speelt af", ""));
            title.set_text(t);
            artist.set_text(a);
            artist.set_visible(!a.is_empty());
        }
        glib::ControlFlow::Continue
    });
    card
}

/// `brightnessctl -m` prints `device,class,current,42%,max`.
fn parse_brightnessctl(s: &str) -> Option<f64> {
    s.lines().next()?.split(',').nth(3)?.trim_end_matches('%').parse().ok()
}

/// `wpctl get-volume` prints `Volume: 0.35` (plus ` [MUTED]` when muted).
fn parse_wpctl(s: &str) -> Option<f64> {
    let v: f64 = s.strip_prefix("Volume:")?.split_whitespace().next()?.parse().ok()?;
    Some((v * 100.0).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_fill_and_colour() {
        assert!(battery_svg(100, false).contains(r#"width="15.0""#));
        assert!(battery_svg(0, false).contains(r#"width="1.5""#), "never fully empty");
        assert!(battery_svg(15, false).contains("#e8604f"), "red when low");
        assert!(battery_svg(15, true).contains(conf::with(conf::accent).as_str()) && battery_svg(15, true).contains("<path"), "green with a bolt");
    }

    #[test]
    fn running_apps_without_a_pin_once_each_in_order() {
        let w = |app: &str| den_ipc::WindowInfo { id: 0, app_id: app.into(), title: String::new(), workspace: 0, focused: false, minimized: false, maximized: false };
        let state = State { windows: vec![w("kitty"), w("jetbrains-rustrover"), w(""), w("firefox"), w("jetbrains-rustrover")], ..Default::default() };
        assert_eq!(unpinned(&state), ["jetbrains-rustrover", "firefox"], "kitty is pinned, blank ids skipped");
    }

    #[test]
    fn parses_tool_output() {
        assert_eq!(parse_brightnessctl("intel_backlight,backlight,400,40%,1000"), Some(40.0));
        assert_eq!(parse_wpctl("Volume: 0.35"), Some(35.0));
        assert_eq!(parse_wpctl("Volume: 0.50 [MUTED]"), Some(50.0));
        assert_eq!(parse_wpctl("garbage"), None);
    }
}
