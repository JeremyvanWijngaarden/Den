//! Den's screenshot tool (Print): the screen dims, drag over an area or click for the whole
//! screen, Esc cancels. Den itself takes the picture, without this overlay, then saves and copies it.

use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::{label, layer_window, DenCommand, Hub};

thread_local! {
    static OPEN: RefCell<Option<gtk::ApplicationWindow>> = const { RefCell::new(None) };
}

/// x, y, w, h of the drag from `a` to `b`; None for a click (a drag of a few pixels at most).
fn area(a: (f64, f64), b: (f64, f64)) -> Option<[i32; 4]> {
    let (x0, y0) = (a.0.min(b.0).round() as i32, a.1.min(b.1).round() as i32);
    let (x1, y1) = (a.0.max(b.0).round() as i32, a.1.max(b.1).round() as i32);
    (x1 - x0 > 4 || y1 - y0 > 4).then_some([x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)])
}

pub fn pick(app: &gtk::Application, hub: &Rc<Hub>) {
    if OPEN.with_borrow(|o| o.is_some()) {
        return;
    }
    let win = layer_window(app, "den-shot", Layer::Overlay, &[Edge::Top, Edge::Bottom, Edge::Left, Edge::Right]);
    win.set_exclusive_zone(-1);
    win.set_keyboard_mode(KeyboardMode::Exclusive);

    let drag: Rc<Cell<Option<((f64, f64), (f64, f64))>>> = Rc::default();
    let canvas = gtk::DrawingArea::new();
    canvas.set_cursor_from_name(Some("crosshair"));
    let d = drag.clone();
    canvas.set_draw_func(move |_, cr, w, h| {
        // The dimmed screen with the chosen area cut out, an accent edge and its size.
        cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
        cr.rectangle(0.0, 0.0, w as f64, h as f64);
        let picked = d.get().and_then(|(a, b)| area(a, b));
        if let Some([x, y, w, h]) = picked {
            cr.rectangle(x as f64, y as f64, w as f64, h as f64);
        }
        cr.set_source_rgba(0.03, 0.07, 0.06, 0.45);
        let _ = cr.fill();
        if let Some([x, y, w, h]) = picked {
            cr.set_source_rgb(0x6f as f64 / 255.0, 0xbf as f64 / 255.0, 0x9a as f64 / 255.0);
            cr.set_line_width(2.0);
            cr.rectangle(x as f64 - 1.0, y as f64 - 1.0, w as f64 + 2.0, h as f64 + 2.0);
            let _ = cr.stroke();
            cr.select_font_face(&super::conf::with(super::conf::font), gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Bold);
            cr.set_font_size(12.0);
            cr.set_source_rgb(0xec as f64 / 255.0, 0xef as f64 / 255.0, 0xed as f64 / 255.0);
            cr.move_to(x as f64, if y > 24 { y as f64 - 8.0 } else { (y + h) as f64 + 18.0 });
            let _ = cr.show_text(&format!("{w} \u{d7} {h}"));
        }
    });

    let hint = label("Sleep om een gebied te kiezen \u{b7} Klik voor het hele scherm \u{b7} Esc annuleert", "shot-hint");
    hint.set_halign(gtk::Align::Center);
    hint.set_valign(gtk::Align::Start);
    hint.set_can_target(false);
    let stage = gtk::Overlay::builder().child(&canvas).build();
    stage.add_overlay(&hint);
    win.set_child(Some(&stage));

    let close = {
        let win = win.clone();
        move || {
            win.close();
            OPEN.set(None);
        }
    };

    let gesture = gtk::GestureDrag::new();
    let (d, c) = (drag.clone(), canvas.clone());
    gesture.connect_drag_begin(move |_, x, y| {
        d.set(Some(((x, y), (x, y))));
        c.queue_draw();
    });
    let (d, c, h) = (drag.clone(), canvas.clone(), hint.clone());
    gesture.connect_drag_update(move |_, dx, dy| {
        if let Some((a, _)) = d.get() {
            d.set(Some((a, (a.0 + dx, a.1 + dy))));
            h.set_visible(false);
            c.queue_draw();
        }
    });
    let (d, hub, done) = (drag, hub.clone(), close.clone());
    gesture.connect_drag_end(move |_, _, _| {
        let picked = d.get().and_then(|(a, b)| area(a, b));
        // Den leaves this overlay out of the picture, so it can close after.
        hub.send(DenCommand::Screenshot(picked));
        done();
    });
    canvas.add_controller(gesture);

    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            close();
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
    win.add_controller(keys);

    OPEN.set(Some(win.clone()));
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_is_the_whole_screen_and_a_drag_any_way_is_an_area() {
        assert_eq!(area((100.0, 100.0), (102.0, 101.0)), None);
        assert_eq!(area((100.0, 100.0), (300.0, 150.0)), Some([100, 100, 200, 50]));
        assert_eq!(area((300.0, 150.0), (100.0, 100.0)), Some([100, 100, 200, 50]));
        assert_eq!(area((10.0, 10.0), (10.0, 90.0)), Some([10, 10, 1, 80]));
    }
}
