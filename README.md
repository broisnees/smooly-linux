> [!IMPORTANT]
> **This repository is archived. smooly for Linux now lives in the main smooly repo:
> [github.com/panelab/smooly](https://github.com/panelab/smooly)**, one app for Linux,
> Windows and macOS that is maintained and released there. Download the latest Linux
> AppImage from [its releases](https://github.com/panelab/smooly/releases); your settings
> from this version are imported on first run.

# smooly for Linux

**Momentum scrolling and mouse gestures for Hyprland.** A user-space daemon that
grabs your mouse at the evdev layer, runs its wheel through the same hybrid
cruise→drag physics as [smooly for Windows](https://github.com/panelab/smooly)
and other mouse utilities, and re-emits it
high-resolution on a virtual pointer.

No root. No kernel module. No compositor patch.

```
smooly-linux/
├── crates/smoolyd         the daemon
├── crates/smooly-gui      the settings app (GTK4 / libadwaita)
├── crates/smoolyctl       the CLI
├── crates/smooly-config   the config model both sides share
└── packaging/             systemd unit, desktop entry, udev rule, PKGBUILD
```

---

## Why this exists

Most of what the Windows build does, Linux already does better, and this project
deliberately does **not** reimplement it:

| | on Linux |
|---|---|
| Pointer speed, acceleration | `input { sensitivity, accel_profile = flat }` in `hyprland.conf` |
| Cursor themes and sizes | XCursor — `hyprctl setcursor`, `XCURSOR_THEME` |
| Touchpad kinetic scrolling | libinput, correctly, since forever |

What is genuinely missing is **momentum on a wheel mouse**. The projects that exist
([momentum_mouse](https://github.com/AshMartian/momentum_mouse),
[smooth-scroll-linux](https://github.com/Wayne6530/smooth-scroll-linux),
[SmoothScroll](https://github.com/quangtruong2003/SmoothScroll)) animate a detent
along a fixed easing curve. That is the thing an easing curve can never get right: a
timed animation lands on a mark, and your hand can feel the mark. Real momentum has
an asymptotic tail.

So one detent becomes

```
v'(t) = -a · v(t)^b
```

after a short constant-speed cruise, with the split chosen per detent so the two
phases land exactly on the owed distance. Sustained scrolling keeps accelerating from
the speed already on the axis instead of restarting; a direction change resets it
instantly. The constants transfer between platforms without conversion, because `REL_WHEEL_HI_RES` uses the same 120 units per
detent that Windows uses for `WHEEL_DELTA`.

And shake-to-locate, which nothing on wlroots has.

## Install

```sh
git clone https://github.com/broisnischal/smooly-linux
cd smooly-linux
./install.sh
```

You need to be in the `input` group (`sudo usermod -aG input $USER`, then log out).
That is the whole privilege requirement — the daemon runs as you, which is what lets
it talk to Wayland and Hyprland at all.

Arch users can build the package instead:

```sh
cd packaging && makepkg -si
systemctl --user enable --now smooly
```

### Window rules

A settings window wants to float. This is the Hyprland 0.50+ rule syntax (`match:`
prefixes, and a value on the boolean rules); older versions want `windowrulev2`:

```
windowrule = float on,      match:class ^(com\.broisnischal\.Smooly)$
windowrule = size 820 900,  match:class ^(com\.broisnischal\.Smooly)$
windowrule = center on,     match:class ^(com\.broisnischal\.Smooly)$
```

### One thing to change in `hyprland.conf`

Your mice now reach Hyprland as `smooly-virtual-pointer`, so a `device { name = ... }`
block keyed to the old name no longer applies. Move those settings to the global
`input {}` block, or:

```
device {
  name = smooly-virtual-pointer
  sensitivity = 0
  accel_profile = flat
}
```

If you had `natural_scroll = true` there, pick **one** place to invert — Hyprland or
`scroll.natural` — not both.

## Configure

Run **`smooly`** (or find it in the launcher) for the settings app: five pages —
Scrolling, Buttons, Shake, Apps, Status — with a pause button in the header bar that
hands your mouse straight back at any time. It picks up your Omarchy accent colour
from the active theme.

The app is a front end to the file, not an alternative to it. It edits
`~/.config/smooly/config.toml` with `toml_edit`, so only the keys you actually touch
get rewritten and every comment survives, then asks the daemon to reload. Edit the
file by hand, edit it in the app, or both.

`~/.config/smooly/config.toml`, hot-reloaded with `smoolyctl reload`. Every option is
documented in [`config.example.toml`](config.example.toml). The short version:

```toml
[scroll]
smoothness = "high"        # off · low · medium · high · very-high · buttery
speed = "medium"
accel = "medium"           # builds with *sustained* scrolling, so a flick can't overshoot
ctrl = "native"            # Ctrl+wheel keeps zooming, and passes through unsmoothed

[shake]
enabled = true
effect = "halo"            # halo · zoom · cursor-size

[exclude]
classes = ["gamescope", "steam_app_*"]

[[button]]
on = "back"
click = "back"
hold = "copy"
drag = "gesture"
gestures = { up = "overview", left = "workspace-left", right = "workspace-right" }
```

A config that fails to parse is **rejected and the running one kept** — a typo can't
leave you with an unsmoothed mouse mid-sentence.

```sh
smooly               # the settings app
smoolyctl status     # what it's doing, what's focused, what's grabbed
smoolyctl toggle     # pause/resume; paused means fully native input
smoolyctl reload
smoolyd --list-devices
smoolyd --try-shake  # play the shake effect once — does the overlay work here?
```

## What each feature actually does here

**Scrolling.** Momentum, speed, acceleration, natural direction, tilt wheel,
Shift+wheel → sideways, and per-modifier Ctrl/Alt behaviour (native / turbo /
precise / sideways). Emitted as `REL_WHEEL_HI_RES` with a legacy `REL_WHEEL` on every
whole detent, the way `hid-input` does it for real hi-res mice — so GTK, Qt, Firefox,
Chromium and Electron get the smooth stream, and anything that only ever learned
about whole detents still scrolls.

**Buttons.** Middle, back and forward are mappable; the primary and secondary
buttons deliberately are not, so no config can lock you out of your desktop. Each
gets click / double / triple / hold, plus wheel-while-held and drag-while-held. A
button whose *only* mapping is a click fires on the **press** rather than the
release — there is nothing else it could still become, so waiting only makes it late.
That rule is most of why a remap feels instant.

**Two things work better here than on Windows.** Because the daemon owns the device,
`drag = "precision"` slows the pointer by scaling raw deltas instead of poking a
system-wide setting and hoping to restore it; and `drag = "pan"` freezes the pointer
by simply declining to forward the motion.

**Shake to locate.** Wiggle the mouse and a soft ring lights up over everything on a
`wlr-layer-shell` overlay, then fades. macOS grows the pointer itself; no Wayland
client is allowed to do that, so this does the same job honestly. Two fallbacks if
you'd rather not have an overlay: `effect = "zoom"` animates Hyprland's own
`cursor:zoom_factor`, `effect = "cursor-size"` swaps the cursor theme up a size.

**Per-app exclusion.** Below the compositor there is no such thing as "the focused
window", so the daemon subscribes to Hyprland's event socket and is told. Excluded
classes get their raw hardware wheel back, untouched.

## Limits, honestly

- **Hyprland-specific** for exclusion, the window actions, and the halo's pointer
  position. Everything else — scrolling, buttons, gestures — works on any compositor,
  or on a bare TTY.
- **Grab conflicts.** Only one process can hold `EVIOCGRAB` on a device.
  input-remapper, interception-tools and friends will fight over it; use `[devices]`
  to split them up.
- **Text typing assumes a US layout.** An evdev-level daemon emits key codes, not
  characters; there is no layout to consult below the compositor. Non-mapping
  characters are skipped rather than typed wrong.
- **No hand cursor for `drag = "grab"`.** Cursor shape belongs to the client.
- **Hotplug is a 2-second poll**, not udev. Plug a mouse in, wait a beat.

## Development

```sh
cargo test                              # 35 unit tests: physics, config, gestures, rendering
cargo test --release -- --ignored       # 3 end-to-end: uinput in, smoothed stream out
```

The daemon needs no system libraries — the evdev crate is pure Rust and
`/dev/uinput` is opened at runtime, not linked against. Only the settings app has
build dependencies: GTK 4.12+ and libadwaita 1.4+ (`gtk4 libadwaita` on Arch,
`libgtk-4-dev libadwaita-1-dev` on Debian and Ubuntu).

The end-to-end test creates a synthetic mouse, injects exactly one detent and reads
what comes out of the virtual pointer. On this machine that is 32 emissions totalling
150 units with a decelerating tail — a glide, not a jump. That is the test worth
keeping green; the physics is only as good as what actually reaches the screen.

`smooly-config` is a crate of its own for one reason: the daemon reads what the GUI
writes, so a value the app can produce and the parser rejects would be a bug nobody
notices until runtime. Its round-trip tests walk every enum variant and every action,
render each to its config token, and parse it back.

## Licence

MIT.
