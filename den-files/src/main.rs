//! Den files: the design's file browser (Apps › Files) over the real file system.
//! A regular toplevel window; `den-files <map>` opens a window at that folder.

use gtk::prelude::*;
use gtk::{gio, glib, Align, Orientation};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const ACCENT: &str = "#6fbf9a";
const MUTED: &str = "#a2aaa6";
const MONTHS: [&str; 12] = ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"];

/// The design's sample-picture glows: (base, lower-left, upper-right). Pictures pick one by name.
const GLOWS: [(&str, &str, &str); 6] = [
    ("#0d211d", "#1f5a48", "#2d6e58"),
    ("#2a2118", "#b8925a", "#6e5a3c"),
    ("#0f1a2a", "#2f5f8f", "#6f9fc9"),
    ("#1f1626", "#6e4a86", "#c493d8"),
    ("#d9dfdc", "#ffffff", "#a7b8b0"),
    ("#241a14", "#c25a26", "#e2a96b"),
];

/// Icon paths from the design (24×24, stroked).
mod ic {
    pub const RECENT: &str = "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M12 7v5l3 2";
    pub const HOME: &str = "M4 11l8-7 8 7v9h-5v-6H9v6H4z";
    pub const DESKTOP: &str = "M3 5h18v11H3zM9 20h6M12 16v4";
    pub const DOCS: &str = "M7 3h7l4 4v14H7zM14 3v4h4";
    pub const DOWNLOAD: &str = "M12 4v11M7 10l5 5 5-5M5 20h14";
    pub const IMAGE: &str = "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4";
    pub const CODE: &str = "M8 8l-4 4 4 4M16 8l4 4-4 4";
    pub const DISK: &str = "M3 14h18v5H3zM5 14l2-9h10l2 9M17 16.5h.01";
    pub const TRASH: &str = "M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12";
    pub const FOLDER: &str = "M3 7.5A1.5 1.5 0 0 1 4.5 6H9l2 2h8.5A1.5 1.5 0 0 1 21 9.5v8A1.5 1.5 0 0 1 19.5 19h-15A1.5 1.5 0 0 1 3 17.5z";
    pub const GRID: &str = "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z";
    pub const LIST: &str = "M4 6h16M4 12h16M4 18h16";
    pub const COLUMNS: &str = "M4 4h16v16H4zM9.5 4v16M15 4v16";
    pub const INFO: &str = "M4 5h16v14H4zM14 5v14";
    pub const CHEVRON: &str = "M9 5l7 7-7 7";
}

// ---------- entries ----------

#[derive(Clone, PartialEq)]
enum Place {
    Recent,
    Dir(PathBuf),
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Grid,
    List,
    Columns,
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Name,
    Modified,
    Size,
    Kind,
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    name: String,
    dir: bool,
    size: u64,
    /// Unix seconds.
    modified: i64,
    /// Visible items inside, for folders.
    count: usize,
}

impl Entry {
    fn read(path: PathBuf) -> Option<Self> {
        let md = std::fs::metadata(&path).ok()?;
        let name = path.file_name().map_or_else(|| os_name().to_owned(), |n| n.to_string_lossy().into_owned());
        let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        let count = if md.is_dir() { std::fs::read_dir(&path).map_or(0, |r| r.flatten().filter(|e| !hidden(&e.file_name().to_string_lossy())).count()) } else { 0 };
        Some(Entry { name, dir: md.is_dir(), size: if md.is_dir() { 0 } else { md.len() }, modified, count, path })
    }

    fn ext(&self) -> String {
        if self.dir { String::new() } else { self.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() }
    }

    /// (kind, badge colour)
    fn kind(&self) -> (&'static str, &'static str) {
        if self.dir { ("Map", "") } else { kind(&self.ext()) }
    }

    fn is_image(&self) -> bool {
        self.kind().0 == "Afbeelding"
    }

    fn kind_label(&self) -> String {
        match (self.dir, self.ext()) {
            (true, _) => "Map".into(),
            (false, e) if e.is_empty() => self.kind().0.into(),
            (false, e) => format!("{} ({})", self.kind().0, e.to_uppercase()),
        }
    }

    fn size_label(&self) -> String {
        match (self.dir, self.count) {
            (true, 0) => "—".into(),
            (true, 1) => "1 onderdeel".into(),
            (true, n) => format!("{n} onderdelen"),
            (false, _) => fmt_size(self.size),
        }
    }
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn kind(ext: &str) -> (&'static str, &'static str) {
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" | "heic" => ("Afbeelding", ""),
        "odt" | "doc" | "docx" | "rtf" => ("Document", "#2f78b5"),
        "rs" | "toml" | "lock" | "c" | "h" | "cpp" | "py" | "js" | "ts" | "json" | "html" | "css" | "go" | "java" | "kt" => ("Broncode", "#3d6fb0"),
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" => ("Audio", "#b8304f"),
        "zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" => ("Archief", "#8a6a3a"),
        "mp4" | "mkv" | "webm" | "mov" | "avi" => ("Video", "#5b3a8a"),
        "ods" | "xls" | "xlsx" | "csv" => ("Spreadsheet", "#2e8a5e"),
        "pdf" => ("PDF-document", "#c8423b"),
        "iso" | "img" => ("Schijfkopie", "#5b6461"),
        "sh" | "bash" | "zsh" | "fish" => ("Script", "#151a19"),
        "md" | "txt" | "log" | "conf" | "ini" => ("Tekst", "#4a5652"),
        _ => ("Bestand", "#4a5652"),
    }
}

/// Sizes the design's way: decimal units, one decimal under 10, Dutch comma.
fn fmt_size(b: u64) -> String {
    if b < 1000 {
        return format!("{b} B");
    }
    let (mut v, mut i) = (b as f64 / 1000.0, 0);
    while v >= 1000.0 && i < 3 {
        v /= 1000.0;
        i += 1;
    }
    let n = if v < 10.0 { format!("{v:.1}").replace('.', ",") } else { format!("{}", v.round()) };
    format!("{n} {}", ["kB", "MB", "GB", "TB"][i])
}

/// "Vandaag 09:12", "Gisteren 16:40" or "14 dec 2026".
fn fmt_date(secs: i64, now: &glib::DateTime) -> String {
    let Ok(d) = glib::DateTime::from_unix_local(secs) else { return "—".into() };
    let same = |a: &glib::DateTime| a.ymd() == d.ymd();
    if same(now) {
        format!("Vandaag {:02}:{:02}", d.hour(), d.minute())
    } else if now.add_days(-1).is_ok_and(|y| same(&y)) {
        format!("Gisteren {:02}:{:02}", d.hour(), d.minute())
    } else {
        format!("{} {} {}", d.day_of_month(), MONTHS[d.month() as usize - 1], d.year())
    }
}

fn now() -> glib::DateTime {
    glib::DateTime::now_local().expect("local time")
}

fn os_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("NAME=").map(|v| v.trim_matches('"').to_owned())))
            .unwrap_or_else(|| "Computer".into())
    })
}

fn trash() -> PathBuf {
    glib::user_data_dir().join("Trash/files")
}

fn load(place: &Place) -> Vec<Entry> {
    match place {
        Place::Dir(p) => std::fs::read_dir(p)
            .map(|r| r.flatten().filter(|e| !hidden(&e.file_name().to_string_lossy())).filter_map(|e| Entry::read(e.path())).collect())
            .unwrap_or_default(),
        Place::Recent => {
            let mut v: Vec<Entry> = gtk::RecentManager::default()
                .items()
                .iter()
                .filter_map(|i| gio::File::for_uri(&i.uri()).path())
                .filter_map(Entry::read)
                .filter(|e| !e.dir)
                .collect();
            v.sort_by_key(|e| -e.modified);
            v.dedup_by(|a, b| a.path == b.path);
            v.truncate(20);
            v
        }
    }
}

fn sort(v: &mut [Entry], key: Sort, desc: bool) {
    v.sort_by(|a, b| {
        let o = match key {
            // Folders stay on top either way, as in the design.
            Sort::Name => return b.dir.cmp(&a.dir).then_with(|| {
                let o = a.name.to_lowercase().cmp(&b.name.to_lowercase());
                if desc { o.reverse() } else { o }
            }),
            Sort::Modified => b.modified.cmp(&a.modified),
            Sort::Size => b.size.cmp(&a.size).then_with(|| b.count.cmp(&a.count)),
            Sort::Kind => a.kind_label().cmp(&b.kind_label()),
        };
        if desc { o.reverse() } else { o }
    });
}

fn title(place: &Place) -> String {
    match place {
        Place::Recent => "Recent".into(),
        Place::Dir(p) if p == &glib::home_dir() => "Thuismap".into(),
        Place::Dir(p) if p == &trash() => "Prullenbak".into(),
        Place::Dir(p) => p.file_name().map_or_else(|| os_name().to_owned(), |n| n.to_string_lossy().into_owned()),
    }
}

/// Each folder from the root down to `p`, with its label; the root is named after the system.
fn trail(p: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<_> = p.ancestors().map(|a| (a.file_name().map_or_else(|| os_name().to_owned(), |n| n.to_string_lossy().into_owned()), a.to_owned())).collect();
    v.reverse();
    v
}

fn free_space(p: &Path) -> Option<String> {
    let info = gio::File::for_path(p).query_filesystem_info("filesystem::free", gio::Cancellable::NONE).ok()?;
    Some(fmt_size(info.attribute_uint64("filesystem::free")))
}

/// The sidebar: (group, [(label, icon, place)]). Folders that don't exist on this machine are left out.
fn places() -> Vec<(&'static str, Vec<(String, &'static str, Place)>)> {
    let home = glib::home_dir();
    let special = |d| glib::user_special_dir(d).filter(|p| p != &home && p.is_dir());
    let mut fav = vec![("Recent".to_owned(), ic::RECENT, Place::Recent), ("Thuismap".to_owned(), ic::HOME, Place::Dir(home.clone()))];
    for (label, d, dir) in [
        ("Bureaublad", ic::DESKTOP, special(glib::UserDirectory::Desktop)),
        ("Documenten", ic::DOCS, special(glib::UserDirectory::Documents)),
        ("Downloads", ic::DOWNLOAD, special(glib::UserDirectory::Downloads)),
        ("Afbeeldingen", ic::IMAGE, special(glib::UserDirectory::Pictures)),
        ("Projecten", ic::CODE, ["Projecten", "Projects"].iter().map(|n| home.join(n)).find(|p| p.is_dir())),
    ] {
        if let Some(dir) = dir {
            fav.push((label.to_owned(), d, Place::Dir(dir)));
        }
    }
    // shortcut: no removable drives, network or tags yet (the design's [USB-stick], Netwerk and Tags groups); add them with gio::VolumeMonitor and xattrs when needed.
    let locs = vec![(os_name().to_owned(), ic::DISK, Place::Dir("/".into())), ("Prullenbak".to_owned(), ic::TRASH, Place::Dir(trash()))];
    vec![("Favorieten", fav), ("Locaties", locs)]
}

// ---------- drawing ----------

thread_local! {
    /// One paintable per distinct SVG, shared by every icon that draws it.
    static SVGS: RefCell<HashMap<String, gtk::Svg>> = RefCell::new(HashMap::new());
}

fn paint_svg(src: String, size: i32) -> gtk::Image {
    let svg = SVGS.with_borrow_mut(|m| m.entry(src).or_insert_with_key(|s| gtk::Svg::from_bytes(&glib::Bytes::from(s.as_bytes()))).clone());
    let img = gtk::Image::from_paintable(Some(&svg));
    img.set_pixel_size(size);
    img
}

/// A stroked line icon from one SVG path, like every icon in the design.
fn icon(d: &str, color: &str, size: i32, stroke: f32) -> gtk::Image {
    paint_svg(
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{d}" fill="none" stroke="{color}" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
        size,
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Size {
    Small,
    Grid,
    Preview,
}

/// The design's file icons: a folder, a picture or a page with a coloured badge.
fn file_icon(e: &Entry, size: Size) -> gtk::Widget {
    if e.dir {
        let px = match size { Size::Small => 18, Size::Grid => 60, Size::Preview => 112 };
        let shine = if size == Size::Small { "" } else { r##"<rect x="4" y="15" width="56" height="3" fill="#ffffff" opacity="0.25"/>"## };
        return paint_svg(
            format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="52" viewBox="0 0 64 52"><path d="M4 10a4 4 0 0 1 4-4h15l5 5h28a4 4 0 0 1 4 4v4H4z" fill="#2f6a55"/><rect x="4" y="15" width="56" height="35" rx="5" fill="{ACCENT}"/>{shine}</svg>"##),
            px,
        )
        .upcast();
    }
    if e.is_image() {
        if size == Size::Preview {
            // shortcut: decodes the whole picture on the UI thread; fine for photos, move to a thumbnail thread if huge files stall the window.
            let pic = gtk::Picture::builder().file(&gio::File::for_path(&e.path)).content_fit(gtk::ContentFit::Cover).css_classes(["pic"]).build();
            pic.set_size_request(200, 130);
            pic.set_overflow(gtk::Overflow::Hidden);
            pic.set_halign(Align::Center);
            pic.set_valign(Align::Center);
            return pic.upcast();
        }
        let glow = e.name.bytes().map(u32::from).sum::<u32>() as usize % GLOWS.len();
        let b = gtk::Box::builder().css_classes(["thumb", if size == Size::Small { "small" } else { "grid" }, &format!("glow-{glow}")]).build();
        b.set_halign(Align::Center);
        b.set_valign(Align::Center);
        return b.upcast();
    }
    let badge = e.kind().1;
    let px = match size { Size::Small => 17, Size::Grid => 58, Size::Preview => 106 };
    let page = paint_svg(
        format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="58" viewBox="0 0 48 58"><path d="M6 2h24l14 14v38a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z" fill="#e9edeb"/><path d="M30 2v12a2 2 0 0 0 2 2h12z" fill="#c3cbc7"/><rect x="8" y="37" width="32" height="13" rx="3" fill="{badge}"/></svg>"##),
        px,
    );
    let ext = e.ext().to_uppercase();
    if size == Size::Small || ext.is_empty() {
        return page.upcast();
    }
    // The badge text is a label over the page, at the badge's height.
    let o = gtk::Overlay::builder().child(&page).build();
    let l = gtk::Label::builder().label(ext.chars().take(4).collect::<String>()).css_classes(["ext", if size == Size::Grid { "ext-grid" } else { "ext-big" }]).build();
    l.set_halign(Align::Center);
    l.set_valign(Align::End);
    o.add_overlay(&l);
    o.upcast()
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

/// A one-line label that ellipsizes instead of widening the window.
fn line(text: &str, class: &str) -> gtk::Label {
    let l = label(text, class);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l
}

fn button(child: &impl IsA<gtk::Widget>, name: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::builder().child(child).css_classes([class]).build();
    b.update_property(&[gtk::accessible::Property::Label(name)]);
    b
}

fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(child).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).hexpand(true).build()
}

// ---------- window ----------

struct Ui {
    win: gtk::ApplicationWindow,
    title: gtk::Label,
    back: gtk::Button,
    fwd: gtk::Button,
    side: Vec<(Place, gtk::Button)>,
    search: gtk::SearchEntry,
    holder: gtk::Box,
    info: gtk::Box,
    crumbs: gtk::Box,
    status: gtk::Label,
}

struct Files {
    ui: Ui,
    hist: Vec<Place>,
    idx: usize,
    view: View,
    sort: Sort,
    desc: bool,
    query: String,
    entries: Vec<Entry>,
    items: Vec<(Entry, gtk::Button)>,
    /// The columns view's second column and what it shows.
    sub: Option<(gtk::Box, Vec<(Entry, gtk::Button)>)>,
    sel: Option<Entry>,
    sub_sel: Option<Entry>,
}

type App = Rc<RefCell<Files>>;

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id("dev.den.Files").flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    app.connect_startup(|_| load_css());
    app.connect_activate(|app| match app.active_window() {
        Some(win) => win.present(),
        None => window(app, Place::Dir(glib::home_dir())),
    });
    app.connect_open(|app, files, _| {
        for f in files {
            match f.path().filter(|p| p.is_dir()) {
                Some(p) => window(app, Place::Dir(p)),
                None => eprintln!("den-files: {} is no folder", f.uri()),
            }
        }
    });
    app.run()
}

fn load_css() {
    let mut css = include_str!("style.css").to_owned();
    for (i, (base, a, b)) in GLOWS.iter().enumerate() {
        css += &format!(
            "window.files .thumb.glow-{i} {{ background-color: {base}; background-image: radial-gradient(circle at 15% 95%, {a}, transparent 60%), radial-gradient(circle at 90% 5%, {b}, transparent 55%); }}
             window.files .thumb.small.glow-{i} {{ background-image: none; background-color: {a}; }}\n"
        );
    }
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&css.replace("@accent", ACCENT));
    gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().expect("no display"), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

fn window(app: &gtk::Application, start: Place) {
    let win = gtk::ApplicationWindow::builder().application(app).title("Bestanden").default_width(1120).default_height(720).css_classes(["files"]).build();
    // The design draws its own window buttons in the sidebar, so drop GTK's header bar.
    win.set_titlebar(Some(&gtk::Box::new(Orientation::Horizontal, 0)));
    let root = hbox(0, "");

    // sidebar
    let side = vbox(2, "sidebar");
    side.set_size_request(210, -1);
    // Set explicitly, so expanding children don't make the column take the window's spare width.
    side.set_hexpand(false);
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
    let nav = vbox(10, "");
    let mut side_items = Vec::new();
    for (group, items) in places() {
        let g = vbox(1, "");
        g.append(&label(group, "group"));
        for (text, d, place) in items {
            let r = hbox(9, "");
            r.append(&icon(d, ACCENT, 16, 1.9));
            r.append(&line(&text, ""));
            let b = button(&r, &text, "nav-item");
            g.append(&b);
            side_items.push((place, b));
        }
        nav.append(&g);
    }
    side.append(&scrolled(&nav));
    root.append(&side);

    // toolbar
    let main = vbox(0, "");
    main.set_hexpand(true);
    let back = button(&icon("M15 5l-7 7 7 7", "#c3c9c6", 16, 2.2), "Terug", "nav-btn");
    let fwd = button(&icon(ic::CHEVRON, "#c3c9c6", 16, 2.2), "Vooruit", "nav-btn");
    let title = line("", "page-title");
    title.set_hexpand(true);
    let bar = hbox(10, "toolbar");
    bar.append(&back);
    bar.append(&fwd);
    bar.append(&title);
    let seg = hbox(0, "seg");
    seg.update_property(&[gtk::accessible::Property::Label("Weergave")]);
    let mut views = Vec::new();
    for (view, name, d) in [(View::Grid, "Raster", ic::GRID), (View::List, "Lijst", ic::LIST), (View::Columns, "Kolommen", ic::COLUMNS)] {
        let t = gtk::ToggleButton::builder().child(&icon(d, "#ecefed", 14, 2.0)).active(view == View::Grid).build();
        t.update_property(&[gtk::accessible::Property::Label(name)]);
        if let Some((_, first)) = views.first() {
            t.set_group(Some(first));
        }
        seg.append(&t);
        views.push((view, t));
    }
    bar.append(&seg);
    let info_btn = gtk::ToggleButton::builder().child(&icon(ic::INFO, "#c3c9c6", 16, 2.0)).active(true).css_classes(["nav-btn"]).build();
    info_btn.update_property(&[gtk::accessible::Property::Label("Infopaneel")]);
    bar.append(&info_btn);
    let search = gtk::SearchEntry::builder().placeholder_text("Zoeken").css_classes(["search-box"]).width_request(170).build();
    bar.append(&search);
    main.append(&gtk::WindowHandle::builder().child(&bar).build());

    // content + info pane
    let body = hbox(0, "");
    body.set_vexpand(true);
    let holder = vbox(0, "");
    holder.set_hexpand(true);
    body.append(&holder);
    let info = vbox(14, "info-pane");
    info.set_size_request(250, -1);
    info.set_hexpand(false);
    info.update_property(&[gtk::accessible::Property::Label("Info")]);
    body.append(&info);
    main.append(&body);

    // path bar + status
    let foot = hbox(12, "footer");
    let crumbs = hbox(4, "");
    let crumb_scroll = gtk::ScrolledWindow::builder().child(&crumbs).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).hexpand(true).build();
    crumb_scroll.update_property(&[gtk::accessible::Property::Label("Pad")]);
    foot.append(&crumb_scroll);
    let status = label("", "");
    foot.append(&status);
    main.append(&foot);
    root.append(&main);
    win.set_child(Some(&root));

    let app: App = Rc::new(RefCell::new(Files {
        ui: Ui { win: win.clone(), title, back: back.clone(), fwd: fwd.clone(), side: side_items, search: search.clone(), holder: holder.clone(), info: info.clone(), crumbs, status },
        hist: vec![start.clone()],
        idx: 0,
        view: View::Grid,
        sort: Sort::Name,
        desc: false,
        query: String::new(),
        entries: Vec::new(),
        items: Vec::new(),
        sub: None,
        sel: None,
        sub_sel: None,
    }));

    for (place, b) in &app.borrow().ui.side {
        let (a, place) = (app.clone(), place.clone());
        b.connect_clicked(move |_| go(&a, place.clone()));
    }
    let a = app.clone();
    back.connect_clicked(move |_| step(&a, -1));
    let a = app.clone();
    fwd.connect_clicked(move |_| step(&a, 1));
    for (view, t) in views {
        let a = app.clone();
        t.connect_toggled(move |t| {
            if t.is_active() {
                a.borrow_mut().view = view;
                render(&a);
            }
        });
    }
    info_btn.connect_toggled(move |t| info.set_visible(t.is_active()));
    let a = app.clone();
    search.connect_search_changed(move |s| {
        a.borrow_mut().query = s.text().to_lowercase();
        render(&a);
    });
    // A click on empty space clears the selection; clicks on items are taken by their buttons first.
    let click = gtk::GestureClick::new();
    let a = app.clone();
    click.connect_released(move |_, _, _, _| {
        if a.borrow().sel.is_some() {
            deselect(&a);
        }
    });
    holder.add_controller(click);

    show(&app);
    win.present();
}

fn go(app: &App, place: Place) {
    {
        let mut f = app.borrow_mut();
        if f.hist[f.idx] == place {
            return;
        }
        let idx = f.idx + 1;
        f.hist.truncate(idx);
        f.hist.push(place);
        f.idx = idx;
    }
    show(app);
}

fn step(app: &App, by: isize) {
    {
        let mut f = app.borrow_mut();
        f.idx = f.idx.saturating_add_signed(by).min(f.hist.len() - 1);
    }
    show(app);
}

/// Loads the current place afresh and draws it.
fn show(app: &App) {
    let search = {
        let mut f = app.borrow_mut();
        f.entries = load(&f.hist[f.idx]);
        f.query.clear();
        f.ui.search.clone()
    };
    // Clearing the field re-renders through its handler; only render ourselves when it was already empty.
    if search.text().is_empty() { render(app) } else { search.set_text("") }
}

/// Redraws everything from the loaded entries; the selection is dropped.
fn render(app: &App) {
    let f = &mut *app.borrow_mut();
    let place = f.hist[f.idx].clone();
    f.sel = None;
    f.sub_sel = None;
    f.ui.title.set_text(&title(&place));
    f.ui.back.set_sensitive(f.idx > 0);
    f.ui.fwd.set_sensitive(f.idx + 1 < f.hist.len());
    for (p, b) in &f.ui.side {
        if *p == place { b.add_css_class("current") } else { b.remove_css_class("current") }
    }

    clear(&f.ui.crumbs);
    let trail = match &place {
        Place::Dir(p) => trail(p),
        Place::Recent => vec![("Recent".to_owned(), PathBuf::new())],
    };
    let last = trail.len() - 1;
    for (i, (text, path)) in trail.into_iter().enumerate() {
        let b = button(&label(&text, ""), &text, "crumb");
        if i == last {
            b.add_css_class("here");
        } else {
            let a = app.clone();
            b.connect_clicked(move |_| go(&a, Place::Dir(path.clone())));
        }
        f.ui.crumbs.append(&b);
        if i < last {
            f.ui.crumbs.append(&label("›", "sep"));
        }
    }

    let mut shown: Vec<Entry> = f.entries.iter().filter(|e| f.query.is_empty() || e.name.to_lowercase().contains(&f.query)).cloned().collect();
    sort(&mut shown, f.sort, f.desc);
    let n = shown.len();
    let free = match &place {
        Place::Dir(p) => free_space(p),
        Place::Recent => free_space(&glib::home_dir()),
    };
    f.ui.status.set_text(&format!("{n} {}{}", if n == 1 { "onderdeel" } else { "onderdelen" }, free.map(|s| format!(", {s} beschikbaar")).unwrap_or_default()));

    clear(&f.ui.holder);
    f.items.clear();
    f.sub = None;
    if shown.is_empty() {
        let empty = vbox(8, "empty");
        empty.set_valign(Align::Center);
        empty.set_vexpand(true);
        empty.append(&icon(ic::FOLDER, MUTED, 40, 1.5));
        let text = if f.query.is_empty() { "Deze map is leeg".to_owned() } else { format!("Niets gevonden voor “{}”", f.ui.search.text()) };
        let l = label(&text, "muted");
        l.set_xalign(0.5);
        empty.append(&l);
        f.ui.holder.append(&empty);
    } else {
        match f.view {
            View::Grid => {
                let flow = gtk::FlowBox::builder()
                    .homogeneous(true)
                    .selection_mode(gtk::SelectionMode::None)
                    .min_children_per_line(3)
                    .max_children_per_line(12)
                    .column_spacing(10)
                    .row_spacing(8)
                    .valign(Align::Start)
                    .css_classes(["grid"])
                    .build();
                for e in shown {
                    let b = item(app, &e, View::Grid, false);
                    flow.append(&b);
                    if let Some(c) = b.parent() {
                        c.set_focusable(false);
                    }
                    f.items.push((e, b));
                }
                f.ui.holder.append(&scrolled(&flow));
            }
            View::List => {
                let head = hbox(12, "list-head");
                for (key, name, width, right) in [(Sort::Name, "Naam", -1, false), (Sort::Modified, "Gewijzigd", 150, false), (Sort::Size, "Grootte", 110, true), (Sort::Kind, "Soort", 120, false)] {
                    let r = hbox(4, "");
                    r.append(&label(name, ""));
                    if f.sort == key {
                        r.append(&label(if f.desc { "▼" } else { "▲" }, "arrow"));
                    }
                    if right {
                        r.set_halign(Align::End);
                    }
                    let b = button(&r, name, "col-head");
                    b.update_property(&[gtk::accessible::Property::Description(if f.sort != key { "" } else if f.desc { "Aflopend gesorteerd" } else { "Oplopend gesorteerd" })]);
                    if f.sort == key {
                        b.add_css_class("sorted");
                    }
                    if width < 0 { b.set_hexpand(true) } else { b.set_size_request(width, -1) }
                    let a = app.clone();
                    b.connect_clicked(move |_| {
                        {
                            let mut f = a.borrow_mut();
                            if f.sort == key { f.desc = !f.desc } else { (f.sort, f.desc) = (key, false) }
                        }
                        render(&a);
                    });
                    head.append(&b);
                }
                f.ui.holder.append(&head);
                let rows = vbox(0, "");
                rows.set_valign(Align::Start);
                for e in shown {
                    let b = item(app, &e, View::List, false);
                    rows.append(&b);
                    f.items.push((e, b));
                }
                f.ui.holder.append(&scrolled(&rows));
            }
            View::Columns => {
                let cols = hbox(0, "");
                cols.set_vexpand(true);
                let first = vbox(1, "column");
                for e in shown {
                    let b = item(app, &e, View::Columns, false);
                    first.append(&b);
                    f.items.push((e, b));
                }
                let second = vbox(1, "column");
                for c in [&first, &second] {
                    let s = gtk::ScrolledWindow::builder().child(c).hscrollbar_policy(gtk::PolicyType::Never).width_request(230).css_classes(["column-scroll"]).build();
                    cols.append(&s);
                }
                f.sub = Some((second, Vec::new()));
                f.ui.holder.append(&cols);
            }
        }
    }
    info_pane(app, f);
}

/// One file or folder in the given view. A click selects it, a double click opens it.
fn item(app: &App, e: &Entry, view: View, in_sub: bool) -> gtk::Button {
    let b = match view {
        View::Grid => {
            let c = vbox(6, "");
            // Top-aligned, so icons line up when a name takes two lines.
            c.set_valign(Align::Start);
            let frame = vbox(0, "icon-frame");
            frame.set_size_request(64, 60);
            frame.set_halign(Align::Center);
            let ic = file_icon(e, Size::Grid);
            ic.set_vexpand(true);
            ic.set_valign(Align::Center);
            frame.append(&ic);
            c.append(&frame);
            let name = gtk::Label::builder()
                .label(&e.name)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .lines(2)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .justify(gtk::Justification::Center)
                .max_width_chars(12)
                .halign(Align::Center)
                .css_classes(["item-name"])
                .build();
            c.append(&name);
            let b = button(&c, &e.name, "item");
            b.set_size_request(100, 116);
            b
        }
        View::List => {
            let r = hbox(12, "");
            let name = hbox(8, "");
            name.set_hexpand(true);
            let ic = file_icon(e, Size::Small);
            ic.set_size_request(18, 18);
            name.append(&ic);
            name.append(&line(&e.name, ""));
            r.append(&name);
            let now = now();
            for (text, width, right) in [(fmt_date(e.modified, &now), 150, false), (e.size_label(), 110, true), (e.kind_label(), 120, false)] {
                let l = line(&text, "meta");
                l.set_size_request(width, -1);
                l.set_max_width_chars(1);
                if right {
                    l.set_xalign(1.0);
                }
                r.append(&l);
            }
            button(&r, &e.name, "row")
        }
        View::Columns => {
            let r = hbox(8, "");
            let ic = file_icon(e, Size::Small);
            ic.set_size_request(18, 18);
            r.append(&ic);
            let name = line(&e.name, "");
            name.set_hexpand(true);
            r.append(&name);
            if e.dir {
                r.append(&icon(ic::CHEVRON, "#ecefed", 10, 3.0));
            }
            button(&r, &e.name, "row")
        }
    };
    let a = app.clone();
    let entry = e.clone();
    b.connect_clicked(move |_| select(&a, &entry, in_sub));
    let twice = gtk::GestureClick::new();
    twice.set_propagation_phase(gtk::PropagationPhase::Capture);
    let a = app.clone();
    let entry = e.clone();
    twice.connect_pressed(move |_, n, _, _| {
        if n == 2 {
            open(&a, &entry);
        }
    });
    b.add_controller(twice);
    b
}

fn mark(items: &[(Entry, gtk::Button)], sel: Option<&Path>) {
    for (e, b) in items {
        if Some(e.path.as_path()) == sel { b.add_css_class("selected") } else { b.remove_css_class("selected") }
    }
}

fn select(app: &App, e: &Entry, in_sub: bool) {
    let f = &mut *app.borrow_mut();
    if in_sub {
        f.sub_sel = Some(e.clone());
        if let Some((_, items)) = &f.sub {
            mark(items, Some(&e.path));
        }
    } else {
        f.sel = Some(e.clone());
        f.sub_sel = None;
        mark(&f.items, Some(&e.path));
        // The columns view shows the selected folder's contents next to it.
        if let Some((col, items)) = &mut f.sub {
            clear(col);
            items.clear();
            if e.dir {
                let mut inner = load(&Place::Dir(e.path.clone()));
                sort(&mut inner, f.sort, f.desc);
                for x in inner {
                    let b = item(app, &x, View::Columns, true);
                    col.append(&b);
                    items.push((x, b));
                }
            }
        }
    }
    info_pane(app, f);
}

fn deselect(app: &App) {
    let f = &mut *app.borrow_mut();
    f.sel = None;
    f.sub_sel = None;
    mark(&f.items, None);
    if let Some((col, items)) = &mut f.sub {
        clear(col);
        items.clear();
    }
    info_pane(app, f);
}

fn open(app: &App, e: &Entry) {
    if e.dir {
        // Not from inside the click handler: going there rebuilds the item being clicked.
        let (a, p) = (app.clone(), e.path.clone());
        glib::idle_add_local_once(move || go(&a, Place::Dir(p)));
    } else {
        let ctx = WidgetExt::display(&app.borrow().ui.win).app_launch_context();
        if let Err(err) = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&e.path).uri(), Some(&ctx)) {
            eprintln!("den-files: {}: {err}", e.path.display());
        }
    }
}

/// The info pane: the selection, or the open folder itself when nothing is selected.
fn info_pane(app: &App, f: &Files) {
    let pane = &f.ui.info;
    clear(pane);
    let place = &f.hist[f.idx];
    let picked = f.sub_sel.clone().or_else(|| f.sel.clone());
    let own = picked.is_none();
    let entry = picked.or_else(|| match place {
        Place::Dir(p) => Entry::read(p.clone()),
        Place::Recent => None,
    });

    let preview = vbox(0, "preview");
    preview.set_size_request(-1, 150);
    let ic: gtk::Widget = match &entry {
        Some(e) => file_icon(e, Size::Preview),
        None => icon(ic::RECENT, ACCENT, 72, 1.6).upcast(),
    };
    ic.set_vexpand(true);
    ic.set_valign(Align::Center);
    preview.append(&ic);
    pane.append(&preview);

    let head = vbox(2, "");
    let name = if own { title(place) } else { entry.as_ref().map(|e| e.name.clone()).unwrap_or_default() };
    let n = label(&name, "info-name");
    n.set_wrap(true);
    n.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    // Wrapped labels ask for their whole text's width; cap it so the pane keeps the design's 250 px.
    n.set_max_width_chars(18);
    head.append(&n);
    let sub = match &entry {
        Some(e) => format!("{} · {}", e.kind_label(), e.size_label()),
        None => format!("{} onderdelen", f.entries.len()),
    };
    head.append(&label(&sub, "muted-12"));
    pane.append(&head);

    if let Some(e) = &entry {
        let table = vbox(0, "info-table");
        let where_ = e.path.parent().map(|p| trail(p).into_iter().map(|(t, _)| t).collect::<Vec<_>>().join(" › ")).unwrap_or_else(|| "—".into());
        for (k, v) in [("Soort", e.kind_label()), ("Grootte", e.size_label()), ("Gewijzigd", fmt_date(e.modified, &now())), ("Locatie", where_)] {
            let r = hbox(10, "info-row");
            r.append(&label(k, "muted"));
            let v = label(&v, "");
            v.set_hexpand(true);
            v.set_xalign(1.0);
            v.set_wrap(true);
            v.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            v.set_justify(gtk::Justification::Right);
            v.set_max_width_chars(14);
            r.append(&v);
            table.append(&r);
        }
        pane.append(&table);

        let spacer = gtk::Box::new(Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        pane.append(&spacer);
        let go_btn = gtk::Button::builder().label(if own { "Openen in Terminal" } else { "Openen" }).css_classes(["open"]).build();
        let (e, app) = (e.clone(), app.clone());
        go_btn.connect_clicked(move |_| {
            if own {
                let dir = glib::shell_quote(&e.path).to_string_lossy().into_owned();
                if let Err(err) = glib::spawn_command_line_async(format!("kitty --directory {dir}")) {
                    eprintln!("den-files: kitty: {err}");
                }
            } else {
                open(&app, &e);
            }
        });
        pane.append(&go_btn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(fmt_size(812), "812 B");
        assert_eq!(fmt_size(4200), "4,2 kB");
        assert_eq!(fmt_size(48_000), "48 kB");
        assert_eq!(fmt_size(3_400_000), "3,4 MB");
        assert_eq!(fmt_size(2_900_000_000), "2,9 GB");
    }

    #[test]
    fn kinds() {
        let e = |name: &str| Entry { path: PathBuf::from(name), name: name.into(), dir: false, size: 0, modified: 0, count: 0 };
        assert_eq!(e("Reisplan.PDF").kind_label(), "PDF-document (PDF)");
        assert!(e("Duin.png").is_image());
        assert_eq!(e("LICENSE").kind_label(), "Bestand");
    }

    #[test]
    fn dates() {
        let now = glib::DateTime::from_local(2026, 12, 17, 15, 0, 0.0).unwrap();
        let at = |d, h, m| glib::DateTime::from_local(2026, 12, d, h, m, 0.0).unwrap().to_unix();
        assert_eq!(fmt_date(at(17, 9, 12), &now), "Vandaag 09:12");
        assert_eq!(fmt_date(at(16, 16, 40), &now), "Gisteren 16:40");
        assert_eq!(fmt_date(at(14, 8, 0), &now), "14 dec 2026");
    }

    #[test]
    fn folders_first() {
        let e = |name: &str, dir| Entry { path: PathBuf::from(name), name: name.into(), dir, size: 0, modified: 0, count: 0 };
        let mut v = vec![e("b.txt", false), e("Zeta", true), e("a.txt", false), e("Alfa", true)];
        sort(&mut v, Sort::Name, true);
        assert_eq!(v.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Zeta", "Alfa", "b.txt", "a.txt"]);
    }
}
