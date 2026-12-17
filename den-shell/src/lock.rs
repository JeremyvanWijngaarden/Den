//! Lock screen (`den-shell --lock`), after the design's "Vergrendelscherm". den-compositor starts
//! it on a private connection when the session locks; it unlocks once PAM accepts the password.

use gtk::prelude::*;
use gtk::{gio, glib, Align};
use gtk4_session_lock::Instance;
use pam_client2::{conv_mock::Conversation, Context, Flag};
use std::cell::RefCell;
use std::rc::Rc;

use crate::{button, conf, hbox, icon, label, media, notify, run, tick, vbox, wallpaper, DARK, FG, WIFI};

const KEYBOARD: &str = "M3 6h18v12H3zM7 10h.01M11 10h.01M15 10h.01M7 14h10";
const ARROW: &str = "M5 12h14M13 6l6 6-6 6";
const POWER: [(&str, &str, &str); 3] = [
    ("Slaapstand", "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z", "systemctl suspend"),
    ("Herstarten", "M4 12a8 8 0 1 0 2.5-5.8M4 4v4h4", "systemctl reboot"),
    ("Uitschakelen", "M12 3v9M6.3 6.3a8 8 0 1 0 11.4 0", "systemctl poweroff"),
];
const DAYS: [&str; 7] = ["maandag", "dinsdag", "woensdag", "donderdag", "vrijdag", "zaterdag", "zondag"];
const MONTHS: [&str; 12] =
    ["januari", "februari", "maart", "april", "mei", "juni", "juli", "augustus", "september", "oktober", "november", "december"];
/// PAM service used to check the password: Den's own (dist/den-lock.pam) once installed, else `login`.
fn pam_service() -> &'static str {
    if std::path::Path::new("/etc/pam.d/den-lock").exists() { "den-lock" } else { "login" }
}

pub fn run_lock() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id("dev.den.Lock").flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_activate(|app| {
        crate::load_css();
        // Windows come per monitor from the lock, so keep the app alive without one.
        std::mem::forget(app.hold());
        let lock = Instance::new();
        let a = app.clone();
        let paint: Option<Rc<dyn Fn() -> gtk::Widget>> = conf::with(|s| {
            s.bool("wallpaper.lock", true).then(|| Rc::new(wallpaper::painter(&conf::wallpaper(s, conf::local_secs()))) as Rc<dyn Fn() -> gtk::Widget>)
        });
        lock.connect_monitor(move |lock, monitor| {
            let win = window(&a, lock, paint.as_deref());
            lock.assign_window_to_monitor(&win, monitor);
            win.present();
        });
        // Refused (another locker) or unlocked: nothing left to do.
        let a = app.clone();
        lock.connect_failed(move |_| a.quit());
        let a = app.clone();
        let reader: Rc<RefCell<Option<gio::Subprocess>>> = Rc::default();
        let r = reader.clone();
        lock.connect_unlocked(move |_| {
            if let Some(p) = r.borrow().as_ref() {
                p.force_exit(); // or it keeps the sensor claimed
            }
            a.quit();
        });
        lock.lock();
        if conf::with(|s| s.bool("lock.fingerprint", false)) {
            fingerprint(&lock, reader);
        }
    });
    app.run_with_args::<&str>(&[])
}

/// True when PAM accepts `password` for `user`. Blocking.
fn authenticate(user: &str, password: &str) -> bool {
    let conversation = Conversation::with_credentials(user, password);
    let Ok(mut context) = Context::new(pam_service(), Some(user), conversation) else { return false };
    // Only the password, as swaylock and hyprlock do: an account check that a PAM file leaves out
    // falls to /etc/pam.d/other, which denies everything and locked the user out of their own session.
    context.authenticate(Flag::NONE).is_ok()
}

/// Unlocks on a fingerprint match, beside the password. fprintd-verify stops after a few wrong
/// fingers, so it starts again a few times; with no sensor it fails at once and that is it.
fn fingerprint(lock: &Instance, reader: Rc<RefCell<Option<gio::Subprocess>>>) {
    let lock = lock.clone();
    glib::spawn_future_local(async move {
        for _ in 0..5 {
            let flags = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE;
            let Ok(p) = gio::Subprocess::newv(&["fprintd-verify".as_ref()], flags) else { return };
            *reader.borrow_mut() = Some(p.clone());
            if p.wait_check_future().await.is_ok() {
                lock.unlock();
                return;
            }
        }
    });
}

/// The notifications the shell left for the lock screen, newest first, at most `max`.
fn lock_notes(text: &str, max: usize) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t');
            let (app, summary, body) = (parts.next()?, parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let line = match (summary.is_empty(), body.is_empty()) {
                (false, false) => format!("{summary} \u{2014} {body}"),
                (true, true) => "Nieuwe melding".to_owned(),
                _ => format!("{summary}{body}"),
            };
            (!app.is_empty()).then(|| (app.to_owned(), line))
        })
        .take(max)
        .collect()
}

fn long_date(now: &glib::DateTime) -> String {
    let day = DAYS[(now.day_of_week() as usize + 6) % 7];
    format!("{day} {} {}", now.day_of_month(), MONTHS[now.month() as usize - 1])
}

fn window(app: &gtk::Application, lock: &Instance, paint: Option<&dyn Fn() -> gtk::Widget>) -> gtk::ApplicationWindow {
    let (show_clock, show_media, show_notes, show_user, finger) = conf::with(|s| {
        let on = |k| s.bool(k, true);
        (on("lock.clock"), on("lock.media"), on("lock.notifications") && on("notify.lock"), on("lock.user"), s.bool("lock.fingerprint", false))
    });
    let win = gtk::ApplicationWindow::new(app);
    win.add_css_class("den");
    win.add_css_class("lock");
    let page = vbox(0, "");

    // Status, top right.
    let status = hbox(14, "lock-status");
    status.set_halign(Align::End);
    status.append(&icon(WIFI, FG, 18));
    status.append(&icon(KEYBOARD, FG, 18));
    // Den's keyboard follows xkbcommon's defaults, which read this variable.
    let layout = std::env::var("XKB_DEFAULT_LAYOUT").ok().filter(|l| !l.is_empty()).unwrap_or_else(|| "us".into());
    status.append(&label(&layout.split(',').next().unwrap_or("us").to_uppercase(), "lock-layout"));
    page.append(&status);

    // Clock.
    let clock_box = vbox(4, "lock-clock");
    clock_box.set_halign(Align::Center);
    let date = label("", "lock-date");
    let clock = label("", "lock-time");
    date.set_xalign(0.5);
    clock.set_xalign(0.5);
    clock_box.append(&date);
    clock_box.append(&clock);
    tick(move |now| {
        date.set_text(&long_date(now));
        clock.set_text(&now.format("%H:%M").map(|s| s.to_string()).unwrap_or_default());
    });
    clock_box.set_visible(show_clock);
    page.append(&clock_box);

    if show_media {
        let card = media(&win);
        card.add_css_class("lock-media");
        card.set_halign(Align::Center);
        page.append(&card);
    }

    if show_notes {
        let list = vbox(8, "lock-notes");
        list.set_halign(Align::Center);
        page.append(&list);
        let last = RefCell::new(String::new());
        tick(move |_| {
            let text = std::fs::read_to_string(notify::lock_file()).unwrap_or_default();
            if *last.borrow() == text {
                return;
            }
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            for (app, line) in lock_notes(&text, 3) {
                let card = vbox(1, "note");
                card.add_css_class("lock-note");
                card.append(&label(&app, "note-title"));
                let body = label(&line, "note-body");
                body.set_ellipsize(gtk::pango::EllipsizeMode::End);
                card.append(&body);
                list.append(&card);
            }
            *last.borrow_mut() = text;
        });
    }

    let spacer = vbox(0, "");
    spacer.set_vexpand(true);
    page.append(&spacer);

    // User and password.
    let user = glib::user_name().to_string_lossy().into_owned();
    let real = glib::real_name().to_string_lossy().into_owned();
    let name = real.split_whitespace().next().filter(|n| *n != "Unknown").map_or(user.clone(), str::to_owned);
    let form = vbox(14, "lock-form");
    form.set_halign(Align::Center);
    let avatar = label(&name.chars().next().unwrap_or('?').to_uppercase().to_string(), "lock-avatar");
    avatar.set_xalign(0.5);
    avatar.set_halign(Align::Center);
    let who = label(&name, "lock-name");
    who.set_xalign(0.5);
    avatar.set_visible(show_user);
    who.set_visible(show_user);
    form.append(&avatar);
    form.append(&who);

    let field = hbox(8, "lock-field");
    let entry = gtk::PasswordEntry::new();
    entry.set_property("placeholder-text", if finger { "Wachtwoord of vingerafdruk" } else { "Wachtwoord" });
    entry.set_hexpand(true);
    entry.add_css_class("lock-entry");
    entry.update_property(&[gtk::accessible::Property::Label("Wachtwoord")]);
    let go = button(&icon(ARROW, DARK, 16), "Ontgrendelen", "lock-go");
    field.append(&entry);
    field.append(&go);
    form.append(&field);
    let hint = label("", "lock-hint");
    hint.set_xalign(0.5);
    form.append(&hint);
    page.append(&form);

    let submit = {
        let (entry, hint, lock) = (entry.clone(), hint.clone(), lock.clone());
        move || {
            let password = entry.text().to_string();
            if password.is_empty() {
                return;
            }
            entry.set_text("");
            entry.set_sensitive(false);
            hint.set_text("Controleren…");
            let (entry, hint, lock, user) = (entry.clone(), hint.clone(), lock.clone(), user.clone());
            glib::spawn_future_local(async move {
                // shortcut: the password lives in ordinary Strings until dropped, not zeroed memory.
                let ok = gio::spawn_blocking(move || authenticate(&user, &password)).await.unwrap_or(false);
                if ok {
                    lock.unlock();
                } else {
                    hint.set_text("Onjuist wachtwoord");
                    entry.set_sensitive(true);
                    entry.grab_focus();
                }
            });
        }
    };
    let s = submit.clone();
    entry.connect_activate(move |_| s());
    go.connect_clicked(move |_| submit());

    let spacer = vbox(0, "");
    spacer.set_vexpand(true);
    page.append(&spacer);

    // Power actions.
    let power = hbox(36, "lock-power");
    power.set_halign(Align::Center);
    for (name, d, cmd) in POWER {
        let col = vbox(8, "");
        let circle = hbox(0, "lock-circle");
        let img = icon(d, FG, 20);
        img.set_hexpand(true);
        circle.append(&img);
        circle.set_halign(Align::Center);
        col.append(&circle);
        let l = label(name, "lock-power-label");
        l.set_xalign(0.5);
        col.append(&l);
        let b = button(&col, name, "lock-power-btn");
        b.connect_clicked(move |_| run(cmd));
        power.append(&b);
    }
    page.append(&power);

    match paint {
        Some(paint) => {
            let over = gtk::Overlay::new();
            over.set_child(Some(&paint()));
            over.add_overlay(&page);
            win.set_child(Some(&over));
        }
        None => win.set_child(Some(&page)),
    }
    entry.grab_focus();
    win
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_left_by_the_shell() {
        let notes = lock_notes("Mail\tAnna\tHoi\nChat\tBob\t\n\tx\ty\nA\t\t\nB\tz\t\n", 3);
        assert_eq!(notes, [("Mail".into(), "Anna \u{2014} Hoi".into()), ("Chat".into(), "Bob".into()), ("A".into(), "Nieuwe melding".into())]);
    }

    #[test]
    fn dutch_long_date() {
        let d = glib::DateTime::from_local(2026, 12, 17, 14, 32, 0.0).unwrap();
        assert_eq!(long_date(&d), "donderdag 17 december");
        let d = glib::DateTime::from_local(2026, 3, 1, 9, 0, 0.0).unwrap();
        assert_eq!(long_date(&d), "zondag 1 maart");
    }
}
