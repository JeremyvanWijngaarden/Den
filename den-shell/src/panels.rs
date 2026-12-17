//! The Launcher (Zoeken, Super+Space) and the power menu (the Den logo), as in the design.

use gtk::prelude::*;
use gtk::{gio, glib, Align};
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::Rc;

use super::{button, hbox, icon, label, layer_window, panel_in, run, vbox, DenCommand, Hub, FG, SEARCH, WHITE};

const FILE: &str = "M7 3h7l4 4v14H7zM14 3v4h4";
const GLOBE: &str = "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M3 12h18";

/// A panel in the middle of the screen that takes the keyboard and closes on Escape.
pub(crate) fn centred_panel(app: &gtk::Application, namespace: &str) -> gtk::ApplicationWindow {
    let win = layer_window(app, namespace, Layer::Overlay, &[]);
    win.set_keyboard_mode(KeyboardMode::Exclusive);
    let keys = gtk::EventControllerKey::new();
    let w = win.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.add_controller(keys);
    win
}

/// The one open panel of this kind, if any.
fn open_panel(app: &gtk::Application, namespace: &str) -> Option<gtk::Window> {
    app.windows().into_iter().find(|w| w.widget_name() == namespace)
}

// ---------- launcher ----------

/// One result: what it shows and what Enter does.
struct Hit {
    title: String,
    sub: String,
    hint: String,
    icon: gtk::Image,
    open: Box<dyn Fn()>,
}

fn tile_for(d: &str, fill: &str) -> gtk::Image {
    let img = icon(d, WHITE, 15);
    img.add_css_class("hit-tile");
    img.add_css_class(&format!("hit-{}", fill.trim_start_matches('#')));
    img
}

fn app_hit(info: gio::AppInfo) -> Hit {
    let icon = info.icon().map_or_else(|| tile_for(FILE, "#5b6461"), |g| gtk::Image::from_gicon(&g));
    icon.set_pixel_size(26);
    Hit {
        title: info.display_name().to_string(),
        sub: "App".into(),
        hint: String::new(),
        icon,
        open: Box::new(move || {
            let ctx = gtk::gdk::Display::default().map(|d| d.app_launch_context());
            if let Err(e) = info.launch(&[], ctx.as_ref()) {
                eprintln!("den-shell: could not start {}: {e}", info.display_name());
            }
        }),
    }
}

/// Grouped results for `query`: (group title, hits). Empty groups are left out.
fn search(query: &str) -> Vec<(&'static str, Vec<Hit>)> {
    let q = query.trim().to_lowercase();
    let mut apps: Vec<gio::AppInfo> = gio::AppInfo::all().into_iter().filter(|a| a.should_show()).collect();
    apps.sort_by_key(|a| a.display_name().to_lowercase());
    let rank = |a: &gio::AppInfo| {
        let name = a.display_name().to_lowercase();
        if name.starts_with(&q) { 0 } else if name.contains(&q) { 1 } else { 2 }
    };
    apps.retain(|a| rank(a) < 2);
    apps.sort_by_key(rank);
    let mut apps = apps.into_iter().map(app_hit);

    let mut groups = Vec::new();
    if q.is_empty() {
        groups.push(("Apps", apps.take(7).collect()));
        return groups;
    }
    let files: Vec<Hit> = gtk::RecentManager::default()
        .items()
        .into_iter()
        .filter(|i| i.display_name().to_lowercase().contains(&q))
        .take(2)
        .map(|i| {
            let uri = i.uri().to_string();
            let dir = gio::File::for_uri(&uri).parent().and_then(|p| p.path()).map(|p| p.display().to_string()).unwrap_or_default();
            let home = glib::home_dir().display().to_string();
            Hit {
                title: i.display_name().to_string(),
                sub: dir.replacen(&home, "~", 1),
                hint: String::new(),
                icon: tile_for(FILE, "#3d6fb0"),
                open: Box::new(move || {
                    let _ = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>);
                }),
            }
        })
        .collect();
    let best: Vec<Hit> = apps.next().into_iter().collect();
    let more: Vec<Hit> = apps.take(3).collect();
    let web_query = query.trim().to_owned();
    let web = Hit {
        title: format!("Zoeken op het web naar \u{201c}{web_query}\u{201d}"),
        sub: "Browser".into(),
        hint: String::new(),
        icon: tile_for(GLOBE, "#c25a26"),
        open: Box::new(move || {
            let q = glib::Uri::escape_string(&web_query, None, false);
            let _ = gio::AppInfo::launch_default_for_uri(&format!("https://duckduckgo.com/?q={q}"), None::<&gio::AppLaunchContext>);
        }),
    };
    for (title, hits) in [("Beste resultaat", best), ("Apps", more), ("Bestanden", files), ("Acties", vec![web])] {
        if !hits.is_empty() {
            groups.push((title, hits));
        }
    }
    groups
}

/// Opens the launcher, or brings it forward when it is already open.
pub fn launcher(app: &gtk::Application) {
    if let Some(w) = open_panel(app, "den-launcher") {
        w.present();
        return;
    }
    let win = centred_panel(app, "den-launcher");
    win.set_widget_name("den-launcher");
    let panel = vbox(0, "launcher");
    panel.set_size_request(680, 500);

    let top = hbox(12, "launcher-top");
    top.append(&icon(SEARCH, "#a2aaa6", 20));
    let entry = gtk::Text::builder().hexpand(true).css_classes(["launcher-entry"]).build();
    entry.update_property(&[gtk::accessible::Property::Label("Zoeken")]);
    top.append(&entry);
    top.append(&label("Esc", "kbd"));
    panel.append(&top);

    let list = gtk::ListBox::builder().vexpand(true).css_classes(["launcher-list"]).build();
    list.set_selection_mode(gtk::SelectionMode::Browse);
    list.update_property(&[gtk::accessible::Property::Label("Resultaten")]);
    panel.append(&gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build());

    let foot = gtk::CenterBox::new();
    foot.add_css_class("launcher-foot");
    foot.set_start_widget(Some(&label("\u{2191}\u{2193} kiezen \u{b7} \u{21b5} openen", "")));
    foot.set_end_widget(Some(&label("Super + Space", "")));
    panel.append(&foot);
    panel_in(&panel);
    win.set_child(Some(&panel));

    // Enter on the selected row (or a click) opens it and closes the launcher.
    let actions: Rc<RefCell<Vec<Box<dyn Fn()>>>> = Rc::default();
    let fill = {
        let (list, actions) = (list.clone(), actions.clone());
        move |query: &str| {
            list.remove_all();
            actions.borrow_mut().clear();
            for (group, hits) in search(query) {
                let head = gtk::ListBoxRow::builder().activatable(false).selectable(false).child(&label(group, "hit-group")).build();
                list.append(&head);
                for hit in hits {
                    let row = hbox(12, "hit");
                    row.append(&hit.icon);
                    row.append(&label(&hit.title, "hit-title"));
                    let sub = label(&hit.sub, "hit-sub");
                    sub.set_hexpand(true);
                    sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    row.append(&sub);
                    row.append(&label(&hit.hint, "hit-sub"));
                    let r = gtk::ListBoxRow::builder().child(&row).build();
                    r.set_widget_name(&actions.borrow().len().to_string());
                    list.append(&r);
                    actions.borrow_mut().push(hit.open);
                }
            }
            if let Some(first) = (0..).map_while(|i| list.row_at_index(i)).find(|r| r.is_selectable()) {
                list.select_row(Some(&first));
            }
        }
    };
    fill("");
    let f = fill.clone();
    entry.connect_changed(move |e| f(&e.text()));

    let run_row = {
        let (actions, win) = (actions.clone(), win.clone());
        move |row: &gtk::ListBoxRow| {
            if let Ok(i) = row.widget_name().parse::<usize>() {
                if let Some(open) = actions.borrow().get(i) {
                    open();
                }
                win.close();
            }
        }
    };
    let r = run_row.clone();
    list.connect_row_activated(move |_, row| r(row));
    let l = list.clone();
    entry.connect_activate(move |_| {
        if let Some(row) = l.selected_row() {
            run_row(&row);
        }
    });
    // Up/Down move the selection while typing.
    let keys = gtk::EventControllerKey::new();
    let l = list.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        let step: i32 = match key {
            gtk::gdk::Key::Down => 1,
            gtk::gdk::Key::Up => -1,
            _ => return glib::Propagation::Proceed,
        };
        let mut i = l.selected_row().map_or(-1, |r| r.index()) + step;
        while let Some(row) = l.row_at_index(i) {
            if row.is_selectable() {
                l.select_row(Some(&row));
                row.grab_focus();
                break;
            }
            i += step;
        }
        glib::Propagation::Stop
    });
    entry.add_controller(keys);

    win.present();
    entry.grab_focus();
}

// ---------- power menu ----------

const ACTIONS: [(&str, &str); 5] = [
    ("Vergrendelen", "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3"),
    ("Afmelden", "M14 4h5v16h-5M10 8l-4 4 4 4M6 12h10"),
    ("Slaapstand", "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z"),
    ("Herstarten", "M4 12a8 8 0 1 0 2.5-5.8M4 4v4h4"),
    ("Uitschakelen", "M12 3v9M6.3 6.3a8 8 0 1 0 11.4 0"),
];

pub fn first_name() -> String {
    let user = glib::user_name().to_string_lossy().into_owned();
    let real = glib::real_name().to_string_lossy().into_owned();
    real.split_whitespace().next().filter(|n| *n != "Unknown").map_or(user, str::to_owned)
}

/// The logout / power dialog. It warns about unsaved work, so one click (or Enter) acts.
pub fn power_menu(app: &gtk::Application, hub: &Rc<Hub>) {
    if let Some(w) = open_panel(app, "den-power") {
        w.present();
        return;
    }
    let win = centred_panel(app, "den-power");
    win.set_widget_name("den-power");
    let panel = vbox(22, "power");

    let name = first_name();
    let head = hbox(12, "");
    let avatar = label(&name.chars().next().unwrap_or('?').to_uppercase().to_string(), "power-avatar");
    avatar.set_xalign(0.5);
    avatar.set_valign(Align::Center);
    head.append(&avatar);
    let text = vbox(0, "");
    text.append(&label(&format!("Wat wil je doen, {name}?"), "power-title"));
    text.append(&label("Niet-opgeslagen werk in open apps kan verloren gaan.", "power-sub"));
    head.append(&text);
    panel.append(&head);

    let row = gtk::Box::builder().spacing(12).homogeneous(true).build();
    let mut last = None;
    for (name, d) in ACTIONS {
        let inner = vbox(10, "");
        let circle = hbox(0, "power-circle");
        circle.set_halign(Align::Center);
        let img = icon(d, FG, 22);
        img.set_hexpand(true);
        circle.append(&img);
        inner.append(&circle);
        let l = label(name, "power-label");
        l.set_xalign(0.5);
        inner.append(&l);
        let b = button(&inner, name, "power-btn");
        let (h, w) = (hub.clone(), win.clone());
        b.connect_clicked(move |_| {
            w.close();
            match name {
                "Vergrendelen" => { h.send(DenCommand::Lock); }
                "Afmelden" => { h.send(DenCommand::Quit); }
                "Slaapstand" => run("systemctl suspend"),
                "Herstarten" => run("systemctl reboot"),
                _ => run("systemctl poweroff"),
            }
        });
        row.append(&b);
        last = Some(b);
    }
    panel.append(&row);

    let foot = gtk::CenterBox::new();
    foot.add_css_class("power-foot");
    foot.set_start_widget(Some(&label("Pijltjes om te kiezen \u{b7} \u{21b5} bevestigen", "")));
    foot.set_end_widget(Some(&label("Esc om te annuleren", "")));
    panel.append(&foot);
    panel_in(&panel);
    win.set_child(Some(&panel));
    win.present();
    // As in the design, Uitschakelen starts selected.
    if let Some(b) = last {
        b.grab_focus();
    }
}
