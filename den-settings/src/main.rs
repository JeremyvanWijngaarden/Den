//! Den settings: a regular toplevel window, managed by the compositor like any app.

use gtk::prelude::*;
use gtk::{glib, Align, Orientation};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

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

const EFFECTS: [(&str, bool); 4] = [
    ("Transparantie en blur", true),
    ("Animaties", true),
    ("Vensterschaduwen", true),
    ("Verminder beweging", false),
];

/// Sidebar groups: (label, tile colour, icon path).
const NAV: &[&[(&str, &str, &str)]] = &[
    &[
        ("Wifi", "#2f78b5", "M2.5 9a14 14 0 0 1 19 0M5.5 12.5a9.5 9.5 0 0 1 13 0M8.6 16a5 5 0 0 1 6.8 0M12 19.5h.01"),
        ("Bluetooth", "#2f78b5", "M7 7l10 10-5 4V3l5 4L7 17"),
        ("Netwerk", "#2f78b5", "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M3 12h18M12 3c2.5 2.7 3.8 5.7 3.8 9s-1.3 6.3-3.8 9c-2.5-2.7-3.8-5.7-3.8-9S9.5 5.7 12 3"),
    ],
    &[
        ("Meldingen", "#c8423b", "M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15zM10 20.5h4"),
        ("Geluid", "#b8304f", "M4 9.5h3.5L12 5.5v13l-4.5-4H4zM15.5 9a4 4 0 0 1 0 6"),
        ("Niet storen", "#5b4bb0", "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z"),
    ],
    &[
        ("Algemeen", "#5b6461", "M4 7h9M17 7h3M15 5a2 2 0 1 0 0 4a2 2 0 1 0 0-4M4 17h3M11 17h9M9 15a2 2 0 1 0 0 4a2 2 0 1 0 0-4"),
        ("Weergave", "#1d2321", "M12 3a9 9 0 1 0 0 18zM12 3a9 9 0 0 1 0 18"),
        ("Bureaublad en dock", "#2e8a5e", "M3 5h18v11H3zM7 19h10"),
        ("Beeldschermen", "#2f78b5", "M3 5h18v11H3zM9 20h6M12 16v4"),
        ("Achtergrond", "#3c8a9e", "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4"),
    ],
    &[
        ("Vergrendelscherm", "#1d2321", "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3"),
        ("Privacy en beveiliging", "#2f78b5", "M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6z"),
        ("Gebruikers", "#5b6461", "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8M4.5 20a7.5 7.5 0 0 1 15 0"),
    ],
    &[
        ("Toetsenbord", "#5b6461", "M3 6h18v12H3zM7 10h.01M11 10h.01M15 10h.01M7 14h10"),
        ("Muis en touchpad", "#5b6461", "M8 3h8v18H8zM12 7v3"),
    ],
];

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
        for (_, tile, _) in NAV.iter().flat_map(|g| g.iter()) {
            css += &format!(".tile-{} {{ background-color: {tile}; }}\n", &tile[1..]);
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
             .accent-bg {{ background-color: {a}; }}
             window.settings .nav-item.current {{ background-color: {a}; color: #0d211d; }}
             window.settings switch:checked {{ background-color: {a}; }}
             window.settings scale trough highlight {{ background-color: {a}; }}
             window.settings .theme.selected .preview {{ border-color: {a}; }}"
        ));
    }
}

// ---------- small helpers (same as den-shell) ----------

fn svg(inner: &str, color: &str, size: i32) -> gtk::Image {
    let inner = inner.replace("currentColor", color);
    let src = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">{inner}</svg>"#);
    let img = gtk::Image::from_paintable(Some(&gtk::Svg::from_bytes(&glib::Bytes::from_owned(src))));
    img.set_pixel_size(size);
    img
}

/// A stroked line icon from one SVG path, like every icon in the design.
fn icon(d: &str, color: &str, size: i32, stroke: f32) -> gtk::Image {
    svg(&format!(r#"<path d="{d}" fill="none" stroke="currentColor" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"/>"#), color, size)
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

/// A box of fixed size with a CSS class, for the drawn bits of the theme previews.
fn block(w: i32, h: i32, class: &str) -> gtk::Box {
    let b = hbox(0, class);
    b.set_size_request(w, h);
    b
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
        self.stack.set_visible_child_name(if page == "Weergave" { page } else { "empty" });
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
    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Instellingen")
        .default_width(960)
        .default_height(680)
        .css_classes(["settings"])
        .build();
    // The design draws its own window buttons in the sidebar, so drop GTK's header bar.
    win.set_titlebar(Some(&gtk::Box::new(Orientation::Horizontal, 0)));

    let root = hbox(0, "");
    let (sidebar, items, search) = sidebar(&win);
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
    stack.add_named(&appearance(&look), Some("Weergave"));
    // shortcut: only Weergave is designed; the other pages show this until they get a design.
    let empty = label("Deze pagina is nog niet ontworpen.", "muted");
    empty.set_halign(Align::Center);
    stack.add_named(&empty, Some("empty"));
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

fn sidebar(win: &gtk::ApplicationWindow) -> (gtk::Box, Vec<(&'static str, gtk::Button)>, gtk::SearchEntry) {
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

    let real = glib::real_name().to_string_lossy().into_owned();
    let name = if real.is_empty() || real == "Unknown" { glib::user_name().to_string_lossy().into_owned() } else { real };
    let first = name.split_whitespace().next().unwrap_or(&name).to_owned();
    let initial = first.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let avatar = label(&initial, "avatar");
    avatar.add_css_class("accent-bg");
    avatar.set_xalign(0.5);
    let text = vbox(0, "");
    text.set_valign(Align::Center);
    text.append(&label(&first, "account-name"));
    text.append(&label("Gebruikersaccount", "muted-small"));
    let account = hbox(10, "");
    account.append(&avatar);
    account.append(&text);
    let account = button(&account, &first, "account");
    side.append(&account);

    let nav = vbox(12, "");
    let mut items = Vec::new();
    for group in NAV {
        let g = vbox(0, "");
        for &(page, tile, d) in *group {
            let t = hbox(0, "tile");
            t.add_css_class(&format!("tile-{}", &tile[1..]));
            t.set_valign(Align::Center);
            t.set_hexpand(false); // set explicitly so the icon's hexpand doesn't stretch the tile
            let img = icon(d, "#ffffff", 12, 2.4);
            img.set_hexpand(true);
            t.append(&img);
            let r = hbox(10, "");
            r.append(&t);
            r.append(&label(page, ""));
            let b = button(&r, page, "nav-item");
            g.append(&b);
            items.push((page, b));
        }
        nav.append(&g);
    }
    let gebruikers = items.iter().find(|(p, _)| *p == "Gebruikers").map(|(_, b)| b.clone());
    account.connect_clicked(move |_| if let Some(b) = &gebruikers { b.emit_clicked() });
    let scroll = gtk::ScrolledWindow::builder().child(&nav).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    side.append(&scroll);
    (side, items, search)
}

/// The Weergave page.
fn appearance(look: &Rc<Look>) -> gtk::ScrolledWindow {
    let page = vbox(16, "content");

    // Theme
    // shortcut: theme, effects and corner rounding are shown, not yet applied or saved; that needs a settings store the shell and compositor read.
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
        if i == 1 {
            b.add_css_class("selected");
        }
        buttons.push(b);
    }
    select_on_click(&buttons, |_| {});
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
    });
    let card = vbox(0, "card");
    card.append(&row("Accentkleur", &swatches, "row-tall"));
    page.append(&card);

    // Effects
    let card = vbox(0, "card");
    for (i, (name, on)) in EFFECTS.iter().enumerate() {
        let sw = gtk::Switch::builder().active(*on).build();
        sw.update_property(&[gtk::accessible::Property::Label(name)]);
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
    });
    card.append(&row("Systeemlettertype", &font, "row"));
    let corners = gtk::Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    corners.set_value(58.0);
    corners.set_size_request(180, -1);
    corners.add_css_class("corners");
    corners.update_property(&[gtk::accessible::Property::Label("Afronding vensterhoeken")]);
    let range = hbox(12, "");
    range.append(&label("Recht", "muted-small"));
    range.append(&corners);
    range.append(&label("Rond", "muted-small"));
    card.append(&row("Afronding vensterhoeken", &range, "row-divided"));
    page.append(&card);

    gtk::ScrolledWindow::builder().child(&page).hscrollbar_policy(gtk::PolicyType::Never).build()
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
