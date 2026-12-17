//! Keyboard layout. Den's own setting wins, so Den works the same without KDE:
//!
//! ```text
//! # ~/.config/den/keyboard.conf
//! layout = us
//! variant = intl
//! model = pc105
//! options = caps:escape
//! ```
//!
//! Without that file: the session's XKB_DEFAULT_* variables (KDE sets these), then the system
//! setting from `localectl set-x11-keymap`, then xkbcommon's default (US).

use std::path::PathBuf;

use smithay::input::keyboard::XkbConfig;

#[derive(Debug, Default, PartialEq)]
pub struct Layout {
    pub layout: String,
    pub variant: String,
    pub model: String,
    pub options: String,
}

/// Where `localectl set-x11-keymap` writes the system layout.
const SYSTEM_FILE: &str = "/etc/X11/xorg.conf.d/00-keyboard.conf";

pub fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("den/keyboard.conf"))
}

impl Layout {
    pub fn load() -> Self {
        if let Some(layout) = config_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| parse_den(&s)) {
            return layout;
        }
        if std::env::var_os("XKB_DEFAULT_LAYOUT").is_some() {
            return Self::default(); // empty fields: xkbcommon reads XKB_DEFAULT_* itself
        }
        std::fs::read_to_string(SYSTEM_FILE).ok().and_then(|s| parse_xorg(&s)).unwrap_or_default()
    }

    pub fn xkb(&self) -> XkbConfig<'_> {
        XkbConfig {
            layout: &self.layout,
            variant: &self.variant,
            model: &self.model,
            options: (!self.options.is_empty()).then(|| self.options.clone()),
            ..Default::default()
        }
    }

    /// The first layout's name, for display ("us" when xkbcommon picks it).
    pub fn name(&self) -> String {
        let env = std::env::var("XKB_DEFAULT_LAYOUT").unwrap_or_default();
        let all = if self.layout.is_empty() { env.as_str() } else { self.layout.as_str() };
        all.split(',').next().filter(|l| !l.is_empty()).unwrap_or("us").to_owned()
    }
}

/// `key = value` lines; `#` starts a comment. None without a layout.
fn parse_den(s: &str) -> Option<Layout> {
    let mut out = Layout::default();
    for line in s.lines().map(|l| l.split('#').next().unwrap_or_default()) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().to_owned();
        match key.trim() {
            "layout" => out.layout = value,
            "variant" => out.variant = value,
            "model" => out.model = value,
            "options" => out.options = value,
            other => tracing::warn!("keyboard.conf: unknown key {other:?}"),
        }
    }
    (!out.layout.is_empty()).then_some(out)
}

/// `Option "XkbLayout" "us"` lines from localed's xorg.conf snippet.
fn parse_xorg(s: &str) -> Option<Layout> {
    let mut out = Layout::default();
    for line in s.lines() {
        let quoted: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
        let [key, value] = quoted.as_slice() else { continue };
        let value = (*value).to_owned();
        match *key {
            "XkbLayout" => out.layout = value,
            "XkbVariant" => out.variant = value,
            "XkbModel" => out.model = value,
            "XkbOptions" => out.options = value,
            _ => {}
        }
    }
    (!out.layout.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_den_config() {
        let s = "# mine\nlayout = us,nl\nvariant= intl, \n options =caps:escape # comment\n";
        let l = parse_den(s).unwrap();
        assert_eq!((l.layout.as_str(), l.variant.as_str(), l.options.as_str()), ("us,nl", "intl,", "caps:escape"));
        assert_eq!(l.name(), "us");
        assert_eq!(parse_den("variant = intl\n"), None);
    }

    #[test]
    fn parses_localed_file() {
        let s = "Section \"InputClass\"\n  Identifier \"system-keyboard\"\n  Option \"XkbLayout\" \"de\"\n  Option \"XkbVariant\" \"\"\n  Option \"XkbModel\" \"pc105\"\nEndSection\n";
        let l = parse_xorg(s).unwrap();
        assert_eq!((l.layout.as_str(), l.variant.as_str(), l.model.as_str()), ("de", "", "pc105"));
    }
}
