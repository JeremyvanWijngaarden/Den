//! Messages between den-compositor and its clients (the shell), one JSON object per line
//! over the Unix socket named in `$DEN_SOCKET`.
//!
//! The compositor sends a full [`State`] whenever something changes; clients send [`Command`]s.

use serde::{Deserialize, Serialize};

pub mod settings;

/// Environment variable the compositor sets for the programs it starts.
pub const SOCKET_ENV: &str = "DEN_SOCKET";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct State {
    pub workspaces: usize,
    pub active: usize,
    pub windows: Vec<WindowInfo>,
    #[serde(default)]
    pub screens: Vec<ScreenInfo>,
    /// Fades instead of movement, everywhere.
    #[serde(default)]
    pub reduce_motion: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ScreenInfo {
    /// Connector name, e.g. `eDP-1`.
    pub name: String,
    /// Mode in pixels and mHz.
    pub width: i32,
    pub height: i32,
    pub refresh: i32,
    pub scale: f64,
    /// The laptop's own panel.
    pub builtin: bool,
    /// Every mode the connector offers as (width, height, refresh mHz), deduped, highest first; empty when nested.
    #[serde(default)]
    pub modes: Vec<[i32; 3]>,
}

/// Scales den-settings offers, as in the design.
pub const SCALES: &[f64] = &[1.0, 1.25, 1.5, 2.0];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: u32,
    pub app_id: String,
    pub title: String,
    pub workspace: usize,
    pub focused: bool,
    #[serde(default)]
    pub minimized: bool,
    /// Maximised or fullscreen.
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// Switch to the window's workspace and focus it.
    Focus(u32),
    /// Switch to a workspace (0-based).
    Workspace(usize),
    /// Lock the session.
    Lock,
    /// End the session: Den quits and every app closes.
    Quit,
    /// Open or close the overview.
    Overview,
    /// The focused window: minimise, maximise or restore, close, move to a workspace (0-based).
    Minimize,
    Maximize,
    Close,
    MoveTo(usize),
    /// Press Ctrl+<key> in the focused window; one of `z x c v a` (the Wijzig menu).
    Ctrl(char),
    SetReduceMotion(bool),
    /// Render a screen at this scale (1.25 = 125%) and remember it.
    SetScale { screen: String, scale: f64 },
    /// Save a screenshot and copy it: of x, y, w, h (logical pixels) on the screen showing the shell's
    /// selection overlay, or of the whole screen under the pointer.
    Screenshot(Option<[i32; 4]>),
    /// Where each app's dock icon is: app_id and its x from the dock's centre (logical pixels), so a
    /// window opens from and minimises into its own icon.
    DockIcons(Vec<(String, i32)>),
    /// Read `settings.conf` (and `keyboard.conf`) again and apply what changed; den-settings sends this after saving.
    ReloadSettings,
}

/// Friendly names for apps Den knows by their Wayland app_id; shown in the bar, overview and Alt+Tab.
pub const APP_NAMES: &[(&str, &str)] = &[
    ("org.kde.dolphin", "Bestanden"),
    ("kitty", "Terminal"),
    ("google-chrome", "Browser"),
    ("thunderbird", "Mail"),
    ("systemsettings", "Instellingen"),
    ("dev.den.Settings", "Instellingen"),
];

/// Name for an app: the known name, else the app_id's last dotted part, capitalised.
pub fn app_name(app_id: &str) -> String {
    if let Some((_, name)) = APP_NAMES.iter().find(|(id, _)| *id == app_id) {
        return (*name).to_owned();
    }
    let last = app_id.rsplit('.').next().unwrap_or_default();
    let mut chars = last.chars();
    chars.next().map_or_else(|| "Den".to_owned(), |c| c.to_uppercase().chain(chars).collect())
}

impl State {
    pub fn focused(&self) -> Option<&WindowInfo> {
        self.windows.iter().find(|w| w.focused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_names() {
        assert_eq!(app_name("kitty"), "Terminal");
        assert_eq!(app_name("org.kde.dolphin"), "Bestanden");
        assert_eq!(app_name("org.gnome.Calculator"), "Calculator");
        assert_eq!(app_name("firefox"), "Firefox");
        assert_eq!(app_name(""), "Den");
    }

    #[test]
    fn wire_format() {
        assert_eq!(serde_json::to_string(&Command::Focus(3)).unwrap(), r#"{"focus":3}"#);
        assert_eq!(serde_json::from_str::<Command>(r#"{"workspace":1}"#).unwrap(), Command::Workspace(1));
        assert!(serde_json::from_str::<Command>(r#"{"reboot":1}"#).is_err());
        assert_eq!(serde_json::to_string(&Command::Ctrl('c')).unwrap(), r#"{"ctrl":"c"}"#);
        assert_eq!(serde_json::from_str::<Command>(r#""minimize""#).unwrap(), Command::Minimize);
        let set = Command::SetScale { screen: "eDP-1".into(), scale: 1.25 };
        assert_eq!(serde_json::to_string(&set).unwrap(), r#"{"set_scale":{"screen":"eDP-1","scale":1.25}}"#);
    }
}
