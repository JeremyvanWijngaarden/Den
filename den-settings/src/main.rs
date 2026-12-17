//! Den settings: a regular toplevel window, managed by the compositor like any app.

use gtk::prelude::*;
use gtk::{glib, Align, Orientation};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use den_ipc::{Command as DenCommand, ScreenInfo, State};

mod net;
mod pages;

/// Accent swatches: (name, colour). The first is Den's own.
const ACCENTS: [(&str, &str); 6] = [
    ("Den", "#6fbf9a"),
    ("Fjord", "#7aaee0"),
    ("Zand", "#e2a96b"),
    ("Heide", "#c493d8"),
    ("Koraal", "#e88a7d"),
    ("Grafiet", "#a7b0ac"),
];
const FONTS: [&str; 3] = ["Inter", "Cantarell", "Noto Sans"];

/// Theme previews: (label, ground, window, text line, left half light).
const THEMES: [(&str, &str, &str, &str, bool); 3] = [
    ("Licht", "#e9edeb", "#ffffff", "rgba(29, 35, 33, 0.25)", false),
    ("Donker", "#13201c", "#262c2a", "rgba(255, 255, 255, 0.25)", false),
    ("Automatisch", "#13201c", "#5a625f", "rgba(255, 255, 255, 0.35)", true),
];

/// (label, settings key); Verminder beweging goes to Den directly.
const EFFECTS: [(&str, &str); 4] = [
    ("Transparantie en blur", "effects.blur"),
    ("Animaties", "effects.animations"),
    ("Vensterschaduwen", "effects.shadows"),
    ("Verminder beweging", ""),
];

/// Wallpapers: (name, base, lower-left glow, upper-right glow).
const WALLS: [(&str, &str, &str, &str); 5] = [
    ("Den", "#0d211d", "#1f5a48", "#2d6e58"),
    ("Duin", "#2a2118", "#b8925a", "#6e5a3c"),
    ("Fjord", "#0f1a2a", "#2f5f8f", "#6f9fc9"),
    ("Heide", "#1f1626", "#6e4a86", "#c493d8"),
    ("Mist", "#d9dfdc", "#ffffff", "#a7b8b0"),
];

/// Icon paths from the design (24×24, stroked).
mod ic {
    pub const WIFI: &str = "M2.5 9a14 14 0 0 1 19 0M5.5 12.5a9.5 9.5 0 0 1 13 0M8.6 16a5 5 0 0 1 6.8 0M12 19.5h.01";
    pub const BT: &str = "M7 7l10 10-5 4V3l5 4L7 17";
    pub const GLOBE: &str = "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M3 12h18M12 3c2.5 2.7 3.8 5.7 3.8 9s-1.3 6.3-3.8 9c-2.5-2.7-3.8-5.7-3.8-9S9.5 5.7 12 3";
    pub const BELL: &str = "M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15zM10 20.5h4";
    pub const SOUND: &str = "M4 9.5h3.5L12 5.5v13l-4.5-4H4zM15.5 9a4 4 0 0 1 0 6";
    pub const MOON: &str = "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z";
    pub const GEAR: &str = "M4 7h9M17 7h3M15 5a2 2 0 1 0 0 4a2 2 0 1 0 0-4M4 17h3M11 17h9M9 15a2 2 0 1 0 0 4a2 2 0 1 0 0-4";
    pub const LOOK: &str = "M12 3a9 9 0 1 0 0 18zM12 3a9 9 0 0 1 0 18";
    pub const DOCK: &str = "M3 5h18v11H3zM7 19h10";
    pub const DISPLAY: &str = "M3 5h18v11H3zM9 20h6M12 16v4";
    pub const IMAGE: &str = "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4";
    pub const LOCK: &str = "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3";
    pub const SHIELD: &str = "M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6z";
    pub const USER: &str = "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8M4.5 20a7.5 7.5 0 0 1 15 0";
    pub const KBD: &str = "M3 6h18v12H3zM7 10h.01M11 10h.01M15 10h.01M7 14h10";
    pub const MOUSE: &str = "M8 3h8v18H8zM12 7v3";
    pub const ETH: &str = "M5 4h14v10H5zM9 14v3M15 14v3M7 17h10v3H7z";
    pub const VPN: &str = "M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6zM9.5 12l2 2 3.5-4";
    pub const PHONE: &str = "M8 3h8v18H8zM11 18h2";
    pub const HEAD: &str = "M4 15v-3a8 8 0 0 1 16 0v3M4 15h3v5H4zM17 15h3v5h-3z";
    pub const MIC: &str = "M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3M6 11a6 6 0 0 0 12 0M12 17v4";
    pub const CAM: &str = "M3 7h12v10H3zM15 10l6-3v10l-6-3";
    pub const PIN: &str = "M12 21s-7-6-7-11a7 7 0 0 1 14 0c0 5-7 11-7 11M12 7.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5";
    pub const FINGER: &str = "M7 13.5V12a5 5 0 0 1 10 0v2a19 19 0 0 1-.5 4.5M8.5 19.5a12 12 0 0 0 1.5-6V12a2 2 0 0 1 4 0v1.5a15 15 0 0 1-1 5.5";
    pub const DISK: &str = "M3 14h18v5H3zM5 14l2-9h10l2 9M17 16.5h.01";
    pub const CLOCK: &str = "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M12 7v5l3 2";
    pub const LANG: &str = "M4 5h9M8.5 3v2M6 5c1 4 4 7 7 8M11 5c-1 4-4 7-7 8M13 21l4-9 4 9M14.5 18h5";
    pub const UPDATE: &str = "M4 12a8 8 0 1 0 2.5-5.8M4 4v4h4";
    pub const CORNER: &str = "M4 10V4h6M20 14v6h-6";
    pub const GESTURE: &str = "M8 13V6a1.5 1.5 0 0 1 3 0v6M11 11V5a1.5 1.5 0 0 1 3 0v6M14 11V6.5a1.5 1.5 0 0 1 3 0V14a6 6 0 0 1-6 6h-1a5 5 0 0 1-4.5-3L4 13a1.5 1.5 0 0 1 2.6-1.5L8 13";
}

/// Sidebar groups: (label, tile colour, icon path).
const NAV: &[&[(&str, &str, &str)]] = &[
    &[("Wifi", "#2f78b5", ic::WIFI), ("Bluetooth", "#2f78b5", ic::BT), ("Netwerk", "#2f78b5", ic::GLOBE)],
    &[("Meldingen", "#c8423b", ic::BELL), ("Geluid", "#b8304f", ic::SOUND), ("Niet storen", "#5b4bb0", ic::MOON)],
    &[
        ("Algemeen", "#5b6461", ic::GEAR),
        ("Weergave", "#1d2321", ic::LOOK),
        ("Bureaublad en dock", "#2e8a5e", ic::DOCK),
        ("Beeldschermen", "#2f78b5", ic::DISPLAY),
        ("Achtergrond", "#3c8a9e", ic::IMAGE),
    ],
    &[("Vergrendelscherm", "#1d2321", ic::LOCK), ("Privacy en beveiliging", "#2f78b5", ic::SHIELD), ("Gebruikers", "#5b6461", ic::USER)],
    &[("Toetsenbord", "#5b6461", ic::KBD), ("Muis en touchpad", "#5b6461", ic::MOUSE)],
];

fn user_name() -> String {
    let real = glib::real_name().to_string_lossy().into_owned();
    let name = if real.is_empty() || real == "Unknown" { glib::user_name().to_string_lossy().into_owned() } else { real };
    name.split_whitespace().next().unwrap_or(&name).to_owned()
}

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let o = std::process::Command::new(cmd).args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id("dev.den.Settings").build();
    app.connect_activate(|app| match app.active_window() {
        Some(win) => win.present(),
        None => settings_window(app).present(),
    });
    app.run()
}

// ---------- theme ----------

/// The static sheet plus a second provider for what follows the chosen accent and font.
struct Look {
    provider: gtk::CssProvider,
    accent: Cell<usize>,
    font: Cell<usize>,
}

impl Look {
    fn new() -> Rc<Self> {
        let mut css = include_str!("style.css").to_owned();
        for (i, (_, c)) in ACCENTS.iter().enumerate() {
            css += &format!("window.settings .swatch-{i} {{ background-color: {c}; }} window.settings .swatch-{i}.selected {{ border-color: {c}; }}\n");
        }
        for (i, (_, ground, win, line, _)) in THEMES.iter().enumerate() {
            css += &format!(".pv-{i} {{ background-color: {ground}; }} .pv-win-{i} {{ background-color: {win}; }} .pv-line-{i} {{ background-color: {line}; }}\n");
        }
        for (i, (_, base, a, b)) in WALLS.iter().enumerate() {
            css += &format!(
                "window.settings .wall-{i} {{ background-color: {base}; background-image: radial-gradient(circle at 25% 100%, {a}, transparent 60%), radial-gradient(circle at 90% 5%, {b}, transparent 55%); }}\n"
            );
        }
        let display = gtk::gdk::Display::default().expect("no display");
        let base = gtk::CssProvider::new();
        base.load_from_string(&css);
        gtk::style_context_add_provider_for_display(&display, &base, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let look = Rc::new(Look { provider: gtk::CssProvider::new(), accent: Cell::new(0), font: Cell::new(0) });
        gtk::style_context_add_provider_for_display(&display, &look.provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        look.paint();
        look
    }

    fn paint(&self) {
        let a = ACCENTS[self.accent.get()].1;
        let f = FONTS[self.font.get()];
        self.provider.load_from_string(&format!(
            "window.settings {{ font-family: \"{f}\", system-ui, sans-serif; }}
             .accent-bg, .dot.ok {{ background-color: {a}; }}
             window.settings .accent-fg {{ color: {a}; }}
             window.settings .nav-item.current {{ background-color: {a}; color: #0d211d; }}
             window.settings switch:checked {{ background-color: {a}; }}
             window.settings scale trough highlight {{ background-color: {a}; }}
             window.settings .theme.selected .preview, window.settings .wall.selected, .monitor.main {{ border-color: {a}; }}"
        ));
    }
}

// ---------- small helpers (same as den-shell) ----------

fn paint_svg(src: String, size: i32) -> gtk::Image {
    let img = gtk::Image::from_paintable(Some(&gtk::Svg::from_bytes(&glib::Bytes::from_owned(src))));
    img.set_pixel_size(size);
    img
}

fn svg(inner: &str, color: &str, size: i32) -> gtk::Image {
    let inner = inner.replace("currentColor", color);
    paint_svg(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">{inner}</svg>"#), size)
}

/// A stroked line icon from one SVG path, like every icon in the design.
fn icon(d: &str, color: &str, size: i32, stroke: f32) -> gtk::Image {
    svg(&format!(r#"<path d="{d}" fill="none" stroke="currentColor" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"/>"#), color, size)
}

/// A coloured rounded tile with a white line icon centred in it.
fn tile(d: &str, fill: &str, size: i32, icon: i32, radius: i32, stroke: f32) -> gtk::Image {
    let (o, k) = ((size - icon) as f32 / 2.0, icon as f32 / 24.0);
    let img = paint_svg(
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}"><rect width="{size}" height="{size}" rx="{radius}" fill="{fill}"/><g transform="translate({o} {o}) scale({k})"><path d="{d}" fill="none" stroke="#ffffff" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"/></g></svg>"##
        ),
        size,
    );
    img.set_valign(Align::Center);
    img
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

/// A box of fixed size with a CSS class, for drawn shapes (theme previews, monitors).
fn block(w: i32, h: i32, class: &str) -> gtk::Box {
    let b = hbox(0, class);
    b.set_size_request(w, h);
    b
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(child).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build()
}

fn avatar(initial: &str, class: &str) -> gtk::Label {
    let a = label(initial, class);
    a.add_css_class("accent-bg");
    a.set_xalign(0.5);
    a.set_valign(Align::Center);
    a
}

fn switch(name: &str, on: bool) -> gtk::Switch {
    let sw = gtk::Switch::builder().active(on).valign(Align::Center).build();
    sw.update_property(&[gtk::accessible::Property::Label(name)]);
    sw
}

/// A settings row: label on the left, control on the right.
fn row(text: &str, control: &impl IsA<gtk::Widget>, class: &str) -> gtk::Box {
    let r = hbox(0, class);
    let l = label(text, "row-label");
    l.set_hexpand(true);
    r.append(&l);
    control.set_valign(Align::Center);
    r.append(control);
    r
}

/// Radio-style group: clicking one marks it `selected`, clears the rest, and reports its index.
fn select_on_click(buttons: &[gtk::Button], on_pick: impl Fn(usize) + 'static) {
    let on_pick = Rc::new(on_pick);
    for (i, b) in buttons.iter().enumerate() {
        let (all, on_pick) = (buttons.to_vec(), on_pick.clone());
        b.connect_clicked(move |_| {
            for (j, o) in all.iter().enumerate() {
                if i == j { o.add_css_class("selected") } else { o.remove_css_class("selected") }
            }
            on_pick(i);
        });
    }
}

fn initial(name: &str) -> String {
    name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()
}

// ---------- window ----------

/// Back/forward history over the sidebar pages.
struct Nav {
    items: Vec<(&'static str, gtk::Button)>,
    history: Vec<&'static str>,
    pos: usize,
    title: gtk::Label,
    stack: gtk::Stack,
    back: gtk::Button,
    fwd: gtk::Button,
}

impl Nav {
    fn show(&self) {
        let page = self.history[self.pos];
        for (l, b) in &self.items {
            if *l == page { b.add_css_class("current") } else { b.remove_css_class("current") }
        }
        self.title.set_text(page);
        self.stack.set_visible_child_name(page);
        self.back.set_sensitive(self.pos > 0);
        self.fwd.set_sensitive(self.pos + 1 < self.history.len());
    }

    fn go(&mut self, page: &'static str) {
        if self.history[self.pos] != page {
            self.history.truncate(self.pos + 1);
            self.history.push(page);
            self.pos += 1;
            self.show();
        }
    }
}

fn settings_window(app: &gtk::Application) -> gtk::ApplicationWindow {
    let look = Look::new();
    let user = user_name();
    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Instellingen")
        .default_width(960)
        .default_height(760)
        .css_classes(["settings"])
        .build();
    // The design draws its own window buttons in the sidebar, so drop GTK's header bar.
    win.set_titlebar(Some(&gtk::Box::new(Orientation::Horizontal, 0)));

    let root = hbox(0, "");
    let (sidebar, items, search) = sidebar(&win, &user);
    root.append(&sidebar);

    let main = vbox(0, "");
    main.set_hexpand(true);
    let back = button(&icon("M15 5l-7 7 7 7", "#c3c9c6", 16, 2.2), "Terug", "nav-btn");
    let fwd = button(&icon("M9 5l7 7-7 7", "#c3c9c6", 16, 2.2), "Vooruit", "nav-btn");
    let title = label("", "page-title");
    let header = hbox(8, "header");
    header.append(&back);
    header.append(&fwd);
    header.append(&title);
    main.append(&gtk::WindowHandle::builder().child(&header).build());

    let stack = gtk::Stack::new();
    stack.set_vexpand(true);
    let link = Link::connect();
    pages::init(link.clone());
    for name in NAV.iter().flat_map(|g| g.iter().map(|e| e.0)) {
        let page = match name {
            "Weergave" => appearance(&look, link.clone()),
            "Wifi" => net::wifi_page(),
            "Bluetooth" => net::bluetooth_page(),
            "Netwerk" => net::network_page(),
            _ => pages::page(name),
        };
        stack.add_named(&page, Some(name));
    }
    main.append(&stack);
    root.append(&main);
    win.set_child(Some(&root));

    let nav = Rc::new(RefCell::new(Nav { items, history: vec!["Weergave"], pos: 0, title, stack, back: back.clone(), fwd: fwd.clone() }));
    nav.borrow().show();
    for (page, b) in &nav.borrow().items {
        let (nav, page) = (nav.clone(), *page);
        b.connect_clicked(move |_| nav.borrow_mut().go(page));
    }
    let n = nav.clone();
    back.connect_clicked(move |_| {
        let mut n = n.borrow_mut();
        n.pos -= 1;
        n.show();
    });
    let n = nav.clone();
    fwd.connect_clicked(move |_| {
        let mut n = n.borrow_mut();
        n.pos += 1;
        n.show();
    });
    let n = nav.clone();
    search.connect_search_changed(move |s| {
        let q = s.text().to_lowercase();
        for (page, b) in &n.borrow().items {
            b.set_visible(page.to_lowercase().contains(&q));
        }
    });
    win
}

fn sidebar(win: &gtk::ApplicationWindow, user: &str) -> (gtk::Box, Vec<(&'static str, gtk::Button)>, gtk::SearchEntry) {
    let side = vbox(10, "sidebar");
    side.set_size_request(240, -1);

    let lights = hbox(8, "lights");
    for (name, class) in [("Sluiten", "close"), ("Minimaliseren", "minimize"), ("Maximaliseren", "maximize")] {
        let b = button(&gtk::Box::new(Orientation::Horizontal, 0), name, "light");
        b.add_css_class(class);
        let w = win.clone();
        b.connect_clicked(move |_| match class {
            "close" => w.close(),
            "minimize" => w.minimize(),
            _ if w.is_maximized() => w.unmaximize(),
            _ => w.maximize(),
        });
        lights.append(&b);
    }
    side.append(&gtk::WindowHandle::builder().child(&lights).build());

    let search = gtk::SearchEntry::builder().placeholder_text("Zoeken").css_classes(["search-box"]).build();
    search.update_property(&[gtk::accessible::Property::Label("Zoek een instelling")]);
    side.append(&search);

    let text = vbox(0, "");
    text.set_valign(Align::Center);
    text.append(&label(user, "account-name"));
    text.append(&label("Gebruikersaccount", "muted-small"));
    let account = hbox(10, "");
    account.append(&avatar(&initial(user), "avatar"));
    account.append(&text);
    let account = button(&account, user, "account");
    side.append(&account);

    let nav = vbox(12, "");
    let mut items = Vec::new();
    for group in NAV {
        let g = vbox(0, "");
        for &(page, fill, d) in *group {
            let r = hbox(10, "");
            r.append(&tile(d, fill, 20, 12, 5, 2.4));
            r.append(&label(page, ""));
            let b = button(&r, page, "nav-item");
            g.append(&b);
            items.push((page, b));
        }
        nav.append(&g);
    }
    let gebruikers = items.iter().find(|(p, _)| *p == "Gebruikers").map(|(_, b)| b.clone());
    account.connect_clicked(move |_| if let Some(b) = &gebruikers { b.emit_clicked() });
    side.append(&scrolled(&nav));
    (side, items, search)
}

/// The Weergave page.
fn appearance(look: &Rc<Look>, link: Option<Rc<Link>>) -> gtk::ScrolledWindow {
    let page = vbox(16, "content");

    // Theme, accent, font, effects and corners are Den's settings (settings.conf).
    let theme = pages::pref(|s| s.str("appearance.theme", "dark").to_owned());
    let accent = pages::pref(|s| s.str("appearance.accent", ACCENTS[0].1).to_owned());
    look.accent.set(ACCENTS.iter().position(|a| a.1 == accent).unwrap_or(0));
    let font = pages::pref(|s| s.str("appearance.font", FONTS[0]).to_owned());
    look.font.set(FONTS.iter().position(|f| *f == font).unwrap_or(0));
    look.paint();
    const THEME_KEYS: [&str; 3] = ["light", "dark", "auto"];

    let card = vbox(14, "card");
    card.add_css_class("card-pad");
    card.append(&label("Thema", "section-title"));
    let themes = hbox(20, "");
    let mut buttons: Vec<gtk::Button> = Vec::new();
    for (i, &(name, _, _, _, split)) in THEMES.iter().enumerate() {
        let canvas = gtk::Fixed::new();
        canvas.set_size_request(118, 72);
        if split {
            canvas.put(&block(59, 72, "pv-0"), 0.0, 0.0);
        }
        canvas.put(&block(74, 44, &format!("pv-win-{i}")), 14.0, 14.0);
        canvas.put(&block(30, 5, "accent-bg"), 20.0, 20.0);
        canvas.put(&block(50, 4, &format!("pv-line-{i}")), 20.0, 30.0);
        canvas.put(&block(40, 4, &format!("pv-line-{i}")), 20.0, 38.0);
        let preview = hbox(0, "preview");
        preview.add_css_class(&format!("pv-{i}"));
        preview.append(&canvas);
        let inner = vbox(8, "");
        inner.append(&preview);
        let l = label(name, "theme-label");
        l.set_xalign(0.5);
        inner.append(&l);
        let b = button(&inner, name, "theme");
        if THEME_KEYS[i] == theme {
            b.add_css_class("selected");
        }
        buttons.push(b);
    }
    select_on_click(&buttons, |i| pages::save("appearance.theme", THEME_KEYS[i]));
    for b in &buttons {
        themes.append(b);
    }
    card.append(&themes);
    page.append(&card);

    // Accent colour
    let swatches = hbox(10, "");
    let buttons: Vec<gtk::Button> = ACCENTS
        .iter()
        .enumerate()
        .map(|(i, (name, _))| {
            let b = button(&gtk::Box::new(Orientation::Horizontal, 0), name, "swatch");
            b.add_css_class(&format!("swatch-{i}"));
            if i == look.accent.get() {
                b.add_css_class("selected");
            }
            swatches.append(&b);
            b
        })
        .collect();
    let l = look.clone();
    select_on_click(&buttons, move |i| {
        l.accent.set(i);
        l.paint();
        pages::save("appearance.accent", ACCENTS[i].1);
    });
    let card = vbox(0, "card");
    card.append(&row("Accentkleur", &swatches, "row-tall"));
    page.append(&card);

    // Effects
    let card = vbox(0, "card");
    for (i, (name, key)) in EFFECTS.iter().enumerate() {
        let sw = switch(name, !key.is_empty() && pages::pref(|s| s.bool(key, true)));
        if !key.is_empty() {
            sw.connect_active_notify(move |s| pages::save(key, s.is_active()));
        }
        // Inside Den, Verminder beweging is live: Den and its shell fade instead of moving.
        if let (Some(link), "Verminder beweging") = (&link, *name) {
            sw.set_active(link.reduce_motion);
            let link = link.clone();
            sw.connect_active_notify(move |s| link.send(&DenCommand::SetReduceMotion(s.is_active())));
        }
        card.append(&row(name, &sw, if i == 0 { "row" } else { "row-divided" }));
    }
    page.append(&card);

    // Font and corners
    let card = vbox(0, "card");
    let font = gtk::DropDown::from_strings(&FONTS);
    font.set_selected(look.font.get() as u32);
    font.update_property(&[gtk::accessible::Property::Label("Systeemlettertype")]);
    let l = look.clone();
    font.connect_selected_notify(move |d| {
        l.font.set(d.selected() as usize);
        l.paint();
        pages::save("appearance.font", FONTS[d.selected() as usize]);
    });
    card.append(&row("Systeemlettertype", &font, "row"));
    let range = hbox(12, "");
    range.append(&label("Recht", "muted-small"));
    let radius = pages::pref(|s| s.num("windows.radius", 12.0, 0.0, 24.0));
    let corners = pages::range("Afronding vensterhoeken", 0.0, 24.0, 1.0, radius, |v| pages::save("windows.radius", v.round()));
    corners.set_size_request(180, -1);
    range.append(&corners);
    range.append(&label("Rond", "muted-small"));
    card.append(&row("Afronding vensterhoeken", &range, "row-divided"));
    page.append(&card);

    scrolled(&page)
}

fn hero_card(d: &str, fill: &str, title: &str, sub: &str) -> gtk::Box {
    let h = hbox(14, "card");
    h.add_css_class("hero");
    h.append(&tile(d, fill, 44, 24, 11, 2.0));
    let text = vbox(0, "");
    text.set_valign(Align::Center);
    text.append(&label(title, "hero-title"));
    text.append(&label(sub, "muted-12"));
    h.append(&text);
    h
}

/// An optional grey heading over a card of rows with dividers between them.
fn section(title: Option<&str>, rows: Vec<gtk::Widget>) -> gtk::Box {
    let sec = vbox(0, "");
    if let Some(t) = title {
        sec.append(&label(t, "section-head"));
    }
    let card = vbox(0, "card");
    for (i, w) in rows.into_iter().enumerate() {
        if i > 0 {
            w.add_css_class("divided");
        }
        card.append(&w);
    }
    sec.append(&card);
    sec
}

/// One row's line: optional icon tile, label (accent-coloured for action rows) with optional subtitle, control on the right.
fn line(text: &str, sub: Option<&str>, icon: Option<(&str, &str)>, accent: bool, control: Option<gtk::Widget>) -> gtk::Box {
    let left = hbox(10, "");
    left.set_hexpand(true);
    if let Some((d, fill)) = icon {
        left.append(&tile(d, fill, 26, 15, 7, 2.2));
    }
    let words = vbox(0, "");
    words.set_valign(Align::Center);
    let l = label(text, "row-label");
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    if accent {
        l.add_css_class("accent-fg");
    }
    words.append(&l);
    if let Some(s) = sub {
        words.append(&label(s, "muted-small"));
    }
    left.append(&words);
    let line = hbox(16, "setting");
    if sub.is_some() {
        line.add_css_class("with-sub");
    }
    line.append(&left);
    if let Some(c) = control {
        c.set_valign(Align::Center);
        line.append(&c);
    }
    line
}

/// A value with the "opens more" chevron.
fn chevron(value: &str) -> gtk::Box {
    let b = hbox(8, "");
    if !value.is_empty() {
        b.append(&label(value, "value"));
    }
    b.append(&icon("M9 5l7 7-7 7", "#a2aaa6", 12, 2.6));
    b
}

/// A status dot (accent when ok) with its word.
fn status_mark(value: &str, ok: bool) -> gtk::Box {
    let b = hbox(8, "");
    let dot = block(8, 8, "dot");
    dot.set_valign(Align::Center);
    if ok {
        dot.add_css_class("ok");
    }
    b.append(&dot);
    if !value.is_empty() {
        b.append(&label(value, "status"));
    }
    b
}

fn user_row(name: &str, sub: &str) -> gtk::Box {
    let r = hbox(12, "user-row");
    r.append(&avatar(&initial(name), "avatar-lg"));
    let text = vbox(0, "");
    text.set_valign(Align::Center);
    text.set_hexpand(true);
    text.append(&label(name, "user-name"));
    text.append(&label(sub, "muted-12"));
    r.append(&text);
    let change = button(&label("Wijzigen…", ""), "Wijzigen", "pill");
    change.set_valign(Align::Center);
    r.append(&change);
    r
}

// ---------- screens (live, through Den's IPC socket) ----------

/// The link to den-compositor: its screens as they were when the window opened, and a way to send commands.
struct Link {
    stream: RefCell<UnixStream>,
    screens: Vec<ScreenInfo>,
    reduce_motion: bool,
}

impl Link {
    /// None outside Den (no `$DEN_SOCKET`) or when Den does not answer within a second.
    fn connect() -> Option<Rc<Self>> {
        let path = std::env::var_os(den_ipc::SOCKET_ENV)?;
        let stream = UnixStream::connect(path).ok()?;
        stream.set_read_timeout(Some(std::time::Duration::from_secs(1))).ok()?;
        // Den sends its state to every new client right away.
        let mut line = String::new();
        BufReader::new(stream.try_clone().ok()?).read_line(&mut line).ok()?;
        let state: State = serde_json::from_str(&line).ok()?;
        Some(Rc::new(Link { stream: RefCell::new(stream), screens: state.screens, reduce_motion: state.reduce_motion }))
    }

    fn send(&self, cmd: &DenCommand) {
        let line = serde_json::to_string(cmd).expect("command serializes") + "\n";
        if let Err(e) = self.stream.borrow_mut().write_all(line.as_bytes()) {
            eprintln!("den-settings: lost Den: {e}");
        }
    }
}

fn leak(s: String) -> &'static str {
    // Built once per window; a few short strings.
    s.leak()
}

fn screen_title(s: &ScreenInfo) -> &'static str {
    if s.builtin { "Ingebouwd scherm" } else { leak(format!("Extern scherm ({})", s.name)) }
}

fn scale_labels() -> &'static [&'static str] {
    let labels: Vec<&'static str> = den_ipc::SCALES.iter().map(|s| leak(format!("{}%", (s * 100.0).round()))).collect();
    labels.leak()
}

fn nearest_scale(scale: f64) -> usize {
    let diff = |i: usize| (den_ipc::SCALES[i] - scale).abs();
    (0..den_ipc::SCALES.len()).min_by(|a, b| diff(*a).total_cmp(&diff(*b))).unwrap_or(0)
}

/// The monitors drawn to scale against each other by logical size, the primary (first) one highlighted.
fn live_displays(screens: &[ScreenInfo]) -> gtk::Box {
    let logical = |s: &ScreenInfo| (s.width as f64 / s.scale, s.height as f64 / s.scale);
    let k = screens.first().map_or(1.0, |s| 180.0 / logical(s).0.max(1.0));
    let row = hbox(18, "displays");
    let inner = hbox(18, "");
    inner.set_halign(Align::Center);
    inner.set_hexpand(true);
    for (i, s) in screens.iter().enumerate() {
        let (w, h) = logical(s);
        let m = vbox(8, "");
        m.set_valign(Align::Center);
        let screen = block((w * k).round() as i32, (h * k).round() as i32, "monitor");
        screen.add_css_class(if i == 0 { "main" } else { "external" });
        if i == 0 {
            let bar = block(-1, 5, "monitor-bar");
            bar.set_hexpand(true);
            bar.set_valign(Align::Start);
            screen.append(&bar);
        }
        m.append(&screen);
        let l = label(if s.builtin { "Ingebouwd scherm" } else { &s.name }, if i == 0 { "monitor-name" } else { "muted-12" });
        l.set_xalign(0.5);
        m.append(&l);
        inner.append(&m);
    }
    row.append(&inner);
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_choice() {
        assert_eq!(scale_labels(), ["100%", "125%", "150%", "200%"]);
        assert_eq!(nearest_scale(1.25), 1);
        assert_eq!(nearest_scale(1.1), 0);
        assert_eq!(nearest_scale(3.0), 3);
    }
}
