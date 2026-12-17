//! The system tray: app icons in the top bar (1Password, JetBrains Toolbox, KDE Connect, Electron apps).
//!
//! Apps publish a StatusNotifierItem on D-Bus and register it with the watcher, which Den's shell
//! is (Plasma's is not running here). Each item gives an icon, a title and usually a menu, sent as
//! com.canonical.dbusmenu; the menu becomes a GTK popover. As in the design: three icons, a chevron
//! for the rest, and a dot when an app asks for attention.
// shortcut: no XEmbed tray (pre-2010 X11 apps), and radio menu items show as checkmarks; add them when an app needs it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

use super::{button, hbox, icon};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const SHOWN: usize = 3;
const MORE: &str = "M15 5l-7 7 7 7";
const LESS: &str = "M9 5l7 7-7 7";

const XML: &str = r#"<node><interface name="org.kde.StatusNotifierWatcher">
  <method name="RegisterStatusNotifierItem"><arg name="service" type="s" direction="in"/></method>
  <method name="RegisterStatusNotifierHost"><arg name="service" type="s" direction="in"/></method>
  <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
  <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
  <property name="ProtocolVersion" type="i" access="read"/>
  <signal name="StatusNotifierItemRegistered"><arg type="s"/></signal>
  <signal name="StatusNotifierItemUnregistered"><arg type="s"/></signal>
  <signal name="StatusNotifierHostRegistered"/>
</interface></node>"#;

struct Item {
    /// "bus/path", as the watcher lists it.
    id: String,
    bus: String,
    path: String,
    button: gtk::Button,
    badge: gtk::Box,
    /// Not Passive: Passive items stay hidden.
    shown: Cell<bool>,
    menu: RefCell<Option<String>>,
    is_menu: Cell<bool>,
    _signals: gio::SignalSubscription,
    _watch: gio::WatcherId,
}

pub struct Tray {
    pub row: gtk::Box,
    icons: gtk::Box,
    chevron: gtk::Button,
    expanded: Cell<bool>,
    items: RefCell<Vec<Rc<Item>>>,
    conn: RefCell<Option<gio::DBusConnection>>,
}

/// A registration names either a bus (KDE, Qt) or an object path on the caller's own bus (libappindicator, Electron).
fn address(service: &str, sender: &str) -> (String, String) {
    if service.starts_with('/') {
        (sender.to_owned(), service.to_owned())
    } else {
        (service.to_owned(), "/StatusNotifierItem".to_owned())
    }
}

/// The largest of an item's pixmaps, as (width, height, ARGB32 big-endian).
fn largest(pixmaps: Vec<(i32, i32, Vec<u8>)>) -> Option<(i32, i32, Vec<u8>)> {
    pixmaps.into_iter().filter(|(w, h, d)| *w > 0 && *h > 0 && d.len() == (w * h * 4) as usize).max_by_key(|(w, ..)| *w)
}

/// dbusmenu labels mark the access key with "_"; "__" is a literal underscore.
fn plain(label: &str) -> String {
    label.replace("__", "\u{0}").replace('_', "").replace('\u{0}', "_")
}

fn unbox(v: glib::Variant) -> glib::Variant {
    if v.type_() == glib::VariantTy::VARIANT { v.as_variant().unwrap_or(v) } else { v }
}

impl Tray {
    pub fn start() -> Rc<Tray> {
        let row = hbox(2, "tray");
        let chevron = button(&icon(MORE, "#b9c1bd", 12), "Meer pictogrammen", "tray-chevron");
        let icons = hbox(2, "");
        row.append(&chevron);
        row.append(&icons);
        row.set_visible(false);
        let tray = Rc::new(Tray { row, icons, chevron, expanded: Cell::new(false), items: RefCell::default(), conn: RefCell::default() });
        let t = tray.clone();
        tray.chevron.connect_clicked(move |b| {
            t.expanded.set(!t.expanded.get());
            let open = t.expanded.get();
            b.set_child(Some(&icon(if open { LESS } else { MORE }, "#b9c1bd", 12)));
            b.update_property(&[gtk::accessible::Property::Label(if open { "Minder pictogrammen" } else { "Meer pictogrammen" })]);
            t.layout();
        });
        let t = tray.clone();
        gio::bus_own_name(
            gio::BusType::Session,
            WATCHER,
            gio::BusNameOwnerFlags::NONE,
            move |conn, _| t.serve(conn),
            |_, _| {},
            // Plasma (or another bar) has the tray: its icons show there instead.
            |_, name| eprintln!("den-shell: {name} is taken, so Den shows no tray"),
        );
        tray
    }

    fn serve(self: &Rc<Self>, conn: gio::DBusConnection) {
        let info = gio::DBusNodeInfo::for_xml(XML).expect("valid introspection XML");
        let iface = info.lookup_interface(WATCHER).expect("interface in XML");
        let (t, p) = (self.clone(), self.clone());
        let registered = conn
            .register_object("/StatusNotifierWatcher", &iface)
            .method_call(move |_, sender, _, _, method, params, call| {
                if method == "RegisterStatusNotifierItem" {
                    if let (Some((service,)), Some(sender)) = (params.get::<(String,)>(), sender) {
                        let (bus, path) = address(&service, sender);
                        t.add(bus, path);
                    }
                }
                call.return_value(None);
            })
            .property(move |_, _, _, _, prop| match prop {
                "RegisteredStatusNotifierItems" => p.items.borrow().iter().map(|i| i.id.clone()).collect::<Vec<_>>().to_variant(),
                "IsStatusNotifierHostRegistered" => true.to_variant(),
                _ => 0i32.to_variant(),
            })
            .build();
        if let Err(e) = registered {
            eprintln!("den-shell: could not serve the tray: {e}");
            return;
        }
        // Apps that started before us wait for this to (re)register.
        let _ = conn.emit_signal(None, "/StatusNotifierWatcher", WATCHER, "StatusNotifierHostRegistered", None);
        *self.conn.borrow_mut() = Some(conn);
    }

    fn emit(&self, signal: &str, id: &str) {
        if let Some(conn) = &*self.conn.borrow() {
            let _ = conn.emit_signal(None, "/StatusNotifierWatcher", WATCHER, signal, Some(&(id,).to_variant()));
        }
    }

    fn add(self: &Rc<Self>, bus: String, path: String) {
        let id = format!("{bus}{path}");
        if self.items.borrow().iter().any(|i| i.id == id) {
            return;
        }
        let Some(conn) = self.conn.borrow().clone() else { return };
        let b = button(&gtk::Image::new(), "", "tray-item");
        let badge = hbox(0, "tray-badge");
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::Start);
        badge.set_can_target(false);
        let over = gtk::Overlay::new();
        over.set_child(Some(&b));
        over.add_overlay(&badge);
        let weak = Rc::downgrade(self);
        let key = id.clone();
        let signals = conn.subscribe_to_signal(Some(&bus), Some(ITEM), None, Some(&path), None, gio::DBusSignalFlags::NONE, move |_| {
            if let Some(t) = weak.upgrade() {
                t.refresh(&key);
            }
        });
        let weak = Rc::downgrade(self);
        let key = id.clone();
        let watch = gio::bus_watch_name_on_connection(&conn, &bus, gio::BusNameWatcherFlags::NONE, |_, _, _| {}, move |_, _| {
            if let Some(t) = weak.upgrade() {
                t.remove(&key);
            }
        });
        let item = Rc::new(Item {
            id: id.clone(),
            bus,
            path,
            button: b.clone(),
            badge,
            shown: Cell::new(false),
            menu: RefCell::default(),
            is_menu: Cell::new(false),
            _signals: signals,
            _watch: watch,
        });
        // Left click activates (or opens the menu of a menu-only item), right click opens the menu,
        // middle click is the secondary action.
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let it = item.clone();
        click.connect_released(move |g, _, _, _| {
            let menu = g.current_button() == 3 || (g.current_button() == 1 && it.is_menu.get());
            if menu {
                open_menu(&it);
            } else {
                let method = if g.current_button() == 2 { "SecondaryActivate" } else { "Activate" };
                call(&it, ITEM, method, (0i32, 0i32).to_variant());
            }
        });
        b.add_controller(click);
        self.icons.append(&over);
        self.items.borrow_mut().push(item);
        self.emit("StatusNotifierItemRegistered", &id);
        self.refresh(&id);
    }

    fn remove(&self, id: &str) {
        let mut items = self.items.borrow_mut();
        if let Some(i) = items.iter().position(|i| i.id == id) {
            let item = items.remove(i);
            if let Some(over) = item.button.parent() {
                self.icons.remove(&over);
            }
            drop(items);
            self.emit("StatusNotifierItemUnregistered", id);
            self.layout();
        }
    }

    /// Reads all of an item's properties again; apps signal NewIcon, NewStatus, ... on any change.
    fn refresh(self: &Rc<Self>, id: &str) {
        let Some(item) = self.items.borrow().iter().find(|i| i.id == id).cloned() else { return };
        let Some(conn) = self.conn.borrow().clone() else { return };
        let t = self.clone();
        glib::spawn_future_local(async move {
            let reply = conn
                .call_future(Some(&item.bus), &item.path, "org.freedesktop.DBus.Properties", "GetAll", Some(&(ITEM,).to_variant()), None, gio::DBusCallFlags::NONE, 2000)
                .await;
            let Some((props,)) = reply.ok().and_then(|r| r.get::<(HashMap<String, glib::Variant>,)>()) else { return };
            let get = |k: &str| props.get(k).cloned().map(unbox);
            let text = |k: &str| get(k).and_then(|v| v.get::<String>()).unwrap_or_default();
            let status = text("Status");
            item.shown.set(status != "Passive");
            item.badge.set_visible(status == "NeedsAttention");
            item.is_menu.set(get("ItemIsMenu").and_then(|v| v.get::<bool>()).unwrap_or(false));
            *item.menu.borrow_mut() = get("Menu").and_then(|v| v.str().map(str::to_owned)).filter(|m| m != "/");
            let tip = get("ToolTip").and_then(|v| v.get::<(String, Vec<(i32, i32, Vec<u8>)>, String, String)>()).map(|t| t.2).unwrap_or_default();
            let title = [tip, text("Title"), text("Id")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
            item.button.set_tooltip_text(Some(&title));
            item.button.update_property(&[gtk::accessible::Property::Label(&title)]);
            // A named icon from the theme (or the app's own theme folder), else the pixels it sent.
            let attention = status == "NeedsAttention" && !text("AttentionIconName").is_empty();
            let name = text(if attention { "AttentionIconName" } else { "IconName" });
            let theme = gtk::IconTheme::for_display(&item.button.display());
            let dir = text("IconThemePath");
            if !dir.is_empty() && !theme.search_path().iter().any(|p| p.as_os_str() == dir.as_str()) {
                theme.add_search_path(&dir);
            }
            let img = if !name.is_empty() && (theme.has_icon(&name) || std::path::Path::new(&name).is_absolute()) {
                if name.starts_with('/') { gtk::Image::from_file(&name) } else { gtk::Image::from_icon_name(&name) }
            } else if let Some((w, h, px)) = get("IconPixmap").and_then(|v| v.get::<Vec<(i32, i32, Vec<u8>)>>()).and_then(largest) {
                let tex = gtk::gdk::MemoryTexture::new(w, h, gtk::gdk::MemoryFormat::A8r8g8b8, &glib::Bytes::from_owned(px), w as usize * 4);
                gtk::Image::from_paintable(Some(&tex))
            } else {
                gtk::Image::from_icon_name("application-x-executable")
            };
            img.set_pixel_size(16);
            item.button.set_child(Some(&img));
            t.layout();
        });
    }

    /// Three icons, or all with the chevron open; the chevron only when there are more.
    fn layout(&self) {
        let items = self.items.borrow();
        let shown: Vec<_> = items.iter().filter(|i| i.shown.get()).collect();
        for i in items.iter() {
            if let Some(over) = i.button.parent() {
                let n = shown.iter().position(|s| s.id == i.id);
                over.set_visible(n.is_some_and(|n| n < SHOWN || self.expanded.get()));
            }
        }
        self.chevron.set_visible(shown.len() > SHOWN);
        self.row.set_visible(!shown.is_empty());
    }
}

fn call(item: &Item, iface: &str, method: &str, args: glib::Variant) {
    // The session bus is a shared singleton, so this is cheap.
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
    conn.call(Some(&item.bus), &item.path, iface, method, Some(&args), None, gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE, |_| {});
}

/// Fetches the app's menu and shows it as a popover under the icon.
fn open_menu(item: &Rc<Item>) {
    let Some(path) = item.menu.borrow().clone() else { return };
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
    let item = item.clone();
    glib::spawn_future_local(async move {
        let flags = gio::DBusCallFlags::NONE;
        let _ = conn.call_future(Some(&item.bus), &path, MENU, "AboutToShow", Some(&(0i32,).to_variant()), None, flags, 1000).await;
        let reply = conn.call_future(Some(&item.bus), &path, MENU, "GetLayout", Some(&(0i32, -1i32, Vec::<String>::new()).to_variant()), None, flags, 2000).await;
        let Ok(reply) = reply else { return };
        let actions = gio::SimpleActionGroup::new();
        let model = gio::Menu::new();
        build(&reply.child_value(1), &model, &actions, &conn, &item.bus, &path);
        item.button.insert_action_group("tray", Some(&actions));
        let pop = gtk::PopoverMenu::from_model(Some(&model));
        pop.set_parent(&item.button);
        pop.set_has_arrow(false);
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
    });
}

/// One dbusmenu node's children into `menu`: separators start a new section, submenus nest.
fn build(node: &glib::Variant, menu: &gio::Menu, actions: &gio::SimpleActionGroup, conn: &gio::DBusConnection, bus: &str, path: &str) {
    let mut section = gio::Menu::new();
    let children = node.child_value(2);
    for n in 0..children.n_children() {
        let child = unbox(children.child_value(n));
        let id = child.child_value(0).get::<i32>().unwrap_or(0);
        let props = child.child_value(1).get::<HashMap<String, glib::Variant>>().unwrap_or_default();
        let prop = |k: &str| props.get(k).cloned().map(unbox);
        if prop("visible").and_then(|v| v.get::<bool>()) == Some(false) {
            continue;
        }
        if prop("type").and_then(|v| v.get::<String>()).as_deref() == Some("separator") {
            if section.n_items() > 0 {
                menu.append_section(None, &section);
                section = gio::Menu::new();
            }
            continue;
        }
        let label = plain(&prop("label").and_then(|v| v.get::<String>()).unwrap_or_default());
        if child.child_value(2).n_children() > 0 {
            let sub = gio::Menu::new();
            build(&child, &sub, actions, conn, bus, path);
            section.append_submenu(Some(&label), &sub);
            continue;
        }
        let name = format!("i{}", id.unsigned_abs());
        let action = match prop("toggle-type").and_then(|v| v.get::<String>()) {
            Some(t) if !t.is_empty() => gio::SimpleAction::new_stateful(&name, None, &(prop("toggle-state").and_then(|v| v.get::<i32>()) == Some(1)).to_variant()),
            _ => gio::SimpleAction::new(&name, None),
        };
        action.set_enabled(prop("enabled").and_then(|v| v.get::<bool>()).unwrap_or(true));
        let (conn, bus, path) = (conn.clone(), bus.to_owned(), path.to_owned());
        action.connect_activate(move |_, _| {
            let args = (id, "clicked", glib::Variant::from_variant(&0i32.to_variant()), 0u32).to_variant();
            conn.call(Some(&bus), &path, MENU, "Event", Some(&args), None, gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE, |_| {});
        });
        actions.add_action(&action);
        section.append(Some(&label), Some(&format!("tray.{name}")));
    }
    if section.n_items() > 0 {
        menu.append_section(None, &section);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_by_bus_or_by_path() {
        assert_eq!(address("org.kde.StatusNotifierItem-12-1", ":1.5"), ("org.kde.StatusNotifierItem-12-1".into(), "/StatusNotifierItem".into()));
        assert_eq!(address("/org/ayatana/NotificationItem/x", ":1.5"), (":1.5".into(), "/org/ayatana/NotificationItem/x".into()));
    }

    #[test]
    fn picks_the_largest_whole_pixmap() {
        let px = |w: i32, n: usize| (w, w, vec![0u8; n]);
        let got = largest(vec![px(16, 16 * 16 * 4), px(64, 10), px(32, 32 * 32 * 4)]).map(|p| p.0);
        assert_eq!(got, Some(32), "the 64 px one is cut short and skipped");
    }

    #[test]
    fn access_keys_are_dropped() {
        assert_eq!(plain("_Afsluiten"), "Afsluiten");
        assert_eq!(plain("snake__case"), "snake_case");
    }
}
