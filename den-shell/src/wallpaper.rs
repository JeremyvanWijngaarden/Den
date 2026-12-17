//! The desktop background: a Background-layer surface per monitor showing `wallpaper`, either one
//! of Den's built-in ones (two soft glows over a base colour, see `css` in main.rs) or an image.

use gtk::prelude::*;
use gtk::{gdk, gio};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::Rc;

use crate::{conf, layer_window};

/// (name, base colour, lower-left glow, upper-right glow).
pub const BUILT_IN: [(&str, &str, &str, &str); 5] = [
    ("den", "#0d211d", "#1f5a48", "#2d6e58"),
    ("duin", "#2a2118", "#b8925a", "#6e5a3c"),
    ("fjord", "#0f1a2a", "#2f5f8f", "#6f9fc9"),
    ("heide", "#1f1626", "#6e4a86", "#c493d8"),
    ("mist", "#d9dfdc", "#ffffff", "#a7b8b0"),
];

/// Makes the backdrop for wallpaper `name`, once per monitor; an image is read only once.
/// An image that can't be read shows Den's own.
pub fn painter(name: &str) -> impl Fn() -> gtk::Widget + use<> {
    let texture = name.starts_with('/').then(|| gdk::Texture::from_filename(name).map_err(|e| eprintln!("den-shell: wallpaper {name}: {e}")).ok()).flatten();
    let class = format!("wp-{}", if BUILT_IN.iter().any(|w| w.0 == name) { name } else { "den" });
    move || match &texture {
        Some(t) => {
            let p = gtk::Picture::for_paintable(t);
            p.set_content_fit(gtk::ContentFit::Cover);
            p.upcast()
        }
        None => {
            let b = gtk::Box::builder().css_classes([class.as_str()]).hexpand(true).vexpand(true).build();
            b.upcast()
        }
    }
}

pub fn start(app: &gtk::Application) {
    let Some(display) = gdk::Display::default() else { return };
    let monitors = display.monitors();
    let windows: Rc<RefCell<Vec<gtk::ApplicationWindow>>> = Rc::default();
    let shown = Rc::new(RefCell::new(String::new()));
    let build = {
        let (app, windows, shown) = (app.clone(), windows.clone(), shown.clone());
        move |monitors: &gio::ListModel| {
            for w in windows.borrow_mut().drain(..) {
                w.destroy();
            }
            let paint = painter(&shown.borrow());
            for m in monitors.iter::<gdk::Monitor>().flatten() {
                let win = layer_window(&app, "den-wallpaper", Layer::Background, &[Edge::Top, Edge::Bottom, Edge::Left, Edge::Right]);
                win.set_monitor(Some(&m));
                win.set_exclusive_zone(-1); // under the bar too
                win.set_keyboard_mode(KeyboardMode::None);
                win.set_child(Some(&paint()));
                win.present();
                windows.borrow_mut().push(win);
            }
        }
    };
    let b = build.clone();
    monitors.connect_items_changed(move |m, _, _, _| b(m));
    conf::watch_timed(move |s| {
        let name = conf::wallpaper(s, conf::local_secs());
        if *shown.borrow() != name {
            *shown.borrow_mut() = name;
            build(&monitors);
        }
    });
}
