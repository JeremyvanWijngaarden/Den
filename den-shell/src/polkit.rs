//! Polkit authentication agent: when an app needs admin rights (a disk to mount, pkexec, a printer
//! to add), polkitd asks Den, and Den asks for the password in a panel like the power menu.
//! PAM runs in polkit's own helper through libpolkit-agent-1; the password goes from the entry to
//! that helper and nowhere else (never logged).

use gtk::glib::{self, translate::from_glib_full};
use gtk::prelude::*;
use gtk::{gio, Align};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, CString};
use std::rc::Rc;

use super::{button, hbox, icon, label, panel_in, vbox, FG};
use crate::panels::{centred_panel, first_name};

const IFACE: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
const PATH: &str = "/org/den/PolkitAgent";
const XML: &str = r#"<node><interface name="org.freedesktop.PolicyKit1.AuthenticationAgent">
<method name="BeginAuthentication"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="a{ss}" direction="in"/><arg type="s" direction="in"/><arg type="a(sa{sv})" direction="in"/></method>
<method name="CancelAuthentication"><arg type="s" direction="in"/></method>
</interface></node>"#;
const CANCELLED: &str = "org.freedesktop.PolicyKit1.Error.Cancelled";
const LOCK: &str = "M7 11V8a5 5 0 0 1 10 0v3M5 11h14v10H5zM12 15v2";

type GObject = glib::gobject_ffi::GObject;

#[link(name = "polkit-agent-1")]
unsafe extern "C" {
    fn polkit_agent_session_new(identity: *mut GObject, cookie: *const c_char) -> *mut GObject;
    fn polkit_agent_session_initiate(session: *mut GObject);
    fn polkit_agent_session_response(session: *mut GObject, response: *const c_char);
    fn polkit_agent_session_cancel(session: *mut GObject);
}

#[link(name = "polkit-gobject-1")]
unsafe extern "C" {
    fn polkit_unix_user_new(uid: c_int) -> *mut GObject;
}

/// One PAM conversation in polkit's helper (PolkitAgentSession).
struct Session(glib::Object);

impl Session {
    fn new(uid: u32, cookie: &str) -> Option<Self> {
        let cookie = CString::new(cookie).ok()?;
        // SAFETY: both constructors return a new reference (transfer full); the session refs the identity.
        unsafe {
            let identity: glib::Object = from_glib_full(polkit_unix_user_new(uid as c_int));
            let s = polkit_agent_session_new(identity.as_ptr(), cookie.as_ptr());
            (!s.is_null()).then(|| Session(from_glib_full(s)))
        }
    }

    fn initiate(&self) {
        unsafe { polkit_agent_session_initiate(self.0.as_ptr()) }
    }

    fn respond(&self, answer: &str) {
        if let Ok(c) = CString::new(answer) {
            unsafe { polkit_agent_session_response(self.0.as_ptr(), c.as_ptr()) }
        }
    }

    fn cancel(&self) {
        unsafe { polkit_agent_session_cancel(self.0.as_ptr()) }
    }
}

/// Serves the agent on the system bus and registers it for this login session.
pub fn start(app: &gtk::Application) {
    let Ok(session) = std::env::var("XDG_SESSION_ID") else {
        eprintln!("den-shell: no XDG_SESSION_ID, so no polkit agent");
        return;
    };
    let app = app.clone();
    gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
        let Ok(bus) = bus else { return };
        let iface = gio::DBusNodeInfo::for_xml(XML).ok().and_then(|n| n.lookup_interface(IFACE));
        let Some(iface) = iface else { return };
        let a = app.clone();
        let registered = bus
            .register_object(PATH, &iface)
            .method_call(move |_, _, _, _, method, params, call| match method {
                "BeginAuthentication" => begin(&a, &params, call),
                "CancelAuthentication" => {
                    if let Some((cookie,)) = params.get::<(String,)>() {
                        // Closing cancels it and answers the BeginAuthentication call.
                        a.windows().into_iter().filter(|w| w.widget_name() == format!("den-auth:{cookie}")).for_each(|w| w.close());
                    }
                    call.return_value(None);
                }
                _ => call.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method),
            })
            .build();
        if let Err(e) = registered {
            eprintln!("den-shell: could not serve the polkit agent: {e}");
            return;
        }
        let subject = ("unix-session".to_owned(), HashMap::from([("session-id".to_owned(), session.to_variant())]));
        let locale = std::env::var("LANG").unwrap_or_else(|_| "C".into());
        bus.call(
            Some("org.freedesktop.PolicyKit1"),
            "/org/freedesktop/PolicyKit1/Authority",
            "org.freedesktop.PolicyKit1.Authority",
            "RegisterAuthenticationAgent",
            Some(&(subject, locale, PATH).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |r| {
                // Another agent (say KDE's) already serves this session: it keeps doing so.
                if let Err(e) = r {
                    eprintln!("den-shell: polkit agent not registered: {e}");
                }
            },
        );
        std::mem::forget(bus); // the agent lives as long as the shell; polkitd drops it when we exit
    });
}

type Identities = Vec<(String, HashMap<String, glib::Variant>)>;

/// The account to authenticate as: you if polkit accepts you, else another user, root last.
fn pick(identities: &Identities, me: u32) -> Option<u32> {
    let uids: Vec<u32> = identities
        .iter()
        .filter(|(kind, _)| kind == "unix-user")
        .filter_map(|(_, d)| d.get("uid")?.get::<u32>())
        .collect();
    let find = |f: &dyn Fn(u32) -> bool| uids.iter().copied().find(|&u| f(u));
    find(&|u| u == me).or_else(|| find(&|u| u != 0)).or(uids.first().copied())
}

fn user_name(uid: u32, me: u32) -> String {
    if uid == me {
        return first_name();
    }
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    passwd
        .lines()
        .map(|l| l.split(':').collect::<Vec<_>>())
        .find(|f| f.len() > 2 && f[2] == uid.to_string())
        .map_or_else(|| uid.to_string(), |f| f[0].to_owned())
}

fn begin(app: &gtk::Application, params: &glib::Variant, call: gio::DBusMethodInvocation) {
    type Args = (String, String, String, HashMap<String, String>, String, Identities);
    let Some((_action, message, _icon, details, cookie, identities)) = params.get::<Args>() else {
        return call.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "BeginAuthentication");
    };
    use std::os::unix::fs::MetadataExt;
    let me = std::fs::metadata("/proc/self").map_or(u32::MAX, |m| m.uid());
    let Some(uid) = pick(&identities, me) else {
        return call.return_dbus_error(CANCELLED, "no unix-user to authenticate as");
    };

    let win = centred_panel(app, "den-auth");
    win.set_widget_name(&format!("den-auth:{cookie}"));
    let panel = vbox(16, "power");
    panel.add_css_class("auth");

    let head = hbox(12, "");
    let circle = hbox(0, "auth-icon");
    circle.set_valign(Align::Start);
    circle.set_hexpand(false); // or the icon's hexpand stretches the circle into a pill
    let lock = icon(LOCK, FG, 20);
    lock.set_hexpand(true);
    circle.append(&lock);
    head.append(&circle);
    let text = vbox(2, "");
    text.append(&label("Beheerdersrechten nodig", "power-title"));
    let msg = label(&message, "power-sub");
    msg.set_wrap(true);
    msg.set_max_width_chars(48);
    text.append(&msg);
    head.append(&text);
    panel.append(&head);
    // pkexec says what it will run: show it, so a request can be judged before typing a password.
    if let Some(cmd) = details.get("command_line").filter(|c| !c.is_empty()) {
        let c = label(cmd, "auth-cmd");
        c.set_wrap(true);
        c.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        c.set_selectable(true);
        panel.append(&c);
    }

    let who = user_name(uid, me);
    let field = hbox(0, "auth-field");
    let entry = gtk::PasswordEntry::builder().show_peek_icon(true).hexpand(true).build();
    entry.set_property("placeholder-text", format!("Wachtwoord van {who}"));
    entry.update_property(&[gtk::accessible::Property::Label(&format!("Wachtwoord van {who}"))]);
    field.append(&entry);
    panel.append(&field);
    let hint = label("", "auth-hint");
    panel.append(&hint);

    let row = hbox(8, "");
    row.set_halign(Align::End);
    let cancel = button(&label("Annuleren", ""), "Annuleren", "auth-btn");
    let ok = button(&label("Bevestigen", ""), "Bevestigen", "auth-btn");
    ok.add_css_class("primary");
    row.append(&cancel);
    row.append(&ok);
    panel.append(&row);

    let st = Rc::new(Auth {
        cookie,
        uid,
        call: RefCell::new(Some(call)),
        session: RefCell::new(None),
        prompted: Cell::new(false),
        win: win.clone(),
        entry: entry.clone(),
        ok: ok.clone(),
        hint,
    });
    st.waiting(true);
    Auth::start(&st);

    let s = st.clone();
    let submit = move || {
        let Some(session) = s.session.borrow().as_ref().map(|x| x.0.clone()) else { return };
        if !s.prompted.replace(false) {
            return;
        }
        Session(session).respond(&s.entry.text());
        s.entry.set_text("");
        s.waiting(true);
        s.say("Controleren\u{2026}", false);
    };
    let submit = Rc::new(submit);
    let f = submit.clone();
    entry.connect_activate(move |_| f());
    ok.connect_clicked(move |_| submit());
    let w = win.clone();
    cancel.connect_clicked(move |_| w.close());
    // Escape, Annuleren and polkitd's CancelAuthentication all end here.
    let s = st.clone();
    win.connect_close_request(move |_| {
        if let Some(session) = s.session.take() {
            session.cancel();
        }
        if let Some(call) = s.call.take() {
            call.return_dbus_error(CANCELLED, "Geannuleerd");
        }
        glib::Propagation::Proceed
    });

    panel_in(&panel);
    win.set_child(Some(&panel));
    win.present();
    entry.grab_focus();
}

/// One open request.
struct Auth {
    cookie: String,
    uid: u32,
    call: RefCell<Option<gio::DBusMethodInvocation>>,
    session: RefCell<Option<Session>>,
    /// The helper asked for the password and has not had it yet.
    prompted: Cell<bool>,
    win: gtk::ApplicationWindow,
    entry: gtk::PasswordEntry,
    ok: gtk::Button,
    hint: gtk::Label,
}

impl Auth {
    fn waiting(&self, on: bool) {
        self.entry.set_sensitive(!on);
        self.ok.set_sensitive(!on);
        if !on {
            self.entry.grab_focus();
        }
    }

    fn say(&self, text: &str, error: bool) {
        self.hint.set_text(text);
        if error {
            self.hint.add_css_class("error");
        } else {
            self.hint.remove_css_class("error");
        }
    }

    /// A fresh PAM conversation; after a wrong password polkit needs a new one.
    fn start(st: &Rc<Self>) {
        let Some(session) = Session::new(st.uid, &st.cookie) else {
            st.say("Kan polkit niet starten.", true);
            return;
        };
        let weak = Rc::downgrade(st);
        session.0.connect_local("request", false, move |args| {
            let st = weak.upgrade()?;
            let prompt: String = args[1].get().unwrap_or_default();
            st.prompted.set(true);
            st.waiting(false);
            // The usual "Password:" needs no words; anything else (a second factor) is shown.
            let plain = prompt.trim().trim_end_matches(':').to_lowercase();
            if !matches!(plain.as_str(), "password" | "wachtwoord") {
                st.say(prompt.trim(), false);
            }
            None
        });
        for (signal, error) in [("show-error", true), ("show-info", false)] {
            let weak = Rc::downgrade(st);
            session.0.connect_local(signal, false, move |args| {
                let st = weak.upgrade()?;
                st.say(args[1].get::<String>().unwrap_or_default().trim(), error);
                None
            });
        }
        let weak = Rc::downgrade(st);
        session.0.connect_local("completed", false, move |args| {
            let st = weak.upgrade()?;
            let gained: bool = args[1].get().unwrap_or(false);
            // Not inside the session's own signal: replacing it here would drop it mid-emission.
            glib::idle_add_local_once(move || {
                if gained {
                    st.session.take();
                    if let Some(call) = st.call.take() {
                        call.return_value(None);
                    }
                    st.win.close();
                } else if st.call.borrow().is_some() {
                    st.say("Onjuist wachtwoord. Probeer het opnieuw.", true);
                    Auth::start(&st);
                }
            });
            None
        });
        session.initiate();
        st.session.replace(Some(session));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(uid: u32) -> (String, HashMap<String, glib::Variant>) {
        ("unix-user".into(), HashMap::from([("uid".into(), uid.to_variant())]))
    }

    #[test]
    fn picks_me_then_another_user_then_root() {
        let group = ("unix-group".into(), HashMap::from([("gid".into(), 998u32.to_variant())]));
        assert_eq!(pick(&vec![user(0), user(1001), user(1000)], 1000), Some(1000));
        assert_eq!(pick(&vec![user(0), group.clone(), user(1001)], 1000), Some(1001));
        assert_eq!(pick(&vec![group, user(0)], 1000), Some(0));
        assert_eq!(pick(&vec![], 1000), None);
    }
}
