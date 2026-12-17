//! The volume / brightness OSD from the design: icon, name and 16 segments, bottom centre.
//! Media keys reach it as `den-shell --osd <what>` from the compositor.

use gtk::prelude::*;
use gtk::glib;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};

use super::{conf, hbox, icon, label, layer_window, output, panel_in, parse_brightnessctl, parse_wpctl, play, FG, SPEAKER, SUN};

const MUTED: &str = "M4 9.5h3.5L12 5.5v13l-4.5-4H4zM16 9.5l5 5M21 9.5l-5 5";
const KEYBOARD: &str = "M3 10h18v10H3zM7 14h.01M11 14h.01M15 14h.01M7 17h10M12 3v3M6.5 4.5l1.5 2M17.5 4.5l-1.5 2";
const SEGMENTS: usize = 16;
const SHOW_MS: u64 = 1500;
pub const VOLUME_GET: &str = "wpctl get-volume @DEFAULT_AUDIO_SINK@";
pub const BRIGHTNESS_GET: &str = "brightnessctl -m";
const KBD: &str = "brightnessctl -d '*::kbd_backlight'";

struct Osd {
    win: gtk::ApplicationWindow,
    panel: gtk::Box,
    shown: Cell<u32>,
}

thread_local! {
    static OSD: RefCell<Option<Osd>> = const { RefCell::new(None) };
}

/// Changes the level for `what` and shows the result. Unknown `what`, or a missing tool or device, shows nothing.
pub fn key(app: &gtk::Application, what: &str) {
    let step = |set: &str, get: &str| {
        output(set);
        output(get)
    };
    let (name, d, level) = match what {
        "volume-up" | "volume-down" | "volume-mute" => {
            let set = match what {
                // Turning it up also unmutes, as on other desktops.
                "volume-up" => "wpctl set-mute @DEFAULT_AUDIO_SINK@ 0 && wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+",
                "volume-down" => "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-",
                _ => "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle",
            };
            let Some(out) = step(set, VOLUME_GET) else { return };
            // The click lets you hear the new level; muting stays silent.
            if what != "volume-mute" && conf::with(|s| s.bool("sound.feedback", true)) {
                play("audio-volume-change");
            }
            let level = if out.contains("[MUTED]") { Some(0.0) } else { parse_wpctl(&out) };
            ("Volume", if level == Some(0.0) { MUTED } else { SPEAKER }, level)
        }
        // A floor of 1% so brightness down never blanks the screen.
        "brightness-up" => ("Helderheid", SUN, step("brightnessctl -q set 5%+", BRIGHTNESS_GET).and_then(|s| parse_brightnessctl(&s))),
        "brightness-down" => ("Helderheid", SUN, step("brightnessctl -q --min-value=1% set 5%-", BRIGHTNESS_GET).and_then(|s| parse_brightnessctl(&s))),
        "keyboard-up" | "keyboard-down" => {
            let set = format!("{KBD} -q set {}", if what == "keyboard-up" { "34%+" } else { "34%-" });
            ("Toetsenbord", KEYBOARD, step(&set, &format!("{KBD} -m")).and_then(|s| parse_brightnessctl(&s)))
        }
        _ => return,
    };
    if let Some(level) = level {
        show(app, name, d, level);
    }
}

fn show(app: &gtk::Application, name: &str, d: &str, level: f64) {
    OSD.with(|osd| {
        let mut osd = osd.borrow_mut();
        let osd = osd.get_or_insert_with(|| build(app));
        while let Some(c) = osd.panel.first_child() {
            osd.panel.remove(&c);
        }
        osd.panel.append(&icon(d, FG, 64));
        osd.panel.append(&label(name, "osd-name"));
        let segs = hbox(3, "");
        segs.set_homogeneous(true);
        let on = (level.clamp(0.0, 100.0) / 100.0 * SEGMENTS as f64).round() as usize;
        for i in 0..SEGMENTS {
            segs.append(&gtk::Box::builder().css_classes(if i < on { ["osd-seg", "on"] } else { ["osd-seg", "off"] }).hexpand(true).build());
        }
        osd.panel.append(&segs);
        osd.panel.update_property(&[gtk::accessible::Property::Label(&format!("{name} {level:.0}%"))]);
        osd.win.present();

        let shown = osd.shown.get() + 1;
        osd.shown.set(shown);
        let win = osd.win.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(SHOW_MS), move || {
            OSD.with(|o| {
                if o.borrow().as_ref().is_some_and(|o| o.shown.get() == shown) {
                    win.set_visible(false);
                }
            });
        });
    });
}

fn build(app: &gtk::Application) -> Osd {
    let win = layer_window(app, "den-osd", Layer::Overlay, &[Edge::Bottom]);
    win.set_margin(Edge::Bottom, 140);
    win.set_keyboard_mode(KeyboardMode::None);
    // Never in the way of the pointer.
    win.connect_realize(|w| {
        if let Some(surface) = w.surface() {
            surface.connect_layout(|s, _, _| s.set_input_region(Some(&gtk::cairo::Region::create())));
        }
    });
    let panel = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["osd"])
        .accessible_role(gtk::AccessibleRole::Status)
        .build();
    panel.set_size_request(200, 200);
    panel_in(&panel);
    win.set_child(Some(&panel));
    Osd { win, panel, shown: Cell::new(0) }
}
