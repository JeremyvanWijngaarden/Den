//! Every page but Weergave and the network ones: Den's own settings (`settings.conf`, read by the
//! compositor and the shell) and the system's (PipeWire, fprintd, timedatectl, …).

use super::*;
use crate::net::{act, action_row, active_window, ask_password, cmd, info_row, live, status_row, step, toggle_row, Reload};
use den_ipc::settings::Settings;
use std::path::PathBuf;

// ---------- Den's settings ----------

thread_local! {
    static PREFS: RefCell<Settings> = RefCell::new(Settings::load());
    static LINK: RefCell<Option<Rc<Link>>> = const { RefCell::new(None) };
}

/// Done once per window: Den is told to re-read the file after each change.
pub fn init(link: Option<Rc<Link>>) {
    LINK.set(link);
}

pub fn pref<T>(f: impl FnOnce(&Settings) -> T) -> T {
    PREFS.with_borrow(f)
}

/// Change one key. The file is read again first, so a key the shell wrote meanwhile (Niet storen) is kept.
pub fn save(key: &str, value: impl ToString) {
    let mut s = Settings::load();
    s.set(key, value);
    if let Err(e) = s.save() {
        alert("De instelling is niet opgeslagen", &e.to_string());
    }
    PREFS.set(s);
    reload_den();
}

fn reload_den() {
    LINK.with_borrow(|l| if let Some(l) = l { l.send(&DenCommand::ReloadSettings) });
}

fn alert(message: &str, detail: &str) {
    gtk::AlertDialog::builder().message(message).detail(detail).build().show(active_window().as_ref());
}

/// Asks first; `f` runs only on the second button.
fn confirm(message: &str, detail: &str, yes: &str, f: impl FnOnce() + 'static) {
    let d = gtk::AlertDialog::builder().message(message).detail(detail).buttons(["Annuleren", yes]).cancel_button(0).default_button(0).build();
    d.choose(active_window().as_ref(), gtk::gio::Cancellable::NONE, move |r| if r == Ok(1) { f() });
}

/// Run a command off the main thread and forget it (volume, brightness: the control already shows the value).
fn quiet(args: Vec<String>) {
    drop(gtk::gio::spawn_blocking(move || {
        let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
        if let Err(e) = cmd(&args[0], &rest, None) {
            eprintln!("den-settings: {}: {e}", args[0]);
        }
    }));
}

fn sv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn prefs_only() -> Settings {
    Settings::load()
}

// ---------- controls ----------

fn hero(d: &str, fill: &str, title: &str, sub: &str) -> gtk::Widget {
    hero_card(d, fill, title, sub).upcast()
}

fn sec(title: Option<&str>, rows: Vec<gtk::Widget>) -> gtk::Widget {
    section(title, rows).upcast()
}

fn row_with(text: &str, sub: Option<&str>, control: impl IsA<gtk::Widget>) -> gtk::Widget {
    line(text, sub, None, false, Some(control.upcast())).upcast()
}

/// Puts the design's grey icon tile in front of a row's label.
fn with_icon(row: gtk::Widget, d: &str) -> gtk::Widget {
    if let Some(left) = row.first_child().and_downcast::<gtk::Box>() {
        left.prepend(&tile(d, "#5b6461", 26, 15, 7, 2.2));
    }
    row
}

fn dropdown(name: &str, labels: &[String], sel: usize, f: impl Fn(usize) + 'static) -> gtk::DropDown {
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let d = gtk::DropDown::from_strings(&labels);
    d.set_selected(sel as u32);
    d.update_property(&[gtk::accessible::Property::Label(name)]);
    if labels.len() > 15 {
        d.set_enable_search(true);
        d.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), gtk::Expression::NONE, "string")));
    }
    d.connect_selected_notify(move |d| f(d.selected() as usize));
    d
}

/// Segmented buttons; `f` gets the index of the one turned on.
fn seg(name: &str, labels: &[&str], sel: usize, f: impl Fn(usize) + 'static) -> gtk::Box {
    let seg = hbox(0, "seg");
    let f = Rc::new(f);
    let mut first: Option<gtk::ToggleButton> = None;
    for (i, o) in labels.iter().enumerate() {
        let tb = gtk::ToggleButton::builder().label(*o).active(i == sel).build();
        tb.set_group(first.as_ref());
        first.get_or_insert(tb.clone());
        let f = f.clone();
        tb.connect_toggled(move |b| if b.is_active() { f(i) });
        seg.append(&tb);
    }
    seg.update_property(&[gtk::accessible::Property::Label(name)]);
    seg
}

/// A thin slider that reports once the hand rests (150 ms), so a drag is not a stream of saves.
pub fn range(name: &str, min: f64, max: f64, step: f64, value: f64, f: impl Fn(f64) + 'static) -> gtk::Scale {
    let sc = gtk::Scale::with_range(Orientation::Horizontal, min, max, step);
    sc.set_value(value);
    sc.set_size_request(220, -1);
    sc.add_css_class("thin");
    sc.update_property(&[gtk::accessible::Property::Label(name)]);
    let f = Rc::new(f);
    let pending: Rc<Cell<Option<glib::SourceId>>> = Rc::default();
    sc.connect_value_changed(move |sc| {
        if let Some(id) = pending.take() {
            id.remove();
        }
        let (f, p, v) = (f.clone(), pending.clone(), sc.value());
        pending.set(Some(glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            p.set(None);
            f(v)
        })));
    });
    sc
}

fn p_toggle(text: &str, sub: Option<&str>, key: &str, default: bool) -> gtk::Widget {
    let key = key.to_owned();
    toggle_row(text, sub, pref(|s| s.bool(&key, default)), move |on| save(&key, on))
}

/// A dropdown over (value, label) pairs, saved under `key`; `then` runs after saving with the value.
fn p_choice_then(text: &str, key: &str, opts: Vec<(String, String)>, default: &str, then: impl Fn(&str) + 'static) -> gtk::Widget {
    let cur = pref(|s| s.str(key, default).to_owned());
    let sel = opts.iter().position(|(v, _)| *v == cur).unwrap_or(0);
    let labels: Vec<String> = opts.iter().map(|o| o.1.clone()).collect();
    let key = key.to_owned();
    let d = dropdown(text, &labels, sel, move |i| {
        save(&key, &opts[i].0);
        then(&opts[i].0);
    });
    row_with(text, None, d)
}

fn owned(opts: &[(&str, &str)]) -> Vec<(String, String)> {
    opts.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect()
}

fn p_choice(text: &str, key: &str, opts: &[(&str, &str)], default: &str) -> gtk::Widget {
    p_choice_then(text, key, owned(opts), default, |_| {})
}

fn p_seg(text: &str, key: &str, opts: &'static [(&'static str, &'static str)], default: &str) -> gtk::Widget {
    let cur = pref(|s| s.str(key, default).to_owned());
    let labels: Vec<&str> = opts.iter().map(|o| o.1).collect();
    let key = key.to_owned();
    let sel = opts.iter().position(|(v, _)| *v == cur).unwrap_or(0);
    row_with(text, None, seg(text, &labels, sel, move |i| save(&key, opts[i].0)))
}

fn p_slider(text: &str, key: &str, default: f64, min: f64, max: f64, step: f64) -> gtk::Widget {
    let key = key.to_owned();
    let value = pref(|s| s.num(&key, default, min, max));
    // Whole numbers stay whole in the file ("54", not "54.00000001").
    let round = move |v: f64| (v / step).round() * step;
    row_with(text, None, range(text, min, max, step, value, move |v| save(&key, format!("{}", (round(v) * 100.0).round() / 100.0))))
}

/// Apps that ever sent a notification, as the shell records them (`~/.cache/den/notify-apps`).
fn notify_apps() -> Vec<String> {
    let text = std::fs::read_to_string(glib::user_cache_dir().join("den/notify-apps")).unwrap_or_default();
    let mut apps: Vec<String> = text
        .lines()
        .map(str::trim)
        // A key holds the name, so names that would break a key line are left out.
        .filter(|a| !a.is_empty() && !a.contains(['=', '#']))
        .map(str::to_owned)
        .collect();
    apps.sort_by_key(|a| a.to_lowercase());
    apps.dedup();
    apps
}

// ---------- pages ----------

pub fn page(name: &str) -> gtk::ScrolledWindow {
    match name {
        "Meldingen" => live(|| (Settings::load(), notify_apps()), notify_render).0,
        "Geluid" => live(sound_fetch, sound_render).0,
        "Niet storen" => live(|| (Settings::load(), notify_apps()), dnd_render).0,
        "Algemeen" => live(general_fetch, general_render).0,
        "Bureaublad en dock" => live(prefs_only, dock_render).0,
        "Beeldschermen" => live(display_fetch, display_render).0,
        "Achtergrond" => live(prefs_only, wallpaper_render).0,
        "Vergrendelscherm" => live(|| (Settings::load(), fingers()), lock_render).0,
        "Privacy en beveiliging" => live(privacy_fetch, privacy_render).0,
        "Gebruikers" => live(users_fetch, users_render).0,
        "Toetsenbord" => live(kbd_fetch, kbd_render).0,
        "Muis en touchpad" => live(prefs_only, mouse_render).0,
        other => unreachable!("no page {other}"),
    }
}

// Meldingen

const PREVIEW: &[(&str, &str)] = &[("unlocked", "Na ontgrendelen"), ("always", "Altijd"), ("never", "Nooit")];
const NOTIFY: &[(&str, &str)] = &[("banner-sound", "Banners en geluid"), ("banner", "Banners"), ("list", "Alleen in meldingencentrum"), ("off", "Uit")];

fn notify_render((s, apps): (Settings, Vec<String>), _: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(s);
    let mut rows: Vec<gtk::Widget> = apps.iter().map(|a| p_choice(a, &format!("notify.app.{a}"), NOTIFY, "banner-sound")).collect();
    if rows.is_empty() {
        rows.push(info_row("Nog geen meldingen ontvangen", ""));
    }
    vec![
        hero(ic::BELL, "#c8423b", "Meldingen", "Kies hoe en wanneer apps je iets laten weten"),
        sec(None, vec![p_choice("Voorbeelden tonen", "notify.preview", PREVIEW, "unlocked"), p_toggle("Meldingen op vergrendelscherm", None, "notify.lock", true)]),
        sec(Some("Apps"), rows),
    ]
}

// Geluid

struct AudioDev {
    name: String,
    desc: String,
    /// Left and right, in percent.
    vol: (f64, f64),
}

struct Sound {
    prefs: Settings,
    sinks: Vec<AudioDev>,
    sources: Vec<AudioDev>,
    sink: String,
    source: String,
}

fn audio_devs(kind: &str) -> Vec<AudioDev> {
    let out = cmd("pactl", &["--format=json", "list", kind], None).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|d| !d["name"].as_str().unwrap_or_default().ends_with(".monitor"))
        .map(|d| {
            // serde_json keeps keys sorted: front-left before front-right; mono has one.
            let ch: Vec<f64> = d["volume"]
                .as_object()
                .map(|o| o.values().filter_map(|c| c["value_percent"].as_str()?.trim_end_matches('%').parse().ok()).collect())
                .unwrap_or_default();
            AudioDev {
                name: d["name"].as_str().unwrap_or_default().to_owned(),
                desc: d["description"].as_str().unwrap_or_default().to_owned(),
                vol: (ch.first().copied().unwrap_or(0.0), ch.last().copied().unwrap_or(0.0)),
            }
        })
        .collect()
}

fn sound_fetch() -> Sound {
    let get = |what| cmd("pactl", &[what], None).unwrap_or_default().trim().to_owned();
    Sound { prefs: Settings::load(), sinks: audio_devs("sinks"), sources: audio_devs("sources"), sink: get("get-default-sink"), source: get("get-default-source") }
}

/// (volume, balance 0–100 with 50 the middle) from left and right.
fn to_balance((l, r): (f64, f64)) -> (f64, f64) {
    let v = l.max(r);
    if v == 0.0 || l == r {
        (v, 50.0)
    } else if l > r {
        (v, 50.0 * r / l)
    } else {
        (v, 100.0 - 50.0 * l / r)
    }
}

fn from_balance(v: f64, b: f64) -> (f64, f64) {
    (v * ((100.0 - b) / 50.0).min(1.0), v * (b / 50.0).min(1.0))
}

/// Device, volume and (for output) balance rows of the default sink or source.
fn audio_rows(devs: &[AudioDev], current: &str, what: &'static str, reload: &Reload) -> Vec<gtk::Widget> {
    if devs.is_empty() {
        return vec![info_row("Apparaat", "Geen gevonden")];
    }
    let sel = devs.iter().position(|d| d.name == current).unwrap_or(0);
    let names: Vec<String> = devs.iter().map(|d| d.name.clone()).collect();
    let descs: Vec<String> = devs.iter().map(|d| d.desc.clone()).collect();
    let r = reload.clone();
    let set_default = if what == "sink" { "set-default-sink" } else { "set-default-source" };
    let mut rows = vec![row_with("Apparaat", None, dropdown("Apparaat", &descs, sel, move |i| act(vec![step("pactl", &[set_default, &names[i]])], None, &r)))];
    let state = Rc::new(Cell::new(to_balance(devs[sel].vol)));
    let target = if what == "sink" { "@DEFAULT_SINK@" } else { "@DEFAULT_SOURCE@" };
    let verb = if what == "sink" { "set-sink-volume" } else { "set-source-volume" };
    let apply = move |(v, b): (f64, f64)| {
        let (l, r) = from_balance(v, b);
        quiet(sv(&["pactl", verb, target, &format!("{}%", l.round()), &format!("{}%", r.round())]));
    };
    let (s, a) = (state.clone(), apply.clone());
    let name = if what == "sink" { "Volume" } else { "Invoerniveau" };
    rows.push(row_with(name, None, range(name, 0.0, 100.0, 1.0, state.get().0, move |v| {
        s.set((v, s.get().1));
        a(s.get());
    })));
    if what == "sink" {
        rows.push(row_with("Balans", None, range("Balans", 0.0, 100.0, 1.0, state.get().1, move |b| {
            state.set((state.get().0, b));
            apply(state.get());
        })));
    }
    rows
}

const ALERTS: &[(&str, &str)] = &[
    ("bell", "Bel"),
    ("message-new-instant", "Bericht"),
    ("dialog-information", "Informatie"),
    ("complete", "Voltooid"),
    ("window-attention", "Aandacht"),
];

fn sound_render(d: Sound, reload: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(d.prefs);
    let out = d.sinks.iter().find(|s| s.name == d.sink).map_or("Geen uitvoer", |s| s.desc.as_str());
    vec![
        hero(ic::SOUND, "#b8304f", "Geluid", out),
        sec(Some("Uitvoer"), audio_rows(&d.sinks, &d.sink, "sink", reload)),
        sec(Some("Invoer"), audio_rows(&d.sources, &d.source, "source", reload)),
        sec(Some("Systeemgeluiden"), vec![
            p_choice_then("Waarschuwingsgeluid", "sound.alert", owned(ALERTS), "bell", |s| quiet(sv(&["canberra-gtk-play", "-i", s]))),
            p_toggle("Geluid bij volume wijzigen", None, "sound.feedback", true),
            p_toggle("Opstartgeluid", None, "sound.startup", false),
        ]),
    ]
}

// Niet storen

fn half_hours() -> Vec<(String, String)> {
    (0..48).map(|i| format!("{:02}:{:02}", i / 2, i % 2 * 30)).map(|t| (t.clone(), t)).collect()
}

fn dnd_render((s, apps): (Settings, Vec<String>), _: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(s);
    let span = pref(|s| format!("{} – {}", s.str("dnd.from", "22:00"), s.str("dnd.to", "07:00")));
    let mut allowed: Vec<gtk::Widget> = apps.iter().map(|a| p_toggle(a, None, &format!("dnd.allow.{a}"), false)).collect();
    allowed.push(p_toggle("Herhaalde meldingen doorlaten", Some("Binnen 3 minuten van dezelfde app"), "dnd.repeat", false));
    vec![
        hero(ic::MOON, "#5b4bb0", "Niet storen", "Meldingen komen in het meldingencentrum, zonder banner of geluid"),
        sec(None, vec![p_toggle("Niet storen", None, "dnd", false)]),
        sec(Some("Automatisch aanzetten"), vec![
            p_toggle("Volgens schema", Some(&span), "dnd.schedule", false),
            p_choice_then("Van", "dnd.from", half_hours(), "22:00", |_| {}),
            p_choice_then("Tot", "dnd.to", half_hours(), "07:00", |_| {}),
            p_toggle("Bij volledig scherm", Some("Als het actieve venster gemaximaliseerd is"), "dnd.fullscreen", true),
        ]),
        sec(Some("Toegestaan"), allowed),
    ]
}

// Algemeen

struct General {
    prefs: Settings,
    host: String,
    kernel: String,
    storage: String,
    ntp: bool,
    zone: String,
    zones: Vec<String>,
    lang: String,
    formats: String,
    autostart: Vec<(PathBuf, String, bool)>,
}

fn autostart_dir() -> PathBuf {
    glib::user_config_dir().join("autostart")
}

/// (file, name, on) for each login item in ~/.config/autostart.
fn autostart() -> Vec<(PathBuf, String, bool)> {
    let mut items: Vec<_> = std::fs::read_dir(autostart_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            let name = text.lines().find_map(|l| l.strip_prefix("Name=")).map(str::to_owned).unwrap_or_else(|| p.file_stem().unwrap_or_default().to_string_lossy().into_owned());
            let on = !text.lines().any(|l| l.trim() == "Hidden=true");
            Some((p, name, on))
        })
        .collect();
    items.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    items
}

/// The desktop file with `Hidden=true` (off) or without it (on), right under `[Desktop Entry]`.
fn set_hidden(text: &str, hidden: bool) -> String {
    let mut out = String::new();
    for l in text.lines().filter(|l| !l.trim().starts_with("Hidden=")) {
        out += l;
        out.push('\n');
        if hidden && l.trim() == "[Desktop Entry]" {
            out += "Hidden=true\n";
        }
    }
    out
}

fn locale_name(code: &str) -> String {
    let base = code.split('.').next().unwrap_or(code);
    let name = match base {
        "nl_NL" => "Nederlands (Nederland)",
        "nl_BE" => "Nederlands (België)",
        "en_US" => "Engels (Verenigde Staten)",
        "en_GB" => "Engels (Verenigd Koninkrijk)",
        "de_DE" => "Duits (Duitsland)",
        "fr_FR" => "Frans (Frankrijk)",
        _ => base,
    };
    name.to_owned()
}

fn general_fetch() -> General {
    let td = cmd("timedatectl", &["show"], None).unwrap_or_default();
    let prop = |k: &str| td.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).unwrap_or_default().to_owned();
    let lc = cmd("localectl", &["status"], None).unwrap_or_default();
    let locale = |k: &str| lc.split_whitespace().find_map(|w| w.strip_prefix(k)?.strip_prefix('=')).map(str::to_owned);
    let lang = locale("LANG").unwrap_or_default();
    General {
        prefs: Settings::load(),
        host: glib::host_name().to_string(),
        kernel: std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_owned(),
        storage: output("df", &["-h", "--output=used,size", "/"])
            .and_then(|o| o.lines().nth(1).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" van ")))
            .unwrap_or_default(),
        ntp: prop("NTP") == "yes",
        zone: prop("Timezone"),
        zones: cmd("timedatectl", &["list-timezones"], None).unwrap_or_default().lines().map(str::to_owned).collect(),
        formats: locale("LC_TIME").unwrap_or_else(|| lang.clone()),
        lang,
        autostart: autostart(),
    }
}

fn has(prog: &str) -> bool {
    glib::find_program_in_path(prog).is_some()
}

fn general_render(d: General, reload: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(d.prefs);

    // Checking for updates takes seconds (network), so the row fills itself in.
    let updates = label("Controleren…", "value");
    let u = updates.clone();
    glib::spawn_future_local(async move {
        let n = gtk::gio::spawn_blocking(|| {
            let o = std::process::Command::new("checkupdates").output().ok()?;
            // checkupdates: 0 = updates listed, 2 = none, else it failed.
            match o.status.code() {
                Some(0) => Some(String::from_utf8_lossy(&o.stdout).lines().count()),
                Some(2) => Some(0),
                _ => None,
            }
        })
        .await
        .ok()
        .flatten();
        u.set_text(&match n {
            Some(0) => "Up-to-date".to_owned(),
            Some(1) => "1 update beschikbaar".to_owned(),
            Some(n) => format!("{n} updates beschikbaar"),
            None => "Onbekend".to_owned(),
        });
    });
    let mut update_rows = vec![line("Software-update", None, Some((ic::UPDATE, "#5b6461")), false, Some(updates.upcast())).upcast()];
    if has("kitty") && has("pacman") {
        update_rows.push(action_row("Nu bijwerken…", || {
            // pacman asks questions (conflicts, keys), so it gets a terminal.
            if let Err(e) = std::process::Command::new("kitty").args(["--title", "Software-update", "sudo", "pacman", "-Syu"]).spawn() {
                alert("Dat lukte niet", &e.to_string());
            }
        }));
    }

    let r = reload.clone();
    let zone_sel = d.zones.iter().position(|z| *z == d.zone).unwrap_or(0);
    let zones = d.zones.clone();
    let zone = dropdown("Tijdzone", &d.zones, zone_sel, move |i| act(vec![step("timedatectl", &["set-timezone", &zones[i]])], None, &r));
    let r = reload.clone();
    let time_rows = vec![
        toggle_row("Tijd automatisch instellen", None, d.ntp, move |on| act(vec![step("timedatectl", &["set-ntp", if on { "true" } else { "false" }])], None, &r)),
        line("Tijdzone", None, Some((ic::CLOCK, "#5b6461")), false, Some(zone.upcast())).upcast(),
    ];

    // shortcut: no "Den Welcome tonen" row yet; welcome.startup has no app to start until Den Welcome exists.
    let mut start_rows = Vec::new();
    for (path, name, on) in d.autostart {
        let r = reload.clone();
        start_rows.push(toggle_row(&name, None, on, move |on| {
            let result = std::fs::read_to_string(&path).and_then(|t| std::fs::write(&path, set_hidden(&t, !on)));
            if let Err(e) = result {
                alert("Dat lukte niet", &e.to_string());
                r();
            }
        }));
    }

    vec![
        hero(ic::GEAR, "#5b6461", "Algemeen", &format!("Den op {}", d.host)),
        sec(Some("Over"), vec![info_row("Naam", &d.host), info_row("Den-versie", env!("CARGO_PKG_VERSION")), info_row("Kernel", &d.kernel), info_row("Opslag", &d.storage)]),
        sec(None, update_rows),
        sec(Some("Datum en tijd"), time_rows),
        // shortcut: language and formats are shown only; changing them needs locale-gen as root, add it when someone needs it.
        sec(Some("Taal en regio"), vec![info_row("Taal", &locale_name(&d.lang)), info_row("Notaties", &locale_name(&d.formats))]),
        sec(Some("Opstarten"), if start_rows.is_empty() { vec![info_row("Geen opstartonderdelen", "")] } else { start_rows }),
    ]
}

// Bureaublad en dock

const POSITIONS: &[(&str, &str)] = &[("left", "Links"), ("bottom", "Onder"), ("right", "Rechts")];
const CLOCKS: &[(&str, &str)] = &[("day-date-time", "Dag, datum en tijd"), ("date-time", "Datum en tijd"), ("time", "Alleen tijd")];
const CORNER_ACTIONS: &[(&str, &str)] = &[("none", "Geen"), ("overview", "Overzicht"), ("launcher", "Launcher"), ("lock", "Vergrendelen")];

fn dock_render(s: Settings, _: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(s);
    let counts: Vec<(String, String)> = (1..=9).map(|n| (n.to_string(), n.to_string())).collect();
    let corner = |text, key, default| with_icon(p_choice(text, key, CORNER_ACTIONS, default), ic::CORNER);
    vec![
        sec(Some("Dock"), vec![
            p_slider("Grootte", "dock.size", 54.0, 32.0, 80.0, 1.0),
            p_toggle("Vergroten bij aanwijzen", None, "dock.magnify", true),
            p_seg("Positie", "dock.position", POSITIONS, "bottom"),
            p_toggle("Dock automatisch verbergen", None, "dock.autohide", false),
            p_toggle("Bolletje onder geopende apps", None, "dock.dots", true),
            p_toggle("Recente apps tonen", Some("Geopende apps die niet in het dock staan"), "dock.recent", false),
        ]),
        sec(Some("Bovenbalk"), vec![
            p_toggle("Bovenbalk automatisch verbergen", None, "bar.autohide", false),
            p_toggle("Werkruimtes tonen", None, "bar.workspaces", true),
            p_choice("Klok", "bar.clock", CLOCKS, "day-date-time"),
        ]),
        sec(Some("Werkruimtes"), vec![p_choice_then("Aantal werkruimtes", "workspaces.count", counts, "4", |_| {})]),
        sec(Some("Actieve hoeken"), vec![
            corner("Linksboven", "corner.top_left", "none"),
            corner("Rechtsboven", "corner.top_right", "overview"),
            corner("Linksonder", "corner.bottom_left", "none"),
            corner("Rechtsonder", "corner.bottom_right", "none"),
        ]),
    ]
}

// Beeldschermen

struct Displays {
    prefs: Settings,
    /// Backlight in percent, when there is one.
    backlight: Option<f64>,
}

fn display_fetch() -> Displays {
    // brightnessctl -m: device,class,current,percent,max
    let backlight = cmd("brightnessctl", &["-m", "-c", "backlight"], None)
        .ok()
        .and_then(|o| o.lines().next()?.split(',').nth(3)?.trim_end_matches('%').parse().ok());
    Displays { prefs: Settings::load(), backlight }
}

fn hz(mhz: i32) -> String {
    format!("{} Hz", (mhz as f64 / 1000.0).round())
}

/// Resolution and refresh rows for one screen, from the modes Den reports.
fn mode_rows(s: &ScreenInfo) -> Vec<gtk::Widget> {
    let key = format!("display.{}.mode", s.name);
    let mut sizes: Vec<(i32, i32)> = s.modes.iter().map(|m| (m[0], m[1])).collect();
    sizes.dedup();
    if sizes.is_empty() {
        return vec![info_row("Resolutie", &format!("{} × {}", s.width, s.height)), info_row("Vernieuwingsfrequentie", &hz(s.refresh))];
    }
    let labels: Vec<String> = sizes.iter().map(|(w, h)| format!("{w} × {h}")).collect();
    let sel = sizes.iter().position(|&(w, h)| (w, h) == (s.width, s.height)).unwrap_or(0);
    let k = key.clone();
    let size = dropdown("Resolutie", &labels, sel, move |i| save(&k, format!("{}x{}", sizes[i].0, sizes[i].1)));
    let rates: Vec<i32> = s.modes.iter().filter(|m| (m[0], m[1]) == (s.width, s.height)).map(|m| m[2]).collect();
    let labels: Vec<String> = rates.iter().map(|&r| hz(r)).collect();
    let sel = rates.iter().position(|&r| r == s.refresh).unwrap_or(0);
    let (w, h) = (s.width, s.height);
    let rate = dropdown("Vernieuwingsfrequentie", &labels, sel, move |i| save(&key, format!("{w}x{h}@{}", rates[i])));
    vec![row_with("Resolutie", None, size), row_with("Vernieuwingsfrequentie", None, rate)]
}

fn display_render(d: Displays, _: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(d.prefs);
    let screens = LINK.with_borrow(|l| l.as_ref().map(|l| l.screens.clone())).unwrap_or_default();
    let mut out = Vec::new();
    if screens.is_empty() {
        out.push(hero(ic::DISPLAY, "#2f78b5", "Beeldschermen", "Open Instellingen binnen Den om schermen in te stellen"));
    } else {
        out.push(sec(None, vec![live_displays(&screens).upcast()]));
    }
    for s in &screens {
        let mut rows = mode_rows(s);
        let labels: Vec<&str> = scale_labels().to_vec();
        let name = s.name.clone();
        rows.push(row_with("Schaal", None, seg("Schaal", &labels, nearest_scale(s.scale), move |i| {
            LINK.with_borrow(|l| if let Some(l) = l { l.send(&DenCommand::SetScale { screen: name.clone(), scale: den_ipc::SCALES[i] }) });
        })));
        if s.builtin && let Some(b) = d.backlight {
            rows.push(row_with("Helderheid", None, range("Helderheid", 1.0, 100.0, 1.0, b, |v| quiet(sv(&["brightnessctl", "-q", "-c", "backlight", "set", &format!("{}%", v.round())])))));
        }
        out.push(sec(Some(screen_title(s)), rows));
    }
    if screens.is_empty() && let Some(b) = d.backlight {
        out.push(sec(None, vec![row_with("Helderheid", None, range("Helderheid", 1.0, 100.0, 1.0, b, |v| quiet(sv(&["brightnessctl", "-q", "-c", "backlight", "set", &format!("{}%", v.round())]))))]));
    }
    out.push(sec(None, vec![
        p_toggle("Nachtlicht", Some("Warmere kleuren van 20:00 tot 07:00"), "display.nightlight", false),
        p_toggle("Variabele vernieuwingsfrequentie", None, "display.vrr", false),
    ]));
    out
}

// Achtergrond

const ROTATE: &[(&str, &str)] = &[("never", "Nooit"), ("hourly", "Elk uur"), ("daily", "Elke dag")];

/// A built-in wallpaper's id ("den") and its accent (upper-right glow).
fn wall_id(i: usize) -> String {
    WALLS[i].0.to_lowercase()
}

fn accent_from_wallpaper() {
    let wall = pref(|s| s.str("wallpaper", "den").to_owned());
    if let Some(i) = (0..WALLS.len()).find(|&i| wall_id(i) == wall) {
        save("appearance.accent", WALLS[i].3);
    }
}

fn wallpaper_render(s: Settings, reload: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(s);
    let current = pref(|s| s.str("wallpaper", "den").to_owned());
    let grid = gtk::Grid::builder().column_spacing(12).column_homogeneous(true).build();
    grid.add_css_class("walls");
    let buttons: Vec<gtk::Button> = WALLS
        .iter()
        .enumerate()
        .map(|(i, (name, ..))| {
            let b = button(&gtk::Box::new(Orientation::Horizontal, 0), name, "wall");
            b.add_css_class(&format!("wall-{i}"));
            if wall_id(i) == current {
                b.add_css_class("selected");
            }
            grid.attach(&b, i as i32, 0, 1, 1);
            b
        })
        .collect();
    let r = reload.clone();
    select_on_click(&buttons, move |i| {
        save("wallpaper", wall_id(i));
        if pref(|s| s.bool("wallpaper.accent", false)) {
            accent_from_wallpaper();
        }
        r();
    });

    let mut pick_rows = Vec::new();
    if current.starts_with('/') {
        let name = std::path::Path::new(&current).file_name().unwrap_or_default().to_string_lossy().into_owned();
        pick_rows.push(info_row("Eigen afbeelding", &name));
    }
    let r = reload.clone();
    pick_rows.push(action_row("Kies een afbeelding…", move || {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Afbeeldingen"));
        filter.add_mime_type("image/*");
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder().title("Kies een achtergrond").filters(&filters).build();
        let r = r.clone();
        dialog.open(active_window().as_ref(), gtk::gio::Cancellable::NONE, move |f| {
            if let Some(path) = f.ok().and_then(|f| f.path()) {
                save("wallpaper", path.to_string_lossy());
                r();
            }
        });
    }));

    let accent = toggle_row("Accentkleur uit achtergrond halen", None, pref(|s| s.bool("wallpaper.accent", false)), |on| {
        save("wallpaper.accent", on);
        if on {
            accent_from_wallpaper();
        }
    });
    vec![
        sec(None, vec![grid.upcast()]),
        sec(None, pick_rows),
        sec(None, vec![
            accent,
            p_choice("Wisselen", "wallpaper.rotate", ROTATE, "never"),
            p_toggle("Achtergrond ook op vergrendelscherm", None, "wallpaper.lock", true),
            p_toggle("Vervagen in overzicht", None, "wallpaper.overview_blur", true),
        ]),
    ]
}

// Vergrendelscherm (and the fingerprint rows Privacy shares)

const SCREEN_OFF: &[(&str, &str)] = &[
    ("1", "Na 1 minuut"),
    ("2", "Na 2 minuten"),
    ("5", "Na 5 minuten"),
    ("10", "Na 10 minuten"),
    ("15", "Na 15 minuten"),
    ("30", "Na 30 minuten"),
    ("0", "Nooit"),
];
const LOCK_AFTER: &[(&str, &str)] = &[("0", "Direct"), ("30", "Na 30 seconden"), ("60", "Na 1 minuut"), ("300", "Na 5 minuten"), ("-1", "Nooit")];
const FINGERS: &[&str] = &["right-index-finger", "left-index-finger", "right-middle-finger", "left-middle-finger", "right-thumb", "left-thumb"];

/// fprintd: is there a reader, and which fingers are enrolled.
#[derive(Default)]
struct Fingers {
    reader: bool,
    enrolled: Vec<String>,
}

fn parse_fingers(text: &str) -> Fingers {
    Fingers {
        reader: text.contains("Using device"),
        // " - #0: right-index-finger"
        enrolled: text.lines().filter_map(|l| l.trim().strip_prefix("- #")?.split_once(": ").map(|(_, f)| f.trim().to_owned())).collect(),
    }
}

fn fingers() -> Fingers {
    cmd("fprintd-list", &[glib::user_name().to_str().unwrap_or_default()], None).map(|t| parse_fingers(&t)).unwrap_or_default()
}

fn finger_rows(f: &Fingers, reload: &Reload) -> Vec<gtk::Widget> {
    if !f.reader {
        return vec![status_row("Vingerafdruk", None, Some((ic::FINGER, "#c8423b")), "Geen lezer gevonden", false).upcast()];
    }
    let n = f.enrolled.len();
    let value = match n {
        0 => "Geen".to_owned(),
        1 => "1 vinger".to_owned(),
        n => format!("{n} vingers"),
    };
    let mut rows = vec![status_row("Vingerafdruk", None, Some((ic::FINGER, "#c8423b")), &value, n > 0).upcast()];
    if let Some(next) = FINGERS.iter().find(|f2| !f.enrolled.iter().any(|e| e == *f2)) {
        let r = reload.clone();
        rows.push(action_row("Vinger toevoegen…", move || {
            alert("Leg je vinger op de lezer", "Til hem op en leg hem opnieuw neer, tot de lezer genoeg heeft gezien.");
            act(vec![step("fprintd-enroll", &["-f", next])], None, &r);
        }));
    }
    if n > 0 {
        let r = reload.clone();
        rows.push(action_row("Vingerafdrukken wissen…", move || {
            let r = r.clone();
            confirm("Vingerafdrukken wissen?", "Ontgrendelen kan daarna alleen met je wachtwoord.", "Wissen", move || {
                act(vec![step("fprintd-delete", &[glib::user_name().to_str().unwrap_or_default()])], None, &r)
            });
        }));
    }
    rows
}

fn lock_render((s, f): (Settings, Fingers), reload: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(s);
    let mut fp = finger_rows(&f, reload);
    if f.reader {
        fp.push(p_toggle("Ontgrendelen met vingerafdruk", None, "lock.fingerprint", false));
    }
    vec![
        hero(ic::LOCK, "#1d2321", "Vergrendelscherm", "Wat je ziet voordat je ontgrendelt"),
        sec(None, vec![p_choice("Scherm uit bij inactiviteit", "idle.screen_off", SCREEN_OFF, "10"), p_choice("Vergrendelen na scherm uit", "idle.lock", LOCK_AFTER, "0")]),
        sec(Some("Tonen"), vec![
            p_toggle("Grote klok", None, "lock.clock", true),
            p_toggle("Mediabediening", None, "lock.media", true),
            p_toggle("Meldingen", None, "lock.notifications", true),
            p_toggle("Gebruikersnaam en foto", None, "lock.user", true),
        ]),
        sec(None, fp),
    ]
}

// Privacy en beveiliging

struct Privacy {
    camera: Vec<String>,
    mic: Vec<String>,
    location: bool,
    encrypted: bool,
    sudo_finger: bool,
    fingers: Fingers,
}

/// Programs that have a camera (/dev/video*) open.
fn camera_users() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|p| p.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter(|p| {
            std::fs::read_dir(p.path().join("fd"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|t| t.to_string_lossy().starts_with("/dev/video")))
        })
        .filter_map(|p| Some(std::fs::read_to_string(p.path().join("comm")).ok()?.trim().to_owned()))
        .collect();
    out.sort();
    out.dedup();
    out
}

fn mic_users() -> Vec<String> {
    let out = cmd("pactl", &["--format=json", "list", "source-outputs"], None).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    let mut apps: Vec<String> = v.as_array().into_iter().flatten().filter_map(|o| Some(o["properties"]["application.name"].as_str()?.to_owned())).collect();
    apps.sort();
    apps.dedup();
    apps
}

fn sudo_has_finger(pam: &str) -> bool {
    pam.lines().any(|l| !l.trim_start().starts_with('#') && l.contains("pam_fprintd.so"))
}

fn privacy_fetch() -> Privacy {
    Privacy {
        camera: camera_users(),
        mic: mic_users(),
        location: cmd("pgrep", &["-x", "geoclue"], None).is_ok(),
        encrypted: cmd("lsblk", &["-no", "TYPE"], None).is_ok_and(|t| t.lines().any(|l| l.trim() == "crypt")),
        sudo_finger: std::fs::read_to_string("/etc/pam.d/sudo").is_ok_and(|t| sudo_has_finger(&t)),
        fingers: fingers(),
    }
}

fn in_use(apps: &[String]) -> (String, bool) {
    if apps.is_empty() { ("Niet in gebruik".to_owned(), false) } else { (format!("In gebruik door {}", apps.join(", ")), true) }
}

fn privacy_render(d: Privacy, reload: &Reload) -> Vec<gtk::Widget> {
    let (cam, cam_on) = in_use(&d.camera);
    let (mic, mic_on) = in_use(&d.mic);
    let mut security = finger_rows(&d.fingers, reload);
    security.push(status_row("Schijfversleuteling", Some("LUKS"), Some((ic::DISK, "#5b6461")), if d.encrypted { "Aan" } else { "Uit" }, d.encrypted).upcast());
    if d.fingers.reader {
        let r = reload.clone();
        security.push(toggle_row("sudo bevestigen met vingerafdruk", None, d.sudo_finger, move |on| {
            // The fingerprint goes first and is "sufficient": no finger, then the password as before.
            let edit = if on { "1a auth sufficient pam_fprintd.so" } else { "/pam_fprintd\\.so/d" };
            act(vec![step("pkexec", &["sed", "-i", edit, "/etc/pam.d/sudo"])], None, &r);
        }));
    }
    vec![
        hero(ic::SHIELD, "#2f78b5", "Privacy en beveiliging", "Zie wie je camera en microfoon gebruikt"),
        // shortcut: shows who uses camera, microphone and location now; per-app permissions need the portal permission store (Flatpak apps only), add when apps come as Flatpaks.
        sec(Some("Nu in gebruik"), vec![
            status_row("Camera", None, Some((ic::CAM, "#5b6461")), &cam, cam_on).upcast(),
            status_row("Microfoon", None, Some((ic::MIC, "#c25a26")), &mic, mic_on).upcast(),
            status_row("Locatievoorzieningen", None, Some((ic::PIN, "#2f78b5")), if d.location { "Aan" } else { "Uit" }, d.location).upcast(),
        ]),
        sec(Some("Beveiliging"), security),
    ]
}

// Gebruikers

struct Users {
    me: String,
    /// (login, full name, admin)
    list: Vec<(String, String, bool)>,
    autologin: Option<String>,
}

const LOGIN_CONF: &str = "/etc/plasmalogin.conf";

fn users_fetch() -> Users {
    let passwd = cmd("getent", &["passwd"], None).unwrap_or_default();
    let list = passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            let shell = f.get(6)?;
            ((1000..60000).contains(&uid) && !shell.ends_with("nologin") && !shell.ends_with("false")).then_some(())?;
            let full = f[4].split(',').next().unwrap_or_default();
            let admin = cmd("id", &["-nG", f[0]], None).is_ok_and(|g| g.split_whitespace().any(|g| g == "wheel"));
            Some((f[0].to_owned(), if full.is_empty() { f[0] } else { full }.to_owned(), admin))
        })
        .collect();
    let conf = std::fs::read_to_string(LOGIN_CONF).unwrap_or_default();
    let autologin = conf.lines().find_map(|l| l.trim().strip_prefix("User=")).filter(|u| !u.is_empty()).map(str::to_owned);
    Users { me: glib::user_name().to_string_lossy().into_owned(), list, autologin }
}

/// A login name useradd accepts and that is safe on a command line.
fn valid_login(name: &str) -> bool {
    let mut c = name.chars();
    c.next().is_some_and(|f| f.is_ascii_lowercase() || f == '_')
        && name.len() <= 32
        && c.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
}

fn users_render(d: Users, reload: &Reload) -> Vec<gtk::Widget> {
    let mut rows: Vec<gtk::Widget> = Vec::new();
    for (login, full, admin) in &d.list {
        let me = *login == d.me;
        let role = if *admin { "Beheerder" } else { "Standaard" };
        let row = user_row(full, &if me { format!("{role} · jij") } else { format!("{role} · {login}") });
        let change = row.last_child().and_downcast::<gtk::Button>().expect("user_row ends in a button");
        change.set_child(Some(&label("Wachtwoord wijzigen…", "")));
        let (login, r) = (login.clone(), reload.clone());
        change.connect_clicked(move |_| {
            let (login, r) = (login.clone(), r.clone());
            ask_password(&format!("Nieuw wachtwoord voor {login}"), None, "Wijzigen", move |_, pw| {
                if pw.is_empty() {
                    return alert("Geen wachtwoord", "Vul een wachtwoord in.");
                }
                act(vec![step("pkexec", &["chpasswd"])], Some(format!("{login}:{pw}\n")), &r);
            });
        });
        rows.push(row.upcast());
    }
    let r = reload.clone();
    let add = action_row("Gebruiker toevoegen…", move || {
        let r = r.clone();
        ask_password("Nieuwe gebruiker", Some("Gebruikersnaam (kleine letters)"), "Toevoegen", move |login, pw| {
            if !valid_login(&login) {
                return alert("Ongeldige gebruikersnaam", "Gebruik kleine letters, cijfers, - en _, en begin met een letter.");
            }
            if pw.is_empty() {
                return alert("Geen wachtwoord", "Vul een wachtwoord in.");
            }
            // One pkexec prompt for both; the name is an argument, never part of the script.
            let script = r#"useradd -m -- "$1" && chpasswd"#;
            act(vec![step("pkexec", &["sh", "-c", script, "sh", &login])], Some(format!("{login}:{pw}\n")), &r);
        });
    });
    let r = reload.clone();
    let me = d.me.clone();
    let auto = toggle_row("Automatisch inloggen", Some(&format!("Als {} in Den", d.me)), d.autologin.as_deref() == Some(&d.me), move |on| {
        // shortcut: edits an existing [Autologin] section of plasmalogin.conf; other login managers are not handled.
        let mut args = vec!["sed".to_owned(), "-i".into(), "-e".into(), "/^User=/d".into()];
        if on {
            args.extend(["-e".into(), "/^Session=/d".into(), "-e".into(), format!("/^\\[Autologin\\]/a User={me}\\nSession=den")]);
        }
        args.push(LOGIN_CONF.into());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        act(vec![step("pkexec", &args)], None, &r);
    });
    vec![sec(None, rows), sec(None, vec![add]), sec(Some("Inloggen"), vec![auto])]
}

// Toetsenbord

/// (layout, variant, name)
const LAYOUTS: &[(&str, &str, &str)] = &[
    ("us", "", "VS"),
    ("us", "intl", "VS internationaal"),
    ("nl", "", "Nederlands"),
    ("be", "", "Belgisch"),
    ("de", "", "Duits"),
    ("fr", "", "Frans"),
    ("gb", "", "Brits"),
];
const STYLES: &[(&str, &str)] = &[("mac", "macOS"), ("pc", "Windows/Linux")];

struct Kbd {
    prefs: Settings,
    /// keyboard.conf with layout and variant filled in from the system when it has none.
    conf: Settings,
    /// (device, level, max)
    light: Option<(String, f64, f64)>,
}

fn kbd_path() -> Option<PathBuf> {
    den_ipc::settings::path().map(|p| p.with_file_name("keyboard.conf"))
}

fn kbd_fetch() -> Kbd {
    let mut conf = kbd_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Settings::parse(&t)).unwrap_or_default();
    if conf.str("layout", "").is_empty() {
        let lc = cmd("localectl", &["status"], None).unwrap_or_default();
        let sys = |k: &str| lc.lines().find_map(|l| l.trim().strip_prefix(k)).map(|v| v.trim().to_owned());
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        conf.set("layout", env("XKB_DEFAULT_LAYOUT").or_else(|| sys("X11 Layout:")).unwrap_or_else(|| "us".into()));
        conf.set("variant", env("XKB_DEFAULT_VARIANT").or_else(|| sys("X11 Variant:")).unwrap_or_default());
    }
    let light = std::fs::read_dir("/sys/class/leds").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.contains("kbd_backlight")).and_then(|dev| {
        let o = cmd("brightnessctl", &["-m", "-d", &dev], None).ok()?;
        let f: Vec<&str> = o.lines().next()?.split(',').collect();
        Some((dev, f.get(2)?.parse().ok()?, f.get(4)?.parse().ok()?))
    });
    Kbd { prefs: Settings::load(), conf, light }
}

/// Change keyboard.conf (written whole, layout always in it, so Den uses it) and tell Den.
fn save_kbd(conf: &Rc<RefCell<Settings>>, f: impl FnOnce(&mut Settings)) {
    f(&mut conf.borrow_mut());
    let result = kbd_path().ok_or_else(|| std::io::Error::other("no HOME")).and_then(|p| {
        std::fs::create_dir_all(p.parent().expect("has a parent"))?;
        std::fs::write(p, conf.borrow().to_text())
    });
    if let Err(e) = result {
        alert("De instelling is niet opgeslagen", &e.to_string());
    }
    reload_den();
}

fn with_option(options: &str, opt: &str, on: bool) -> String {
    let mut all: Vec<&str> = options.split(',').map(str::trim).filter(|o| !o.is_empty() && *o != opt).collect();
    if on {
        all.push(opt);
    }
    all.join(",")
}

fn kbd_render(d: Kbd, _: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(d.prefs);
    let conf = Rc::new(RefCell::new(d.conf));
    let (layout, variant) = {
        let c = conf.borrow();
        (c.str("layout", "us").to_owned(), c.str("variant", "").to_owned())
    };
    let mut layouts: Vec<(String, String, String)> = LAYOUTS.iter().map(|(l, v, n)| (l.to_string(), v.to_string(), n.to_string())).collect();
    if !layouts.iter().any(|(l, v, _)| *l == layout && *v == variant) {
        let name = if variant.is_empty() { layout.clone() } else { format!("{layout} ({variant})") };
        layouts.insert(0, (layout.clone(), variant.clone(), name));
    }
    let sel = layouts.iter().position(|(l, v, _)| *l == layout && *v == variant).unwrap_or(0);
    let names: Vec<String> = layouts.iter().map(|l| l.2.clone()).collect();
    let c = conf.clone();
    let source = dropdown("Invoerbron", &names, sel, move |i| {
        let (l, v, _) = layouts[i].clone();
        save_kbd(&c, |s| {
            s.set("layout", l);
            s.set("variant", v);
        });
    });
    let caps = conf.borrow().str("options", "").split(',').any(|o| o.trim() == "caps:escape");
    let c = conf.clone();
    let caps = toggle_row("Caps Lock werkt als Escape", None, caps, move |on| {
        save_kbd(&c, |s| {
            let opts = with_option(s.str("options", ""), "caps:escape", on);
            s.set("options", opts);
        })
    });

    let mut rows = vec![
        sec(Some("Sneltoetsen"), vec![p_seg("Stijl", "keyboard.style", STYLES, "mac"), caps]),
        sec(Some("Typen"), vec![
            p_slider("Herhaalsnelheid", "keyboard.repeat_rate", 25.0, 1.0, 60.0, 1.0),
            p_slider("Vertraging voor herhalen", "keyboard.repeat_delay", 600.0, 150.0, 1000.0, 10.0),
            line("Invoerbron", None, Some((ic::LANG, "#5b6461")), false, Some(source.upcast())).upcast(),
        ]),
    ];
    if let Some((dev, level, max)) = d.light {
        rows.push(sec(None, vec![row_with("Toetsenbordverlichting", None, range("Toetsenbordverlichting", 0.0, max, 1.0, level, move |v| {
            quiet(sv(&["brightnessctl", "-q", "-d", &dev, "set", &format!("{}", v.round())]))
        }))]));
    }
    rows
}

// Muis en touchpad

const RIGHT_CLICK: &[(&str, &str)] = &[("two-finger", "Klik met twee vingers"), ("corner", "Klik rechtsonder")];
const GESTURE_ACTIONS: &[(&str, &str)] = &[("overview", "Overzicht"), ("workspace", "Wissel werkruimte"), ("launcher", "Launcher"), ("none", "Niets")];

fn mouse_render(s: Settings, _: &Reload) -> Vec<gtk::Widget> {
    PREFS.set(s);
    let gesture = |text, key, default| with_icon(p_choice(text, key, GESTURE_ACTIONS, default), ic::GESTURE);
    vec![
        sec(Some("Aanwijzen en klikken"), vec![
            p_slider("Snelheid", "pointer.speed", 0.0, -1.0, 1.0, 0.05),
            p_toggle("Natuurlijk scrollen", None, "pointer.natural_scroll", true),
            p_toggle("Tik om te klikken", None, "touchpad.tap", true),
            p_choice("Rechtermuisknop", "touchpad.right_click", RIGHT_CLICK, "two-finger"),
        ]),
        sec(Some("Gebaren"), vec![
            gesture("Drie vingers omhoog", "gesture.swipe3_up", "overview"),
            gesture("Drie vingers opzij", "gesture.swipe3_side", "workspace"),
            gesture("Knijpen met vier vingers", "gesture.pinch4", "launcher"),
        ]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balance_round_trip() {
        assert_eq!(to_balance((40.0, 40.0)), (40.0, 50.0));
        assert_eq!(to_balance((40.0, 20.0)), (40.0, 25.0));
        assert_eq!(from_balance(40.0, 25.0), (40.0, 20.0));
        assert_eq!(from_balance(40.0, 75.0), (20.0, 40.0));
        assert_eq!(to_balance((0.0, 0.0)), (0.0, 50.0));
    }

    #[test]
    fn fingerprint_list() {
        let f = parse_fingers("found 1 devices\nDevice at /x\nUsing device /x\nFingerprints for user a on Goodix (press):\n - #0: right-index-finger\n - #1: left-thumb\n");
        assert!(f.reader);
        assert_eq!(f.enrolled, ["right-index-finger", "left-thumb"]);
        assert!(parse_fingers("found 1 devices\nUsing device /x\nUser a has no fingers enrolled for Goodix.\n").enrolled.is_empty());
        assert!(!parse_fingers("found 0 devices\n").reader);
    }

    #[test]
    fn autostart_hidden() {
        let t = "[Desktop Entry]\nName=X\nHidden=false\n[Desktop Action a]\nName=Y\n";
        assert_eq!(set_hidden(t, true), "[Desktop Entry]\nHidden=true\nName=X\n[Desktop Action a]\nName=Y\n");
        assert_eq!(set_hidden(&set_hidden(t, true), false), "[Desktop Entry]\nName=X\n[Desktop Action a]\nName=Y\n");
    }

    #[test]
    fn logins_and_options() {
        assert!(valid_login("anna") && valid_login("_svc-1"));
        assert!(!valid_login("") && !valid_login("Anna") && !valid_login("-x") && !valid_login("a b") && !valid_login("a;rm"));
        assert_eq!(with_option("grp:alt,caps:escape", "caps:escape", false), "grp:alt");
        assert_eq!(with_option("", "caps:escape", true), "caps:escape");
        assert!(sudo_has_finger("#%PAM-1.0\nauth sufficient pam_fprintd.so # x\n"));
        assert!(!sudo_has_finger("#auth sufficient pam_fprintd.so\n"));
    }
}
