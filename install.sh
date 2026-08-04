#!/usr/bin/env bash
# smooly — install from a checkout. Builds, installs to ~/.local, and starts the
# user service. Nothing here needs root except adding you to the `input` group,
# and it will tell you rather than doing it behind your back.
set -euo pipefail

BIN="${HOME}/.local/bin"
UNITS="${HOME}/.config/systemd/user"
CONF="${HOME}/.config/smooly"
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

say() { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31m==>\033[0m %s\n' "$*" >&2; exit 1; }

command -v cargo >/dev/null || die "cargo not found — pacman -S rust"

if ! id -nG | tr ' ' '\n' | grep -qx input; then
  warn "you are not in the 'input' group; smoolyd cannot read /dev/input without it."
  warn "run:  sudo usermod -aG input $USER   then log out and back in."
fi
[[ -w /dev/uinput ]] || warn "/dev/uinput is not writable — see packaging/99-smooly-uinput.rules"

say "building (release)"
cargo build --release --manifest-path "$REPO/Cargo.toml"

say "installing to $BIN"
mkdir -p "$BIN" "$UNITS" "$CONF"
install -m755 "$REPO/target/release/smoolyd" "$BIN/smoolyd"
install -m755 "$REPO/target/release/smoolyctl" "$BIN/smoolyctl"
install -m755 "$REPO/target/release/smooly" "$BIN/smooly"

say "installing the desktop entry"
APPS="${HOME}/.local/share/applications"
ICONS="${HOME}/.local/share/icons/hicolor/scalable/apps"
mkdir -p "$APPS" "$ICONS"
install -m644 "$REPO/packaging/com.broisnischal.Smooly.desktop" "$APPS/"
install -m644 "$REPO/packaging/com.broisnischal.Smooly.svg" "$ICONS/"
command -v update-desktop-database >/dev/null && update-desktop-database -q "$APPS" || true
command -v gtk4-update-icon-cache >/dev/null && \
  gtk4-update-icon-cache -qtf "${HOME}/.local/share/icons/hicolor" 2>/dev/null || true

if [[ ! -e "$CONF/config.toml" ]]; then
  say "writing a starter config to $CONF/config.toml"
  install -m644 "$REPO/config.example.toml" "$CONF/config.toml"
else
  say "keeping your existing $CONF/config.toml"
fi

say "installing the user service"
sed "s|/usr/bin/smoolyd|$BIN/smoolyd|; s|/usr/bin/smoolyctl|$BIN/smoolyctl|" \
  "$REPO/packaging/smooly.service" > "$UNITS/smooly.service"
systemctl --user daemon-reload
systemctl --user enable --now smooly.service

say "done. smoolyctl status"
sleep 1
"$BIN/smoolyctl" status || true

cat <<'EOF'

Settings live in the app: run `smooly`, or find it in the launcher.

A settings window wants to float. Add this to hyprland.conf:

    windowrule = float on,      match:class ^(com\.broisnischal\.Smooly)$
    windowrule = size 820 900,  match:class ^(com\.broisnischal\.Smooly)$
    windowrule = center on,     match:class ^(com\.broisnischal\.Smooly)$

One thing worth knowing: your mice now reach Hyprland as "smooly virtual pointer",
so any per-device input block keyed to the old name no longer applies to them.
Put your settings in the global input {} block, or add:

    device {
      name = smooly-virtual-pointer
      sensitivity = 0
      accel_profile = flat
    }

EOF
