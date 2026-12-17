//! The app launcher behind the dock's Apps tile, as in the AppLauncher design: every app in pages
//! of a grid over a dimmed desktop. The grid grows out of the Apps tile, icons spring in ring by ring
//! from it, and launching an app zooms past. Animated per frame, since CSS can't aim at the dock.

use gtk::prelude::*;
use gtk::{gio, glib, graphene, gsk, Align};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::{button, hbox, icon, label, layer_window, vbox, FG, REDUCE, SEARCH};

/// cubic-bezier(x1, y1, x2, y2), as in CSS.
#[derive(Clone, Copy)]
struct Curve(f64, f64, f64, f64);

impl Curve {
    fn at(self, x: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        let Curve(x1, y1, x2, y2) = self;
        let bez = |a: f64, b: f64, t: f64| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t.powi(3);
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..30 {
            let mid = (lo + hi) / 2.0;
            if bez(x1, x2, mid) < x { lo = mid } else { hi = mid }
        }
        bez(y1, y2, (lo + hi) / 2.0)
    }
}

const SPRING: Curve = Curve(0.2, 0.9, 0.3, 1.08);
const OUT: Curve = Curve(0.2, 0.8, 0.2, 1.0);
const IN: Curve = Curve(0.4, 0.0, 1.0, 1.0);
const EASE: Curve = Curve(0.0, 0.0, 0.58, 1.0);
/// Verminder beweging: everything is a 140 ms fade.
const REDUCE_MS: f64 = 140.0;

const CELL_W: f64 = 148.6;
const ROW_H: f64 = 140.0;
const GRID_TOP: f64 = 190.0;
const SEARCH_TOP: f64 = 96.0;
const SEARCH_W: f64 = 300.0;

fn lerp(a: f64, b: f64, e: f64) -> f64 {
    a + (b - a) * e
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Off,
    Open,
    Leave,
}

/// Layout for one screen size.
#[derive(Clone, Copy)]
struct Geo {
    w: f64,
    h: f64,
    cols: usize,
    rows: usize,
    grid_x: f64,
    /// Middle of the dock's Apps tile, where the grid grows from.
    origin: (f64, f64),
}

impl Geo {
    fn per_page(&self) -> usize {
        self.cols * self.rows
    }
    fn grid_w(&self) -> f64 {
        self.cols as f64 * CELL_W
    }
    fn grid_h(&self) -> f64 {
        self.rows as f64 * ROW_H
    }
}

pub struct Apps {
    win: gtk::ApplicationWindow,
    root: gtk::Overlay,
    /// The dimmed backdrop, faded on its own (see `frame`).
    scrim: gtk::Box,
    stage: gtk::Fixed,
    search: gtk::Box,
    entry: gtk::Text,
    view: gtk::ScrolledWindow,
    grid: gtk::Fixed,
    prev: gtk::Button,
    next: gtk::Button,
    dots_row: gtk::Box,
    dots: gtk::Box,
    empty: gtk::Label,
    /// The apps that match the search, in order, with their grid buttons.
    icons: RefCell<Vec<(gtk::Button, gio::AppInfo)>>,
    all: RefCell<Vec<gio::AppInfo>>,
    /// Buttons by app id, kept across opens: loading every icon again made the first frames late.
    cache: RefCell<std::collections::HashMap<String, gtk::Button>>,
    phase: Cell<Phase>,
    start: Cell<i64>,
    page: Cell<usize>,
    page_from: Cell<f64>,
    page_start: Cell<i64>,
    offset: Cell<f64>,
    launching: Cell<Option<usize>>,
    geo: Cell<Option<Geo>>,
    ticking: Cell<bool>,
    /// The dock's Apps tile and the dock window it sits in.
    tile: RefCell<Option<(gtk::Widget, gtk::ApplicationWindow)>>,
}

/// Milliseconds since `since` (µs, monotonic, as GDK's frame clock counts).
fn ms(now: i64, since: i64) -> f64 {
    (now - since) as f64 / 1000.0
}

impl Apps {
    pub fn new(app: &gtk::Application) -> Rc<Apps> {
        // Top layer: over the bar and windows, under the dock (Overlay), which stays usable.
        let win = layer_window(app, "den-apps", Layer::Top, &[Edge::Top, Edge::Bottom, Edge::Left, Edge::Right]);
        win.set_exclusive_zone(-1);
        win.set_keyboard_mode(KeyboardMode::Exclusive);

        let scrim = vbox(0, "apps");
        scrim.set_vexpand(true);
        let root = gtk::Overlay::builder().child(&scrim).build();
        root.update_property(&[gtk::accessible::Property::Label("Apps")]);
        let stage = gtk::Fixed::new();
        root.add_overlay(&stage);
        win.set_child(Some(&root));

        let search = hbox(8, "apps-search");
        search.set_size_request(SEARCH_W as i32, 36);
        search.append(&icon(SEARCH, "#c3cbc7", 15));
        let entry = gtk::Text::builder().hexpand(true).placeholder_text("Zoeken").build();
        entry.update_property(&[gtk::accessible::Property::Label("Zoek een app")]);
        search.append(&entry);
        stage.put(&search, 0.0, 0.0);

        // Clips the grid to its pages; its own scrolling is never used (see `scroll`).
        let grid = gtk::Fixed::new();
        let viewport = gtk::Viewport::builder().scroll_to_focus(false).child(&grid).build();
        let view = gtk::ScrolledWindow::builder()
            .child(&viewport)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::External)
            .kinetic_scrolling(false)
            .build();
        stage.put(&view, 0.0, 0.0);

        let arrow = |d: &str, name: &str| {
            let b = button(&icon(d, FG, 18), name, "apps-arrow");
            stage.put(&b, 0.0, 0.0);
            b
        };
        let prev = arrow("M15 5l-7 7 7 7", "Vorige pagina");
        let next = arrow("M9 5l7 7-7 7", "Volgende pagina");

        let dots_row = hbox(0, "");
        let dots = hbox(4, "");
        dots.set_halign(Align::Center);
        dots.set_hexpand(true);
        dots_row.append(&dots);
        stage.put(&dots_row, 0.0, 0.0);

        let empty = label("", "apps-empty");
        empty.set_xalign(0.5);
        stage.put(&empty, 0.0, 0.0);

        let apps = Rc::new(Apps {
            win,
            root,
            scrim,
            stage,
            search,
            entry,
            view,
            grid,
            prev,
            next,
            dots_row,
            dots,
            empty,
            icons: RefCell::default(),
            all: RefCell::default(),
            cache: RefCell::default(),
            phase: Cell::new(Phase::Off),
            start: Cell::new(0),
            page: Cell::new(0),
            page_from: Cell::new(0.0),
            page_start: Cell::new(0),
            offset: Cell::new(0.0),
            launching: Cell::new(None),
            geo: Cell::new(None),
            ticking: Cell::new(false),
            tile: RefCell::default(),
        });
        apps.wire();
        apps
    }

    fn wire(self: &Rc<Self>) {
        let a = self.clone();
        self.entry.connect_changed(move |e| a.filter(&e.text()));
        let a = self.clone();
        self.entry.connect_activate(move |_| {
            if !a.icons.borrow().is_empty() {
                a.launch(0);
            }
        });
        let a = self.clone();
        self.prev.connect_clicked(move |_| a.go(a.page.get().saturating_sub(1)));
        let a = self.clone();
        self.next.connect_clicked(move |_| a.go(a.page.get() + 1));

        let keys = gtk::EventControllerKey::new();
        let a = self.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            use gtk::gdk::Key;
            match key {
                Key::Escape => a.close(),
                Key::Page_Down => a.go(a.page.get() + 1),
                Key::Page_Up => a.go(a.page.get().saturating_sub(1)),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.win.add_controller(keys);

        // Wheel and touchpad turn pages, one per gesture step.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES | gtk::EventControllerScrollFlags::DISCRETE);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = self.clone();
        scroll.connect_scroll(move |_, dx, dy| {
            let d = if dx.abs() > dy.abs() { dx } else { dy };
            if d > 0.0 {
                a.go(a.page.get() + 1);
            } else if d < 0.0 {
                a.go(a.page.get().saturating_sub(1));
            }
            glib::Propagation::Stop
        });
        self.root.add_controller(scroll);

        // A click on the dimmed backdrop (not an app, arrow, dot or the search field) closes.
        let click = gtk::GestureClick::new();
        let a = self.clone();
        click.connect_released(move |_, _, x, y| {
            let Some(w) = a.root.pick(x, y, gtk::PickFlags::DEFAULT) else { return };
            let inside = |p: &gtk::Widget| w == *p || w.is_ancestor(p);
            if w.ancestor(gtk::Button::static_type()).is_none() && !inside(a.search.upcast_ref()) {
                a.close();
            }
        });
        self.root.add_controller(click);
    }

    /// The dock's Apps tile: where the grid grows from and shrinks back into.
    pub fn set_origin(&self, tile: &impl IsA<gtk::Widget>, dock: &gtk::ApplicationWindow) {
        *self.tile.borrow_mut() = Some((tile.clone().upcast(), dock.clone()));
    }

    pub fn window(&self) -> &gtk::ApplicationWindow {
        &self.win
    }

    pub fn toggle(self: &Rc<Self>) {
        match self.phase.get() {
            Phase::Open => self.close(),
            Phase::Off => self.open(),
            Phase::Leave => {}
        }
    }

    fn open(self: &Rc<Self>) {
        let mut all: Vec<gio::AppInfo> = gio::AppInfo::all().into_iter().filter(|a| a.should_show()).collect();
        all.sort_by_key(|a| a.display_name().to_lowercase());
        *self.all.borrow_mut() = all;
        self.launching.set(None);
        self.geo.set(None);
        self.entry.set_text("");
        self.filter("");
        self.phase.set(Phase::Open);
        self.start.set(glib::monotonic_time());
        self.scrim.set_opacity(0.0);
        self.stage.set_opacity(0.0); // nothing shows before the first frame places it
        self.win.set_keyboard_mode(KeyboardMode::Exclusive);
        self.win.present();
        self.entry.grab_focus();
        self.kick();
    }

    fn close(self: &Rc<Self>) {
        if self.phase.get() == Phase::Open {
            // Letting go of the keyboard tells Den it is closing, so the desktop zooms back right away.
            self.win.set_keyboard_mode(KeyboardMode::None);
            self.phase.set(Phase::Leave);
            self.start.set(glib::monotonic_time());
            self.kick();
        }
    }

    fn filter(self: &Rc<Self>, query: &str) {
        let q = query.trim().to_lowercase();
        while let Some(c) = self.grid.first_child() {
            self.grid.remove(&c);
        }
        let mut icons = self.icons.borrow_mut();
        icons.clear();
        let mut cache = self.cache.borrow_mut();
        for info in self.all.borrow().iter().filter(|a| a.display_name().to_lowercase().contains(&q)) {
            let key = info.id().map_or_else(|| info.display_name().to_string(), |id| id.to_string());
            let b = cache
                .entry(key)
                .or_insert_with(|| {
                    let b = app_button(info);
                    let a = Rc::downgrade(self);
                    b.connect_clicked(move |b| {
                        let Some(a) = a.upgrade() else { return };
                        let i = a.icons.borrow().iter().position(|(o, _)| o == b);
                        if let Some(i) = i {
                            a.launch(i);
                        }
                    });
                    b
                })
                .clone();
            self.grid.put(&b, 0.0, 0.0);
            icons.push((b, info.clone()));
        }
        drop(cache);
        self.empty.set_text(&format!("Geen apps gevonden voor \u{201c}{}\u{201d}", query.trim()));
        self.empty.set_visible(icons.is_empty() && !q.is_empty());
        drop(icons);
        self.page.set(0);
        self.page_from.set(0.0);
        self.offset.set(0.0);
        self.pager();
        self.kick();
    }

    fn pages(&self) -> usize {
        let per = self.geo.get().map_or(28, |g| g.per_page());
        self.icons.borrow().len().div_ceil(per).max(1)
    }

    /// Arrows and dots for the current page count.
    fn pager(self: &Rc<Self>) {
        let (pages, page) = (self.pages(), self.page.get());
        while let Some(c) = self.dots.first_child() {
            self.dots.remove(&c);
        }
        for p in 0..pages {
            let dot = gtk::Box::builder().css_classes(if p == page { ["apps-dot", "on"] } else { ["apps-dot", "off"] }).valign(Align::Center).build();
            let b = button(&dot, &format!("Pagina {}", p + 1), "apps-dot-btn");
            let a = self.clone();
            b.connect_clicked(move |_| a.go(p));
            self.dots.append(&b);
        }
        self.dots.update_property(&[gtk::accessible::Property::Label(&format!("Pagina {} van {pages}", page + 1))]);
        self.dots_row.set_visible(pages > 1);
        self.prev.set_visible(pages > 1 && page > 0);
        self.next.set_visible(pages > 1 && page + 1 < pages);
    }

    fn go(self: &Rc<Self>, page: usize) {
        let page = page.min(self.pages() - 1);
        if page != self.page.get() && self.phase.get() == Phase::Open {
            self.page_from.set(self.offset.get());
            self.page_start.set(glib::monotonic_time());
            self.page.set(page);
            self.pager();
            self.kick();
        }
    }

    /// Starts the app, lets its icon swell, then closes towards it.
    fn launch(self: &Rc<Self>, i: usize) {
        if self.phase.get() != Phase::Open {
            return;
        }
        let Some(info) = self.icons.borrow().get(i).map(|(_, a)| a.clone()) else { return };
        let ctx = gtk::gdk::Display::default().map(|d| d.app_launch_context());
        if let Err(e) = info.launch(&[], ctx.as_ref()) {
            eprintln!("den-shell: could not start {}: {e}", info.display_name());
        }
        self.launching.set(Some(i));
        self.kick();
        let a = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(90), move || a.close());
    }

    /// Runs `frame` every frame until nothing moves.
    fn kick(self: &Rc<Self>) {
        if self.ticking.replace(true) {
            return;
        }
        let a = self.clone();
        self.win.add_tick_callback(move |_, clock| {
            if a.frame(clock.frame_time()) {
                glib::ControlFlow::Continue
            } else {
                a.ticking.set(false);
                glib::ControlFlow::Break
            }
        });
    }

    fn geo(&self) -> Option<Geo> {
        let (w, h) = (self.win.width() as f64, self.win.height() as f64);
        if w < 1.0 || h < 1.0 {
            return None;
        }
        if let Some(g) = self.geo.get().filter(|g| g.w == w && g.h == h) {
            return Some(g);
        }
        let cols = ((w - 400.0) / CELL_W).floor().clamp(3.0, 7.0) as usize;
        let rows = ((h - GRID_TOP - 150.0) / ROW_H).floor().clamp(1.0, 4.0) as usize;
        let grid_x = (w - cols as f64 * CELL_W) / 2.0;
        // The dock is centred on the bottom edge, 10 px up (see `dock`).
        let origin = self
            .tile
            .borrow()
            .as_ref()
            .and_then(|(tile, dock)| {
                let b = tile.compute_bounds(dock)?;
                let x = (w - dock.width() as f64) / 2.0 + (b.x() + b.width() / 2.0) as f64;
                let y = h - 10.0 - dock.height() as f64 + (b.y() + b.height() / 2.0) as f64;
                Some((x, y))
            })
            .unwrap_or((w / 2.0, h - 40.0));
        let g = Geo { w, h, cols, rows, grid_x, origin };
        self.geo.set(Some(g));
        self.view.set_size_request(g.grid_w() as i32, g.grid_h() as i32);
        self.dots_row.set_size_request(w as i32, 22);
        self.empty.set_size_request(w as i32, -1);
        for (b, _) in self.icons.borrow().iter() {
            b.set_size_request(CELL_W as i32, ROW_H as i32);
        }
        Some(g)
    }

    /// Places everything for time `now`; false once nothing is moving.
    fn frame(self: &Rc<Self>, now: i64) -> bool {
        let phase = self.phase.get();
        if phase == Phase::Off {
            return false;
        }
        let before = self.geo.get().map(|g| g.per_page());
        let Some(g) = self.geo() else { return true };
        if before != Some(g.per_page()) {
            self.pager(); // page count depends on how many fit
        }
        let reduce = REDUCE.get();
        let t = ms(now, self.start.get());
        let open = phase == Phase::Open;
        let fade = EASE.at(t / REDUCE_MS);
        let launching = self.launching.get();

        // Backdrop, which also fades everything on it. Each piece gets the product as its own opacity:
        // fading one parent instead made GTK render the whole 4K window offscreen every frame.
        let scrim = match (open, reduce) {
            (true, true) => fade,
            (true, false) => OUT.at(t / 260.0),
            (false, true) => 1.0 - fade,
            (false, false) => 1.0 - IN.at(t / 220.0),
        };
        self.scrim.set_opacity(scrim);
        self.stage.set_opacity(1.0);
        for w in [self.prev.upcast_ref::<gtk::Widget>(), self.next.upcast_ref(), self.dots_row.upcast_ref(), self.empty.upcast_ref()] {
            w.set_opacity(scrim);
        }

        // Search field: drops in 12 px and fades.
        let shown = if reduce { fade } else { OUT.at(t / 200.0) };
        self.search.set_opacity(scrim * if open { shown } else { 1.0 - shown });
        let drop = if reduce { 0.0 } else if open { -12.0 * (1.0 - OUT.at(t / 260.0)) } else { -12.0 * OUT.at(t / 260.0) };
        self.stage.move_(&self.search, (g.w - SEARCH_W) / 2.0, SEARCH_TOP + drop);

        // The whole grid grows from (and shrinks into) the Apps tile; launching zooms past instead.
        let scale = match (open, reduce, launching.is_some()) {
            (_, true, _) => 1.0,
            (true, false, _) => lerp(0.12, 1.0, SPRING.at(t / 380.0)),
            (false, false, true) => lerp(1.0, 1.04, IN.at(t / 240.0)),
            (false, false, false) => lerp(1.0, 0.12, IN.at(t / 240.0)),
        };
        let (ox, oy) = g.origin;
        let grid = gsk::Transform::new()
            .translate(&graphene::Point::new(ox as f32, oy as f32))
            .scale(scale as f32, scale as f32)
            .translate(&graphene::Point::new((g.grid_x - ox) as f32, (GRID_TOP - oy) as f32));
        self.stage.set_child_transform(&self.view, Some(&grid));

        // Pages slide sideways.
        let slide = ms(now, self.page_start.get());
        let e = if reduce { 1.0 } else { OUT.at(slide / 320.0) };
        let offset = lerp(self.page_from.get(), self.page.get() as f64, e);
        self.offset.set(offset);

        let per = g.per_page();
        let (cx, cy) = (CELL_W / 2.0, 60.0);
        for (i, (b, _)) in self.icons.borrow().iter().enumerate() {
            let rel = (i / per) as f64 - offset;
            if rel.abs() >= 1.0 {
                b.set_visible(false);
                continue;
            }
            b.set_visible(true);
            let (col, row) = ((i % per) % g.cols, (i % per) / g.cols);
            let (x, y) = (rel * g.grid_w() + col as f64 * CELL_W, row as f64 * ROW_H);
            // Icons nearer the Apps tile arrive first.
            let ring = ((g.grid_x + x + cx - ox).hypot(GRID_TOP + y + cy - oy) / 150.0).round();
            let delay = ring * 18.0;
            let mine = launching == Some(i);
            let (s, alpha) = match (open, reduce) {
                (true, true) => (1.0, fade),
                (true, false) => (if mine { 1.12 } else { lerp(0.6, 1.0, SPRING.at((t - delay) / 300.0)) }, OUT.at((t - delay) / 200.0)),
                (false, true) => (1.0, 1.0 - fade),
                (false, false) => (if mine { lerp(1.12, 1.25, IN.at(t / 220.0)) } else { 1.0 }, 1.0 - IN.at(t / 180.0)),
            };
            b.set_opacity(scrim * alpha.clamp(0.0, 1.0));
            // The name joins once the icon and grid stop scaling: text at a new scale each frame is
            // drawn anew every frame, which cost the 4K iGPU half its frames.
            let words = match (open, reduce) {
                (_, true) => 1.0,
                (true, false) => OUT.at((t - (delay + 300.0).max(380.0)) / 120.0),
                (false, false) => 0.0,
            };
            if let Some(name) = b.child().and_then(|c| c.last_child()) {
                name.set_opacity(words);
            }
            let tf = gsk::Transform::new()
                .translate(&graphene::Point::new((x + cx) as f32, (y + cy) as f32))
                .scale(s as f32, s as f32)
                .translate(&graphene::Point::new(-cx as f32, -cy as f32));
            self.grid.set_child_transform(b, Some(&tf));
        }

        let mid = GRID_TOP + g.grid_h() / 2.0 - 22.0;
        self.stage.move_(&self.prev, g.grid_x - 104.0, mid);
        self.stage.move_(&self.next, g.grid_x + g.grid_w() + 60.0, mid);
        self.stage.move_(&self.dots_row, 0.0, GRID_TOP + g.grid_h() + 20.0);
        self.stage.move_(&self.empty, 0.0, GRID_TOP + 130.0);

        if !open && t >= if reduce { REDUCE_MS } else { 260.0 } {
            self.phase.set(Phase::Off);
            self.win.set_visible(false);
            return false;
        }
        let entering = open && t < if reduce { REDUCE_MS } else { 1200.0 };
        entering || !open || slide < 320.0
    }
}

/// One grid cell: the app's icon and name.
fn app_button(info: &gio::AppInfo) -> gtk::Button {
    let cell = vbox(10, "");
    cell.set_halign(Align::Center);
    let img = match info.icon() {
        Some(i) => gtk::Image::from_gicon(&i),
        None => gtk::Image::from_icon_name("application-x-executable"),
    };
    img.set_pixel_size(76);
    cell.append(&img);
    let name = label(&info.display_name(), "app-label");
    name.set_xalign(0.5);
    name.set_max_width_chars(16);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    cell.append(&name);
    let b = button(&cell, &info.display_name(), "app-icon");
    b.set_size_request(CELL_W as i32, ROW_H as i32);
    b
}

/// The dock's Apps tile, accent-coloured while the launcher is open.
pub fn dock_tile(apps: &Rc<Apps>) -> gtk::Button {
    // Nine coloured squares, as in the design's dock.
    let colours = ["#ff7a94", "#f2a25c", "#f2d35c", "#6fd69a", super::ACCENT, "#68b0f0", "#7d8ff0", "#c493d8", "#a3aba8"];
    let squares: String = colours
        .iter()
        .enumerate()
        .map(|(i, c)| format!(r#"<rect x="{}" y="{}" width="8" height="8" rx="2.5" fill="{c}"/>"#, i % 3 * 11, i / 3 * 11))
        .collect();
    let b = button(&super::svg(&format!(r#"<g transform="scale(0.8)">{squares}</g>"#), FG, 30), "Apps", "tile");
    b.add_css_class("tile-apps");
    b.set_tooltip_text(Some("Apps"));
    let a = apps.clone();
    b.connect_clicked(move |_| a.toggle());
    let tile = b.clone();
    apps.window().connect_visible_notify(move |w| {
        let open = w.is_visible();
        if open { tile.add_css_class("on") } else { tile.remove_css_class("on") }
        tile.update_state(&[gtk::accessible::State::Pressed(if open { gtk::AccessibleTristate::True } else { gtk::AccessibleTristate::False })]);
    });
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_and_end_where_css_does() {
        for c in [SPRING, OUT, IN, EASE] {
            assert!(c.at(0.0).abs() < 1e-6 && (c.at(1.0) - 1.0).abs() < 1e-6);
        }
        // The spring overshoots before settling, which gives the grid its bounce.
        assert!((0..100).any(|i| SPRING.at(i as f64 / 100.0) > 1.0));
        assert!(OUT.at(-5.0).abs() < 1e-6, "clamps before the start");
    }
}
