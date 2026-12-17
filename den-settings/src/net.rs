//! Live Wifi, Bluetooth and Netwerk pages: NetworkManager and BlueZ, read and changed through nmcli and bluetoothctl.

use super::*;
use std::process::{Command, Stdio};

/// Re-fetch and redraw a live page.
pub(crate) type Reload = Rc<dyn Fn()>;

// ---------- running commands ----------

/// Run a program; Ok(stdout) on success, else Err(its stderr, or why it could not start).
pub(crate) fn cmd(prog: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut child = Command::new(prog)
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{prog}: {e}"))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| format!("{prog}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if err.is_empty() { stdout.trim().to_owned() } else { err })
    }
}

/// Run each step in order off the main thread; show the first failure, then reload the page.
pub(crate) fn act(steps: Vec<Vec<String>>, input: Option<String>, reload: &Reload) {
    let reload = reload.clone();
    glib::spawn_future_local(async move {
        let result = gtk::gio::spawn_blocking(move || {
            for step in &steps {
                let args: Vec<&str> = step[1..].iter().map(String::as_str).collect();
                cmd(&step[0], &args, input.as_deref())?;
            }
            Ok::<(), String>(())
        })
        .await
        .unwrap_or_else(|_| Err("onverwachte fout".into()));
        if let Err(e) = result {
            gtk::AlertDialog::builder().message("Dat lukte niet").detail(e).build().show(active_window().as_ref());
        }
        reload();
    });
}

pub(crate) fn step(prog: &str, args: &[&str]) -> Vec<String> {
    std::iter::once(prog).chain(args.iter().copied()).map(str::to_owned).collect()
}

pub(crate) fn active_window() -> Option<gtk::Window> {
    gtk::gio::Application::default().and_downcast::<gtk::Application>()?.active_window()
}

// ---------- a page that fetches, then draws ----------

struct Live<T> {
    page: gtk::Box,
    busy: Cell<bool>,
    again: Cell<bool>,
    fetch: fn() -> T,
    render: fn(T, &Reload) -> Vec<gtk::Widget>,
}

impl<T: Send + 'static> Live<T> {
    fn reload(self: &Rc<Self>) {
        if self.busy.replace(true) {
            self.again.set(true);
            return;
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            let fetch = me.fetch;
            if let Ok(data) = gtk::gio::spawn_blocking(fetch).await {
                let reload: Reload = {
                    let me = me.clone();
                    Rc::new(move || me.reload())
                };
                while let Some(c) = me.page.first_child() {
                    me.page.remove(&c);
                }
                for w in (me.render)(data, &reload) {
                    me.page.append(&w);
                }
            }
            me.busy.set(false);
            if me.again.replace(false) {
                me.reload();
            }
        });
    }
}

/// A page filled by `render(fetch())`, fetched again each time it is shown.
pub(crate) fn live<T: Send + 'static>(fetch: fn() -> T, render: fn(T, &Reload) -> Vec<gtk::Widget>) -> (gtk::ScrolledWindow, Reload) {
    let l = Rc::new(Live { page: vbox(16, "content"), busy: Cell::new(false), again: Cell::new(false), fetch, render });
    let sw = scrolled(&l.page);
    let reload: Reload = {
        let l = l.clone();
        Rc::new(move || l.reload())
    };
    let r = reload.clone();
    sw.connect_map(move |_| r());
    (sw, reload)
}

// ---------- row helpers ----------

pub(crate) fn clickable(w: gtk::Box, name: &str, f: impl Fn() + 'static) -> gtk::Widget {
    let b = button(&w, name, "action-row");
    b.connect_clicked(move |_| f());
    b.upcast()
}

pub(crate) fn toggle_row(text: &str, sub: Option<&str>, on: bool, f: impl Fn(bool) + 'static) -> gtk::Widget {
    let sw = switch(text, on);
    sw.connect_state_set(move |_, state| {
        f(state);
        glib::Propagation::Proceed
    });
    line(text, sub, None, false, Some(sw.upcast())).upcast()
}

pub(crate) fn info_row(text: &str, value: &str) -> gtk::Widget {
    line(text, None, None, false, Some(label(value, "value").upcast())).upcast()
}

pub(crate) fn action_row(text: &str, f: impl Fn() + 'static) -> gtk::Widget {
    clickable(line(text, None, None, true, None), text, f)
}

pub(crate) fn status_row(text: &str, sub: Option<&str>, icon: Option<(&str, &str)>, value: &str, ok: bool) -> gtk::Box {
    line(text, sub, icon, false, Some(status_mark(value, ok).upcast()))
}

/// A small modal asking for a password, and for a name too when `name_hint` is given (its placeholder).
pub(crate) fn ask_password(title: &str, name_hint: Option<&str>, ok_label: &str, on_ok: impl Fn(String, String) + 'static) {
    let ask_name = name_hint.is_some();
    let win = gtk::Window::builder().modal(true).title(title).default_width(360).resizable(false).css_classes(["settings"]).build();
    win.set_transient_for(active_window().as_ref());
    let body = vbox(12, "dialog");
    body.append(&label(title, "section-title"));
    let hint = name_hint.unwrap_or_default();
    let name = gtk::Entry::builder().placeholder_text(hint).build();
    name.update_property(&[gtk::accessible::Property::Label(hint)]);
    if ask_name {
        body.append(&name);
    }
    let pw = gtk::PasswordEntry::builder().show_peek_icon(true).placeholder_text("Wachtwoord").build();
    pw.update_property(&[gtk::accessible::Property::Label("Wachtwoord")]);
    body.append(&pw);
    let buttons = hbox(8, "");
    buttons.set_halign(Align::End);
    let cancel = button(&label("Annuleren", ""), "Annuleren", "pill");
    let ok = button(&label(ok_label, ""), ok_label, "pill");
    buttons.append(&cancel);
    buttons.append(&ok);
    body.append(&buttons);
    win.set_child(Some(&body));

    let w = win.clone();
    cancel.connect_clicked(move |_| w.close());
    let (w, n, p) = (win.clone(), name.clone(), pw.clone());
    let submit = Rc::new(move || {
        let ssid = n.text().trim().to_owned();
        if ask_name && ssid.is_empty() {
            n.grab_focus();
            return;
        }
        on_ok(ssid, p.text().to_string());
        w.close();
    });
    let s = submit.clone();
    ok.connect_clicked(move |_| s());
    pw.connect_activate(move |_| submit());
    win.present();
    if ask_name { name.grab_focus() } else { pw.grab_focus() };
}

// ---------- nmcli parsing ----------

/// One line of `nmcli -t` output: fields split on ':', with nmcli's `\:` and `\\` escapes undone.
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.last_mut().expect("never empty").extend(chars.next()),
            ':' => out.push(String::new()),
            c => out.last_mut().expect("never empty").push(c),
        }
    }
    out
}

#[derive(Debug, PartialEq)]
struct Net {
    ssid: String,
    secure: bool,
    signal: u8,
    band: &'static str,
    active: bool,
}

/// `nmcli -t -f IN-USE,SSID,SECURITY,SIGNAL,FREQ dev wifi list`: one entry per name, the one in use or strongest first.
fn parse_nets(text: &str) -> Vec<Net> {
    let mut nets: Vec<Net> = text
        .lines()
        .map(fields)
        .filter(|f| f.len() >= 5 && !f[1].is_empty())
        .map(|f| {
            let mhz: u32 = f[4].trim_end_matches(" MHz").parse().unwrap_or(0);
            Net {
                ssid: f[1].clone(),
                secure: !f[2].is_empty() && f[2] != "--",
                signal: f[3].parse().unwrap_or(0),
                band: if mhz < 3000 { "2,4 GHz" } else if mhz < 5925 { "5 GHz" } else { "6 GHz" },
                active: f[0] == "*",
            }
        })
        .collect();
    nets.sort_by(|a, b| b.active.cmp(&a.active).then(b.signal.cmp(&a.signal)));
    let mut seen = std::collections::HashSet::new();
    nets.retain(|n| seen.insert(n.ssid.clone()));
    nets
}

/// `nmcli -t -f NAME,TYPE,ACTIVE con show`, kept to the given types: (name, type, active).
fn parse_cons(text: &str, types: &[&str]) -> Vec<(String, String, bool)> {
    text.lines()
        .map(fields)
        .filter(|f| f.len() >= 3 && types.contains(&f[1].as_str()))
        .map(|f| (f[0].clone(), f[1].clone(), f[2] == "yes"))
        .collect()
}

fn nmcli(args: &[&str]) -> String {
    cmd("nmcli", args, None).unwrap_or_default()
}

// ---------- Wifi ----------

struct WifiData {
    on: bool,
    nets: Vec<Net>,
    saved: Vec<String>,
}

fn wifi_fetch() -> WifiData {
    let on = nmcli(&["-t", "radio", "wifi"]).trim() == "enabled";
    WifiData {
        on,
        nets: if on { parse_nets(&nmcli(&["-t", "-f", "IN-USE,SSID,SECURITY,SIGNAL,FREQ", "dev", "wifi", "list", "--rescan", "no"])) } else { vec![] },
        saved: parse_cons(&nmcli(&["-t", "-f", "NAME,TYPE,ACTIVE", "con", "show"]), &["802-11-wireless"]).into_iter().map(|c| c.0).collect(),
    }
}

/// Connect to a network by name; a password goes to nmcli on stdin so it never shows in the process list.
fn wifi_connect(ssid: &str, password: Option<String>, hidden: bool, reload: &Reload) {
    let mut args = vec!["dev", "wifi", "connect", ssid];
    if hidden {
        args.extend(["hidden", "yes"]);
    }
    match password.filter(|p| !p.is_empty()) {
        Some(pw) => act(vec![step("nmcli", &[&["--ask"], &args[..]].concat())], Some(pw + "\n"), reload),
        None => act(vec![step("nmcli", &args)], None, reload),
    }
}

fn wifi_render(d: WifiData, reload: &Reload) -> Vec<gtk::Widget> {
    let current = d.nets.iter().find(|n| n.active);
    let sub = match (d.on, current) {
        (false, _) => "Uit".to_owned(),
        (true, Some(n)) => format!("Verbonden met {}", n.ssid),
        (true, None) => "Niet verbonden".to_owned(),
    };
    let r = reload.clone();
    let mut out: Vec<gtk::Widget> = vec![
        hero_card(ic::WIFI, "#2f78b5", "Wifi", &sub).upcast(),
        section(None, vec![toggle_row("Wifi", None, d.on, move |on| act(vec![step("nmcli", &["radio", "wifi", if on { "on" } else { "off" }])], None, &r))]).upcast(),
    ];
    if !d.on {
        return out;
    }

    // Saved networks that are in range; the one in use first.
    let known: Vec<gtk::Widget> = d
        .nets
        .iter()
        .filter(|n| d.saved.contains(&n.ssid))
        .map(|n| {
            let sub = format!("{} · {}", if n.secure { "Beveiligd" } else { "Open" }, n.band);
            if n.active {
                return status_row(&n.ssid, Some(&sub), Some((ic::WIFI, "#2f78b5")), "Verbonden", true).upcast();
            }
            let (r, name) = (reload.clone(), n.ssid.clone());
            let row = line(&n.ssid, Some(&sub), Some((ic::WIFI, "#5b6461")), false, Some(chevron("").upcast()));
            clickable(row, &n.ssid, move || act(vec![step("nmcli", &["con", "up", "id", &name])], None, &r))
        })
        .collect();
    if !known.is_empty() {
        out.push(section(Some("Bekende netwerken"), known).upcast());
    }

    let mut others: Vec<gtk::Widget> = d
        .nets
        .iter()
        .filter(|n| !d.saved.contains(&n.ssid))
        .map(|n| {
            let (r, ssid, secure) = (reload.clone(), n.ssid.clone(), n.secure);
            let row = line(&n.ssid, None, Some((ic::WIFI, "#5b6461")), false, Some(chevron(if secure { "Beveiligd" } else { "" }).upcast()));
            clickable(row, &n.ssid, move || {
                if secure {
                    let (r, ssid) = (r.clone(), ssid.clone());
                    ask_password(&format!("Wachtwoord voor “{ssid}”"), None, "Verbinden", move |_, pw| wifi_connect(&ssid, Some(pw), false, &r));
                } else {
                    wifi_connect(&ssid, None, false, &r);
                }
            })
        })
        .collect();
    let r = reload.clone();
    others.push(action_row("Ander netwerk…", move || {
        let r = r.clone();
        ask_password("Verbinden met verborgen netwerk", Some("Netwerknaam"), "Verbinden", move |ssid, pw| wifi_connect(&ssid, Some(pw), true, &r));
    }));
    out.push(section(Some("Andere netwerken"), others).upcast());
    out
}

/// Shows the networks NetworkManager already knows at once, then scans and redraws.
pub fn wifi_page() -> gtk::ScrolledWindow {
    let (page, reload) = live(wifi_fetch, wifi_render);
    page.connect_map(move |_| {
        let reload = reload.clone();
        glib::spawn_future_local(async move {
            // `list --rescan yes` returns once the scan is done.
            let _ = gtk::gio::spawn_blocking(|| cmd("nmcli", &["-t", "dev", "wifi", "list", "--rescan", "yes"], None)).await;
            reload();
        });
    });
    page
}

// ---------- Bluetooth ----------

#[derive(Debug, PartialEq)]
struct Dev {
    mac: String,
    name: String,
    connected: bool,
    battery: Option<u8>,
    icon: String,
}

/// `bluetoothctl devices [Paired]`: (mac, name) per "Device <mac> <name>" line.
fn parse_devices(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.strip_prefix("Device "))
        .filter_map(|l| l.split_once(' '))
        .map(|(mac, name)| (mac.to_owned(), name.to_owned()))
        .collect()
}

/// The value after `key:` on an indented `bluetoothctl show/info` line.
fn prop<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix(':')).map(str::trim)
}

fn parse_info(mac: &str, text: &str) -> Dev {
    Dev {
        mac: mac.to_owned(),
        name: prop(text, "Alias").or(prop(text, "Name")).unwrap_or(mac).to_owned(),
        connected: prop(text, "Connected") == Some("yes"),
        // "Battery Percentage: 0x50 (80)"
        battery: prop(text, "Battery Percentage").and_then(|v| v.split_once('(')).and_then(|(_, p)| p.trim_end_matches(')').parse().ok()),
        icon: prop(text, "Icon").unwrap_or_default().to_owned(),
    }
}

fn device_icon(icon: &str) -> &'static str {
    match icon {
        i if i.starts_with("audio") => ic::HEAD,
        "input-keyboard" => ic::KBD,
        "input-mouse" | "input-tablet" => ic::MOUSE,
        i if i.starts_with("phone") => ic::PHONE,
        _ => ic::BT,
    }
}

struct BtData {
    adapter: bool,
    powered: bool,
    discoverable: bool,
    alias: String,
    paired: Vec<Dev>,
    nearby: Vec<(String, String)>,
}

thread_local! {
    static SCANNING: Cell<bool> = const { Cell::new(false) };
}

fn bt(args: &[&str]) -> String {
    cmd("bluetoothctl", args, None).unwrap_or_default()
}

fn bt_fetch() -> BtData {
    let show = bt(&["show"]);
    let paired: Vec<Dev> = parse_devices(&bt(&["devices", "Paired"])).into_iter().map(|(mac, _)| parse_info(&mac, &bt(&["info", &mac]))).collect();
    let nearby = parse_devices(&bt(&["devices"]))
        .into_iter()
        // Unnamed devices are listed under their address with dashes; nobody can pick those.
        .filter(|(mac, name)| !paired.iter().any(|p| &p.mac == mac) && *name != mac.replace(':', "-"))
        .collect();
    BtData {
        adapter: show.contains("Controller"),
        powered: prop(&show, "Powered") == Some("yes"),
        discoverable: prop(&show, "Discoverable") == Some("yes"),
        alias: prop(&show, "Alias").unwrap_or_default().to_owned(),
        paired,
        nearby,
    }
}

/// Look for devices for ten seconds, redrawing when it starts and ends.
fn bt_scan(reload: &Reload) {
    if SCANNING.with(|s| s.replace(true)) {
        return;
    }
    reload();
    let reload = reload.clone();
    glib::spawn_future_local(async move {
        let _ = gtk::gio::spawn_blocking(|| cmd("bluetoothctl", &["--timeout", "10", "scan", "on"], None)).await;
        SCANNING.with(|s| s.set(false));
        reload();
    });
}

fn bt_render(d: BtData, reload: &Reload) -> Vec<gtk::Widget> {
    let sub = match (d.adapter, d.powered) {
        (false, _) => "Geen Bluetooth-adapter gevonden".to_owned(),
        (true, false) => "Uit".to_owned(),
        (true, true) if d.discoverable => format!("Zichtbaar als “{}”", d.alias),
        (true, true) => format!("Bekend als “{}”", d.alias),
    };
    let mut out: Vec<gtk::Widget> = vec![hero_card(ic::BT, "#2f78b5", "Bluetooth", &sub).upcast()];
    if !d.adapter {
        return out;
    }
    let r = reload.clone();
    out.push(
        section(None, vec![toggle_row("Bluetooth", None, d.powered, move |on| {
            act(vec![step("bluetoothctl", &["power", if on { "on" } else { "off" }])], None, &r);
            if on {
                bt_scan(&r);
            }
        })])
        .upcast(),
    );
    if !d.powered {
        return out;
    }

    if !d.paired.is_empty() {
        let rows = d
            .paired
            .iter()
            .map(|dev| {
                let battery = dev.battery.map(|b| format!("Batterij {b}%"));
                let row = status_row(&dev.name, battery.as_deref(), Some((device_icon(&dev.icon), "#5b6461")), if dev.connected { "Verbonden" } else { "Niet verbonden" }, dev.connected);
                let (r, mac, on) = (reload.clone(), dev.mac.clone(), dev.connected);
                clickable(row, &dev.name, move || act(vec![step("bluetoothctl", &[if on { "disconnect" } else { "connect" }, &mac])], None, &r))
            })
            .collect();
        out.push(section(Some("Mijn apparaten"), rows).upcast());
    }

    let mut nearby: Vec<gtk::Widget> = d
        .nearby
        .iter()
        .map(|(mac, name)| {
            let (r, mac) = (reload.clone(), mac.clone());
            let row = line(name, None, Some((ic::BT, "#5b6461")), false, Some(chevron("Koppelen").upcast()));
            // Pairing prompts (PIN, confirm) go to the session's Bluetooth agent.
            clickable(row, name, move || {
                act(vec![step("bluetoothctl", &["pair", &mac]), step("bluetoothctl", &["trust", &mac]), step("bluetoothctl", &["connect", &mac])], None, &r)
            })
        })
        .collect();
    if SCANNING.with(Cell::get) {
        nearby.push(status_row("Zoeken naar apparaten…", None, None, "", false).upcast());
    } else {
        let r = reload.clone();
        nearby.push(action_row("Opnieuw zoeken", move || bt_scan(&r)));
    }
    out.push(section(Some("Apparaten in de buurt"), nearby).upcast());
    out
}

pub fn bluetooth_page() -> gtk::ScrolledWindow {
    let (page, reload) = live(bt_fetch, bt_render);
    page.connect_map(move |_| bt_scan(&reload));
    page
}

// ---------- Netwerk ----------

struct NetData {
    connectivity: String,
    /// (device, type, state, connection)
    links: Vec<(String, String, String, String)>,
    vpns: Vec<(String, String, bool)>,
    firewall: Option<bool>,
    dns: String,
    host: String,
    proxy: String,
}

fn net_fetch() -> NetData {
    let links = nmcli(&["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "dev"])
        .lines()
        .map(fields)
        .filter(|f| f.len() >= 4 && (f[1] == "ethernet" || f[1] == "wifi") && f[2] != "unmanaged")
        .map(|f| (f[0].clone(), f[1].clone(), f[2].clone(), f[3].clone()))
        .collect();
    let mut dns: Vec<String> = nmcli(&["-t", "-f", "IP4.DNS,IP6.DNS", "dev", "show"]).lines().filter_map(|l| l.split_once(':')).map(|(_, v)| v.to_owned()).collect();
    dns.dedup();
    let ufw = std::fs::read_to_string("/etc/ufw/ufw.conf").ok();
    NetData {
        connectivity: nmcli(&["-t", "networking", "connectivity"]).trim().to_owned(),
        links,
        vpns: parse_cons(&nmcli(&["-t", "-f", "NAME,TYPE,ACTIVE", "con", "show"]), &["vpn", "wireguard"]),
        firewall: ufw.map(|c| c.lines().any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes"))),
        dns: if dns.is_empty() { "—".into() } else { dns.join(", ") },
        host: std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_owned(),
        proxy: ["https_proxy", "HTTPS_PROXY", "http_proxy", "HTTP_PROXY"].iter().find_map(|k| std::env::var(k).ok()).unwrap_or_else(|| "Uit".into()),
    }
}

fn link_speed(dev: &str) -> Option<String> {
    let mbit: u32 = std::fs::read_to_string(format!("/sys/class/net/{dev}/speed")).ok()?.trim().parse().ok()?;
    Some(if mbit >= 1000 { format!("{} Gbit/s", mbit / 1000) } else { format!("{mbit} Mbit/s") })
}

fn net_render(d: NetData, reload: &Reload) -> Vec<gtk::Widget> {
    let sub = match d.connectivity.as_str() {
        "full" => "Je bent verbonden met internet",
        "limited" => "Verbonden, maar zonder internet",
        "portal" => "Inloggen op het netwerk is nodig",
        _ => "Geen verbinding",
    };
    let mut rows: Vec<gtk::Widget> = d
        .links
        .iter()
        .map(|(dev, kind, state, con)| {
            let up = state.starts_with("connected");
            let (title, icon) = if kind == "wifi" { ("Wifi", ic::WIFI) } else { ("Ethernet", ic::ETH) };
            let sub = if !up { None } else if kind == "wifi" { Some(con.clone()) } else { link_speed(dev) };
            let value = match (up, kind.as_str(), state.as_str()) {
                (true, ..) => "Verbonden",
                (false, "ethernet", "unavailable") => "Niet aangesloten",
                (false, "wifi", "unavailable") => "Uit",
                _ => "Niet verbonden",
            };
            status_row(title, sub.as_deref(), Some((icon, if up { "#2f78b5" } else { "#5b6461" })), value, up).upcast()
        })
        .collect();
    rows.extend(d.vpns.iter().map(|(name, _, on)| {
        let row = status_row(name, Some("VPN"), Some((ic::VPN, if *on { "#2f78b5" } else { "#5b6461" })), if *on { "Verbonden" } else { "Niet verbonden" }, *on);
        let (r, name, on) = (reload.clone(), name.clone(), *on);
        clickable(row, &name.clone(), move || act(vec![step("nmcli", &["con", if on { "down" } else { "up" }, "id", &name])], None, &r))
    }));

    let mut security = vec![];
    if let Some(on) = d.firewall {
        let r = reload.clone();
        // ufw needs root; pkexec asks for the password through the session's polkit agent.
        security.push(toggle_row("Firewall", Some("Blokkeert inkomende verbindingen"), on, move |on| {
            act(vec![step("pkexec", &["ufw", if on { "enable" } else { "disable" }])], None, &r)
        }));
    }
    security.push(info_row("Proxy", &d.proxy));

    let r = reload.clone();
    let add_vpn = action_row("VPN-verbinding toevoegen…", move || import_vpn(&r));
    vec![
        hero_card(ic::GLOBE, "#2f78b5", "Netwerk", sub).upcast(),
        section(None, rows).upcast(),
        section(Some("Beveiliging"), security).upcast(),
        section(None, vec![info_row("DNS", &d.dns), info_row("Hostnaam", &d.host), add_vpn]).upcast(),
    ]
}

/// Pick a WireGuard (.conf) or OpenVPN (.ovpn) file and import it as a NetworkManager connection.
fn import_vpn(reload: &Reload) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("VPN-configuratie (.conf, .ovpn)"));
    filter.add_suffix("conf");
    filter.add_suffix("ovpn");
    let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title("VPN-configuratie kiezen").filters(&filters).build();
    let reload = reload.clone();
    dialog.open(active_window().as_ref(), gtk::gio::Cancellable::NONE, move |res| {
        let Some(path) = res.ok().and_then(|f| f.path()) else { return };
        let kind = if path.extension().is_some_and(|e| e == "ovpn") { "openvpn" } else { "wireguard" };
        act(vec![step("nmcli", &["con", "import", "type", kind, "file", &path.to_string_lossy()])], None, &reload);
    });
}

pub fn network_page() -> gtk::ScrolledWindow {
    live(net_fetch, net_render).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nmcli_fields_unescape() {
        assert_eq!(fields(r"*:Cafe\: gratis:WPA2:70:5520 MHz"), ["*", "Cafe: gratis", "WPA2", "70", "5520 MHz"]);
        assert_eq!(fields(r"a\\b:"), [r"a\b", ""]);
    }

    #[test]
    fn wifi_list_dedupes_and_orders() {
        let text = " :Thuis:WPA2 WPA3:64:2462 MHz\n*:Thuis:WPA2 WPA3:70:5520 MHz\n :Open net::80:2412 MHz\n ::WPA2:90:2412 MHz\n";
        let nets = parse_nets(text);
        assert_eq!(nets.len(), 2);
        assert_eq!(nets[0], Net { ssid: "Thuis".into(), secure: true, signal: 70, band: "5 GHz", active: true });
        assert_eq!(nets[1], Net { ssid: "Open net".into(), secure: false, signal: 80, band: "2,4 GHz", active: false });
    }

    #[test]
    fn connections_by_type() {
        let text = "Thuis:802-11-wireless:yes\nlo:loopback:yes\nWerk:vpn:no\nwg0:wireguard:yes\n";
        assert_eq!(parse_cons(text, &["802-11-wireless"]), [("Thuis".into(), "802-11-wireless".into(), true)]);
        assert_eq!(parse_cons(text, &["vpn", "wireguard"]).len(), 2);
    }

    #[test]
    fn bluetooth_info() {
        let info = "Device AA:BB:CC:DD:EE:FF (public)\n\tName: WH-1000\n\tAlias: Koptelefoon\n\tIcon: audio-headset\n\tPaired: yes\n\tConnected: yes\n\tBattery Percentage: 0x50 (80)\n";
        let dev = parse_info("AA:BB:CC:DD:EE:FF", info);
        assert_eq!(dev, Dev { mac: "AA:BB:CC:DD:EE:FF".into(), name: "Koptelefoon".into(), connected: true, battery: Some(80), icon: "audio-headset".into() });
        assert_eq!(device_icon(&dev.icon), ic::HEAD);
        assert_eq!(parse_devices("Device AA:BB:CC:DD:EE:FF Mijn muis\nnoise\n"), [("AA:BB:CC:DD:EE:FF".into(), "Mijn muis".into())]);
    }
}
