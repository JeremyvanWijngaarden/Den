//! Messages between den-compositor and its clients (the shell), one JSON object per line
//! over the Unix socket named in `$DEN_SOCKET`.
//!
//! The compositor sends a full [`State`] whenever something changes; clients send [`Command`]s.

use serde::{Deserialize, Serialize};

/// Environment variable the compositor sets for the programs it starts.
pub const SOCKET_ENV: &str = "DEN_SOCKET";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct State {
    pub workspaces: usize,
    pub active: usize,
    pub windows: Vec<WindowInfo>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: u32,
    pub app_id: String,
    pub title: String,
    pub workspace: usize,
    pub focused: bool,
    #[serde(default)]
    pub minimized: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// Switch to the window's workspace and focus it.
    Focus(u32),
    /// Switch to a workspace (0-based).
    Workspace(usize),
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
    fn wire_format() {
        assert_eq!(serde_json::to_string(&Command::Focus(3)).unwrap(), r#"{"focus":3}"#);
        assert_eq!(serde_json::from_str::<Command>(r#"{"workspace":1}"#).unwrap(), Command::Workspace(1));
        assert!(serde_json::from_str::<Command>(r#"{"reboot":1}"#).is_err());
    }
}
