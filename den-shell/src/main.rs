//! Den shell: top bar, dock and control center as layer-shell surfaces.

use gtk::prelude::*;
use gtk::{glib, Align, Orientation};
use den_ipc::{Command as DenCommand, State};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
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

/// Dock apps: (label, tile colour, icon colour, icon path, command, Wayland app_id). The calendar tile sits after the first five.
/// The app_id links a tile to its windows; Foto's opens a folder in Dolphin, so it has none of its own.
const DOCK_APPS: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("Bestanden", "#3c7fbf", WHITE, "M3 7.5A1.5 1.5 0 0 1 4.5 6H9l2 2h8.5A1.5 1.5 0 0 1 21 9.5v8A1.5 1.5 0 0 1 19.5 19h-15A1.5 1.5 0 0 1 3 17.5z", "xdg-open ~", "org.kde.dolphin"),
    ("Terminal", "#151a19", ACCENT, "M5 8l4 4-4 4M12 16h7", "kitty", "kitty"),
    ("Browser", "#c25a26", WHITE, "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M3 12h18M12 3c2.5 2.7 3.8 5.7 3.8 9s-1.3 6.3-3.8 9c-2.5-2.7-3.8-5.7-3.8-9S9.5 5.7 12 3", "xdg-open https://", "google-chrome"),
    ("Mail", "#2f78b5", WHITE, "M4 6h16v12H4zM4 7l8 6 8-6", "xdg-open mailto:", "thunderbird"),
    ("Berichten", "#2e8a5e", WHITE, "M5 5h14v10H9l-4 4z", "", ""),
    ("Muziek", "#b8304f", WHITE, MUSIC, "", ""),
    ("Foto\u{2019}s", "#7a5bb5", WHITE, "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4M15.5 9.5h.01", "xdg-open ~/Pictures", ""),
    ("Code", "#2f4f9e", WHITE, "M8 8l-4 4 4 4M16 8l4 4-4 4M13.5 6l-3 12", "", ""),
    ("Instellingen", "#5b6461", WHITE, "M4 7h9M17 7h3M15 5a2 2 0 1 0 0 4a2 2 0 1 0 0-4M4 17h3M11 17h9M9 15a2 2 0 1 0 0 4a2 2 0 1 0 0-4", "systemsettings", "systemsettings"),
];
const DOCK_PLACES: &[(&str, &str, &str)] = &[
    ("Downloads", "M12 4v11M7 10l5 5 5-5M5 20h14", "xdg-open ~/Downloads"),
    ("Prullenbak", "M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12M10.5 11v5M13.5 11v5", "xdg-open trash:///"),
];

const DAYS: [&str; 7] = ["ma", "di", "wo", "do", "vr", "za", "zo"];
const MONTHS: [&str; 12] = ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"];

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id("dev.den.Shell").build();
    app.connect_activate(|app| {
        if app.windows().is_empty() {
            load_css();
            let hub = Hub::connect();
            let cc = control_center(app);
            bar(app, &cc, &hub);
            dock(app, &hub);
        }
    });
    app.run()
}

fn load_css() {
    let mut css = include_str!("style.css").to_owned();
    for (i, (_, bg, ..)) in DOCK_APPS.iter().enumerate() {
        css += &format!("window.den .tile-{i} {{ background-color: {bg}; }}\n");
    }
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&css);
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().expect("no display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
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

/// Name shown in the bar for a window: the dock label if we know the app, else the app_id's last part.
fn app_label(app_id: &str) -> String {
    if let Some((label, ..)) = DOCK_APPS.iter().find(|a| !a.5.is_empty() && a.5 == app_id) {
        return label.to_string();
    }
    let last = app_id.rsplit('.').next().unwrap_or_default();
    let mut chars = last.chars();
    chars.next().map_or_else(|| "Den".to_owned(), |c| c.to_uppercase().chain(chars).collect())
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

fn bar(app: &gtk::Application, cc: &gtk::ApplicationWindow, hub: &Rc<Hub>) {
    let win = layer_window(app, "den-bar", Layer::Top, &[Edge::Top, Edge::Left, Edge::Right]);
    win.auto_exclusive_zone_enable();

    let menu = hbox(4, "");
    menu.append(&button(&svg(LOGO, ACCENT, 16), "Systeemmenu", "bar-btn"));
    let app_name = label("Den", "app-name");
    menu.append(&app_name);
    for item in ["Shell", "Wijzig", "Weergave", "Venster", "Help"] {
        menu.append(&label(item, "menu-item"));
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
        app_name.set_text(&state.focused().map_or_else(|| "Den".to_owned(), |w| app_label(&w.app_id)));
    });

    let cc_btn = button(&icon(SWITCHES, FG, 16), "Bedieningspaneel", "bar-btn");
    for (name, d) in [("Wifi", WIFI), ("Geluid", SPEAKER)] {
        let b = button(&icon(d, FG, 16), name, "bar-btn");
        let cc = cc.clone();
        b.connect_clicked(move |_| toggle_window(&cc));
        status.append(&b);
    }
    // shortcut: search has no launcher behind it yet.
    status.append(&button(&icon(SEARCH, FG, 16), "Zoeken", "bar-btn"));
    let c = cc.clone();
    cc_btn.connect_clicked(move |_| toggle_window(&c));
    let b = cc_btn.clone();
    cc.connect_visible_notify(move |w| {
        if w.is_visible() { b.add_css_class("on") } else { b.remove_css_class("on") }
    });
    status.append(&cc_btn);

    let clock = label("", "clock");
    status.append(&clock);
    tick(move |now| {
        let day = DAYS[now.day_of_week() as usize - 1];
        let month = MONTHS[now.month() as usize - 1];
        clock.set_text(&format!("{day} {} {month}  {:02}:{:02}", now.day_of_month(), now.hour(), now.minute()));
    });

    let row = gtk::CenterBox::new();
    row.add_css_class("bar");
    row.set_start_widget(Some(&menu));
    row.set_end_widget(Some(&status));
    win.set_child(Some(&row));
    win.present();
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

fn dock(app: &gtk::Application, hub: &Rc<Hub>) {
    let win = layer_window(app, "den-dock", Layer::Top, &[Edge::Bottom]);
    win.set_margin(Edge::Bottom, 10);

    let row = hbox(8, "dock");
    for (i, (name, _, fg, d, cmd, app_id)) in DOCK_APPS.iter().enumerate() {
        if i == 5 {
            row.append(&dock_slot(&calendar_tile()).0);
        }
        let b = button(&icon(d, fg, 28), name, "tile");
        b.add_css_class(&format!("tile-{i}"));
        if *fg != WHITE {
            b.add_css_class("tile-dark"); // the near-black terminal tile needs an outline
        }
        let h = hub.clone();
        b.connect_clicked(move |_| {
            // A running app comes forward (cycling through its windows); otherwise start it.
            let target = {
                let state = h.state.borrow();
                let mine: Vec<_> = state.windows.iter().filter(|w| !app_id.is_empty() && w.app_id == *app_id).collect();
                let next = mine.iter().position(|w| w.focused).map_or(0, |i| (i + 1) % mine.len().max(1));
                mine.get(next).map(|w| w.id)
            };
            if !target.is_some_and(|id| h.send(DenCommand::Focus(id))) {
                run(cmd);
            }
        });
        let (slot, dot) = dock_slot(&b);
        hub.on_change(move |state| {
            if !app_id.is_empty() && state.windows.iter().any(|w| w.app_id == *app_id) {
                dot.add_css_class("running");
            } else {
                dot.remove_css_class("running");
            }
        });
        row.append(&slot);
    }
    let sep = hbox(0, "dock-sep");
    sep.set_valign(Align::Start);
    row.append(&sep);
    for (name, d, cmd) in DOCK_PLACES {
        let b = button(&icon(d, FG, 28), name, "tile");
        b.add_css_class("tile-place");
        b.connect_clicked(move |_| run(cmd));
        row.append(&dock_slot(&b).0);
    }
    win.set_child(Some(&row));
    win.present();
}

/// A tile with the running-app dot under it; returns the slot and the dot.
fn dock_slot(tile: &impl IsA<gtk::Widget>) -> (gtk::Box, gtk::Box) {
    let slot = vbox(4, "");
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

fn control_center(app: &gtk::Application) -> gtk::ApplicationWindow {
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

    let top = gtk::Grid::builder().column_spacing(10).column_homogeneous(true).build();
    let toggles = vbox(6, "card");
    let wifi_on = output("nmcli radio wifi").is_some_and(|s| s == "enabled");
    let bt_on = output("bluetoothctl show").is_some_and(|s| s.contains("Powered: yes"));
    toggles.append(&toggle("Wifi", WIFI, wifi_on, "nmcli radio wifi on", "nmcli radio wifi off"));
    toggles.append(&toggle("Bluetooth", "M7 7l10 10-5 4V3l5 4L7 17", bt_on, "bluetoothctl power on", "bluetoothctl power off"));
    // shortcut: VPN, Niet storen and Nachtlicht only flip their look; wire them to a VPN profile, notification daemon and gamma tool later.
    toggles.append(&toggle("VPN", "M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6z", false, "", ""));
    top.attach(&toggles, 0, 0, 1, 1);

    let quick = gtk::Grid::builder().column_spacing(10).row_spacing(10).column_homogeneous(true).build();
    let dnd = hbox(9, "");
    dnd.append(&circle(&icon("M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z", FG, 15)));
    dnd.append(&label("Niet storen", "title"));
    let dnd = button(&dnd, "Niet storen", "card-btn");
    dnd.connect_clicked(|b| flip_class(b, "on"));
    quick.attach(&dnd, 0, 0, 2, 1);
    let night = tile_button("Nachtlicht", &icon(SUN, ACCENT, 18));
    night.connect_clicked(|b| flip_class(b, "on"));
    quick.attach(&night, 0, 1, 1, 1);
    let shot = tile_button("Schermfoto", &icon("M4 8V5h3M17 5h3v3M20 16v3h-3M7 19H4v-3M9 12a3 3 0 1 0 6 0a3 3 0 1 0-6 0", FG, 18));
    shot.connect_clicked(|_| run("spectacle -r -b || grim"));
    quick.attach(&shot, 1, 1, 1, 1);
    top.attach(&quick, 1, 0, 1, 1);
    panel.append(&top);

    let brightness = output("brightnessctl -m").and_then(|s| parse_brightnessctl(&s));
    panel.append(&slider("Scherm", "M12 8a4 4 0 1 0 0 8a4 4 0 1 0 0-8M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2", brightness, |v| format!("brightnessctl set {v}%")));
    let volume = output("wpctl get-volume @DEFAULT_AUDIO_SINK@").and_then(|s| parse_wpctl(&s));
    panel.append(&slider("Geluid", "M4 9.5h3.5L12 5.5v13l-4.5-4H4zM15.5 9a4 4 0 0 1 0 6", volume, |v| format!("wpctl set-volume @DEFAULT_AUDIO_SINK@ {v}%")));
    panel.append(&media(&win));

    win.set_child(Some(&panel));
    win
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
fn slider(title: &str, d: &str, value: Option<f64>, set_cmd: fn(u32) -> String) -> gtk::Box {
    let card = vbox(8, "card");
    card.add_css_class("slider-card");
    card.set_visible(value.is_some());
    card.append(&label(title, "title"));
    let scale = gtk::Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    scale.set_value(value.unwrap_or(0.0));
    scale.add_css_class("cc-slider");
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    scale.connect_value_changed(move |s| run(&set_cmd(s.value().round() as u32)));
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
    fn parses_tool_output() {
        assert_eq!(parse_brightnessctl("intel_backlight,backlight,400,40%,1000"), Some(40.0));
        assert_eq!(parse_wpctl("Volume: 0.35"), Some(35.0));
        assert_eq!(parse_wpctl("Volume: 0.50 [MUTED]"), Some(50.0));
        assert_eq!(parse_wpctl("garbage"), None);
    }

    #[test]
    fn app_labels() {
        assert_eq!(app_label("kitty"), "Terminal");
        assert_eq!(app_label("org.kde.dolphin"), "Bestanden");
        assert_eq!(app_label("org.gnome.Calculator"), "Calculator");
        assert_eq!(app_label("firefox"), "Firefox");
        assert_eq!(app_label(""), "Den");
    }
}
