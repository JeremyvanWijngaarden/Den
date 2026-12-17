#!/bin/sh
# Builds Den and installs it as a session for the login screen. Run it as yourself from the
# repository root (`dist/install.sh`); it asks for sudo only for the copy step.
# Run it again after every change to update the installed session.
set -eu
cd "$(dirname "$0")/.."

cargo build --release

sudo install -Dm755 target/release/den-compositor target/release/den-shell target/release/den-settings \
    dist/den-session -t /usr/local/bin/
sudo install -Dm644 dist/den.desktop /usr/share/wayland-sessions/den.desktop
sudo install -Dm644 dist/den-lock.pam /etc/pam.d/den-lock

echo "Den is installed. Log out and pick \"Den\" on the login screen."
