#!/bin/sh
# Builds Den and installs it as a session for the login screen. Run it as yourself from the
# repository root (`dist/install.sh`); it asks for sudo only for the copy step.
# Run it again after every change to update the installed session.
set -eu
cd "$(dirname "$0")/.."

# What Den calls on at run time; missing ones only cost that feature, so this warns and goes on.
missing=""
need() { command -v "$1" >/dev/null 2>&1 || [ -e "$1" ] || missing="$missing\n  $2"; }
need /usr/share/xdg-desktop-portal/portals/gtk.portal "xdg-desktop-portal-gtk  (portals, light or dark for apps)"
need gsettings "glib2 / gsettings-desktop-schemas  (dark mode for apps)"
need dbus-update-activation-environment "dbus  (portals find Den)"
need notify-send "libnotify  (screenshot notification)"
need xdg-user-dir "xdg-user-dirs  (screenshot folder)"
need wpctl "wireplumber  (volume)"
need brightnessctl "brightnessctl  (screen brightness)"
need kitty "kitty  (Super+Return terminal)"
need xwayland-satellite "xwayland-satellite  (X11 apps: JetBrains IDEs set to X11, Steam, ...)"
command -v ksecretd >/dev/null 2>&1 || command -v kwalletd6 >/dev/null 2>&1 || command -v gnome-keyring-daemon >/dev/null 2>&1 ||
    missing="$missing\n  gnome-keyring  (app passwords; without it Chrome and Electron apps store them under a public key)"
# gnome-keyring opens with the login password only when the login screen's PAM starts it.
if ! command -v ksecretd >/dev/null 2>&1 && command -v gnome-keyring-daemon >/dev/null 2>&1 &&
    ! grep -qs pam_gnome_keyring /etc/pam.d/* /usr/lib/pam.d/*; then
    missing="$missing\n  pam_gnome_keyring in your login screen's PAM file  (else the keyring asks for your password once per login)"
fi
[ -z "$missing" ] || printf "Den works without these, but misses what is in brackets:$missing\n\n"

cargo build --release

sudo install -Dm755 target/release/den-compositor target/release/den-shell target/release/den-settings target/release/den-files \
    dist/den-session -t /usr/local/bin/
sudo install -Dm644 dist/den.desktop /usr/share/wayland-sessions/den.desktop
sudo install -Dm644 dist/den-lock.pam /etc/pam.d/den-lock
sudo install -Dm644 dist/den-portals.conf /usr/share/xdg-desktop-portal/den-portals.conf
sudo install -Dm644 dist/den-session.target /usr/lib/systemd/user/den-session.target
systemctl --user daemon-reload  # so your user manager sees den-session.target now

echo "Den is installed. Log out and pick \"Den\" on the login screen."
