//! `~/.config/smooly/config.toml` — the whole user surface of the daemon.
//!
//! Everything that is already native on Linux (cursor themes, pointer speed,
//! acceleration profile) is deliberately *not* here: that belongs in
//! `hyprland.conf`'s `input {}` block. This file only covers what nothing else
//! on the system does.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::{fs, path::PathBuf, str::FromStr};

pub fn default_path() -> PathBuf {
    if let Ok(p) = std::env::var("SMOOLY_CONFIG") {
        return PathBuf::from(p);
    }
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config")
        });
    base.join("smooly").join("config.toml")
}

// ---------------------------------------------------------------- levels

/// Each level carries three things: the index the physics tables are keyed by, the
/// kebab-case name written to TOML, and the label the GUI shows. Keeping them in one
/// place is what stops the three drifting apart.
macro_rules! level_enum {
    ($name:ident { $($variant:ident = $idx:expr, $key:expr, $label:expr);* $(;)? }, default $def:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $name { $($variant),* }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),*];
            pub fn idx(self) -> usize { match self { $(Self::$variant => $idx),* } }
            pub fn key(self) -> &'static str { match self { $(Self::$variant => $key),* } }
            pub fn label(self) -> &'static str { match self { $(Self::$variant => $label),* } }
            /// Index into `ALL`, i.e. the row a dropdown should select.
            pub fn position(self) -> u32 {
                Self::ALL.iter().position(|v| *v == self).unwrap_or(0) as u32
            }
            pub fn from_position(i: u32) -> Self {
                *Self::ALL.get(i as usize).unwrap_or(&Self::$def)
            }
        }
        impl Default for $name { fn default() -> Self { Self::$def } }
    };
}

level_enum!(Smoothness {
    Off = 0, "off", "Off";
    Low = 1, "low", "Low";
    Medium = 2, "medium", "Medium";
    High = 3, "high", "High";
    VeryHigh = 4, "very-high", "Very high";
    Buttery = 5, "buttery", "Buttery";
}, default High);
level_enum!(Speed {
    Low = 0, "low", "Low";
    Medium = 1, "medium", "Medium";
    High = 2, "high", "High";
}, default Medium);
level_enum!(Accel {
    Off = 0, "off", "Off";
    Low = 1, "low", "Low";
    Medium = 2, "medium", "Medium";
    High = 3, "high", "High";
}, default Medium);
level_enum!(HSpeed {
    Slow = 0, "slow", "Slow";
    Medium = 1, "medium", "Medium";
    Fast = 2, "fast", "Fast";
}, default Medium);

/// What holding a modifier does to the wheel. `Native` leaves the modifier's own
/// meaning intact — Ctrl+wheel keeps zooming — because overriding it by default
/// would break muscle memory, and smoothing a zoom turns one step into a dozen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ModAction {
    #[default]
    Native,
    /// Scroll far.
    Turbo,
    /// Scroll slowly.
    Precise,
    /// Scroll sideways.
    Sideways,
}

// ---------------------------------------------------------------- actions

/// One thing a button trigger can do. Parsed from a string so the config stays flat:
/// bare names for the built-ins, `keys:`/`text:`/`exec:` for the parameterised ones.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Action {
    #[default]
    None,
    /// Keep the button's native meaning.
    Default,
    Middle,
    Copy,
    Paste,
    Back,
    Forward,
    /// Press a key combo, e.g. `keys:CTRL+SHIFT+T`.
    Keys(String),
    /// Type a literal string, e.g. `text:nischal.dahal@aitc.ai`.
    Text(String),
    /// Run a shell command, e.g. `exec:hyprctl dispatch togglefloating`.
    Exec(String),
    WorkspaceLeft,
    WorkspaceRight,
    Overview,
    ShowDesktop,
    NextTrack,
    PrevTrack,
    PlayPause,
    VolumeUp,
    VolumeDown,
    Mute,
}

impl Action {
    pub fn is_none(&self) -> bool {
        matches!(self, Action::None)
    }
}

impl FromStr for Action {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        if let Some(rest) = s.strip_prefix("keys:") {
            return Ok(Action::Keys(rest.trim().to_string()));
        }
        if let Some(rest) = s.strip_prefix("text:") {
            return Ok(Action::Text(rest.to_string()));
        }
        if let Some(rest) = s.strip_prefix("exec:") {
            return Ok(Action::Exec(rest.trim().to_string()));
        }
        Ok(match s.to_ascii_lowercase().replace('_', "-").as_str() {
            "none" | "" => Action::None,
            "default" => Action::Default,
            "middle" | "middle-click" => Action::Middle,
            "copy" => Action::Copy,
            "paste" => Action::Paste,
            "back" => Action::Back,
            "forward" => Action::Forward,
            "workspace-left" => Action::WorkspaceLeft,
            "workspace-right" => Action::WorkspaceRight,
            "overview" => Action::Overview,
            "show-desktop" => Action::ShowDesktop,
            "next-track" => Action::NextTrack,
            "prev-track" | "previous-track" => Action::PrevTrack,
            "play-pause" => Action::PlayPause,
            "volume-up" => Action::VolumeUp,
            "volume-down" => Action::VolumeDown,
            "mute" => Action::Mute,
            other => bail!(
                "unknown action {other:?} — expected one of none/default/middle/copy/paste/back/\
                 forward/workspace-left/workspace-right/overview/show-desktop/next-track/\
                 prev-track/play-pause/volume-up/volume-down/mute, or a keys:/text:/exec: form"
            ),
        })
    }
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// What the wheel does while a mapped button is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ScrollAction {
    #[default]
    None,
    Horizontal,
    Zoom,
    /// Swift scroll — same direction, four times the distance.
    Fast,
}

/// What dragging does while a mapped button is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DragAction {
    #[default]
    None,
    /// Drag to pan the page; the pointer is frozen in place.
    Pan,
    /// Same, but the pointer travels with your hand.
    Grab,
    /// Horizontal drag switches workspace.
    Workspace,
    /// Horizontal drag goes back / forward.
    Navigate,
    /// Slow the pointer while held.
    Precision,
    /// A flick in one of four directions fires that direction's action.
    Gesture,
}

/// Which physical button a mapping applies to. The primary and secondary buttons are
/// deliberately not mappable — you can never lock yourself out of your own desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Button {
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Gestures {
    pub up: Action,
    pub down: Action,
    pub left: Action,
    pub right: Action,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ButtonMap {
    pub on: Button,
    pub click: Action,
    pub double: Action,
    pub triple: Action,
    pub hold: Action,
    pub scroll: ScrollAction,
    pub drag: DragAction,
    pub gestures: Gestures,
}

impl Default for ButtonMap {
    fn default() -> Self {
        ButtonMap {
            on: Button::Middle,
            click: Action::Default,
            double: Action::None,
            triple: Action::None,
            hold: Action::None,
            scroll: ScrollAction::None,
            drag: DragAction::None,
            gestures: Gestures::default(),
        }
    }
}

impl ButtonMap {
    /// Does anything at all besides a plain click hang off this button? If not, the
    /// click can fire on the *press* instead of waiting to see what else it becomes.
    pub fn has_deferred_trigger(&self) -> bool {
        !self.double.is_none()
            || !self.triple.is_none()
            || !self.hold.is_none()
            || self.drag != DragAction::None
            || self.scroll != ScrollAction::None
    }
    /// Does this mapping justify swallowing the physical button at all?
    pub fn is_active(&self) -> bool {
        !matches!(self.click, Action::None | Action::Default) || self.has_deferred_trigger()
    }
    pub fn max_click_level(&self) -> u8 {
        if !self.triple.is_none() {
            3
        } else if !self.double.is_none() {
            2
        } else {
            1
        }
    }
}

// ---------------------------------------------------------------- sections

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Scroll {
    pub smoothness: Smoothness,
    pub speed: Speed,
    pub accel: Accel,
    /// Natural (reversed) vertical direction.
    pub natural: bool,
    /// Smooth the horizontal (tilt) wheel too.
    pub horizontal: bool,
    /// Shift + vertical wheel scrolls sideways.
    pub shift_horizontal: bool,
    pub horizontal_speed: HSpeed,
    pub ctrl: ModAction,
    pub alt: ModAction,
}

impl Default for Scroll {
    fn default() -> Self {
        Scroll {
            smoothness: Smoothness::default(),
            speed: Speed::default(),
            accel: Accel::default(),
            natural: false,
            horizontal: true,
            shift_horizontal: true,
            horizontal_speed: HSpeed::default(),
            ctrl: ModAction::Native,
            alt: ModAction::Native,
        }
    }
}

/// How the pointer is highlighted when you shake it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ShakeEffect {
    /// A soft ring drawn over everything on a wlr-layer-shell surface.
    #[default]
    Halo,
    /// Animate Hyprland's own `cursor:zoom_factor` (no overlay surface at all).
    Zoom,
    /// Swap to a big cursor size via `hyprctl setcursor`, then back.
    CursorSize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Shake {
    pub enabled: bool,
    pub effect: ShakeEffect,
    /// How much bigger the highlight gets.
    pub factor: f64,
    /// Pixels of horizontal travel that count as a move.
    pub min_dx: i32,
    /// Direction flips must land within this window (ms).
    pub window_ms: u64,
    /// Direction flips needed to trigger.
    pub min_reversals: usize,
    /// Stay big this long after the last wiggle (ms).
    pub hold_ms: u64,
    /// Cursor theme name used by the `cursor-size` effect (empty = leave alone).
    pub cursor_theme: String,
}

impl Default for Shake {
    fn default() -> Self {
        Shake {
            enabled: true,
            effect: ShakeEffect::default(),
            factor: 2.9,
            min_dx: 6,
            window_ms: 600,
            min_reversals: 3,
            hold_ms: 900,
            cursor_theme: String::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Pointer {
    /// Pointer speed multiplier while a `precision` button is held.
    pub precision_factor: f64,
}

impl Default for Pointer {
    fn default() -> Self {
        Pointer {
            precision_factor: 0.35,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Exclude {
    /// Hyprland window classes smooly leaves completely alone — no smoothing, no
    /// remaps. Games and anything with its own raw-input handling want the untouched
    /// hardware wheel. Supports a trailing `*`, e.g. `steam_app_*`.
    pub classes: Vec<String>,
}

impl Exclude {
    pub fn matches(&self, class: &str) -> bool {
        self.classes.iter().any(|pat| match pat.strip_suffix('*') {
            Some(prefix) => class.starts_with(prefix),
            None => class.eq_ignore_ascii_case(pat),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Devices {
    /// Only grab devices whose evdev name contains one of these (empty = every mouse).
    pub include: Vec<String>,
    /// Never grab devices whose evdev name contains one of these.
    pub ignore: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub enabled: bool,
    pub scroll: Scroll,
    pub shake: Shake,
    pub pointer: Pointer,
    pub exclude: Exclude,
    pub devices: Devices,
    #[serde(rename = "button")]
    pub buttons: Vec<ButtonMap>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            scroll: Scroll::default(),
            shake: Shake::default(),
            pointer: Pointer::default(),
            exclude: Exclude::default(),
            devices: Devices::default(),
            buttons: Vec::new(),
        }
    }
}

impl Config {
    /// Load from disk. A missing file is not an error — the defaults are the
    /// intended out-of-the-box experience.
    pub fn load(path: &PathBuf) -> Result<Config> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        let mut seen = Vec::new();
        for b in &self.buttons {
            if seen.contains(&b.on) {
                bail!("button {:?} is mapped twice", b.on);
            }
            seen.push(b.on);
        }
        if !(0.05..=1.0).contains(&self.pointer.precision_factor) {
            bail!("pointer.precision_factor must be between 0.05 and 1.0");
        }
        if !(1.0..=8.0).contains(&self.shake.factor) {
            bail!("shake.factor must be between 1.0 and 8.0");
        }
        Ok(())
    }

    pub fn map_for(&self, btn: Button) -> Option<&ButtonMap> {
        self.buttons.iter().find(|m| m.on == btn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse_from_an_empty_file() {
        let c: Config = toml::from_str("").unwrap();
        assert!(c.enabled);
        assert_eq!(c.scroll.smoothness, Smoothness::High);
        assert_eq!(
            c.scroll.ctrl,
            ModAction::Native,
            "Ctrl+wheel must stay native by default"
        );
    }

    #[test]
    fn a_full_config_round_trips() {
        let c: Config = toml::from_str(
            r#"
            [scroll]
            smoothness = "buttery"
            natural = true
            ctrl = "sideways"

            [exclude]
            classes = ["gamescope", "steam_app_*"]

            [[button]]
            on = "back"
            click = "back"
            hold = "keys:CTRL+SHIFT+T"
            drag = "gesture"
            gestures = { up = "overview", left = "back", right = "forward" }
            "#,
        )
        .unwrap();
        assert_eq!(c.scroll.smoothness, Smoothness::Buttery);
        assert!(c.scroll.natural);
        assert_eq!(c.scroll.ctrl, ModAction::Sideways);
        assert!(c.exclude.matches("steam_app_730"));
        assert!(c.exclude.matches("GameScope"));
        assert!(!c.exclude.matches("firefox"));
        let b = c.map_for(Button::Back).unwrap();
        assert_eq!(b.hold, Action::Keys("CTRL+SHIFT+T".into()));
        assert_eq!(b.gestures.up, Action::Overview);
        assert_eq!(b.max_click_level(), 1);
    }

    #[test]
    fn a_click_only_button_fires_on_press() {
        let b = ButtonMap {
            click: Action::Middle,
            ..Default::default()
        };
        assert!(!b.has_deferred_trigger());
        let b2 = ButtonMap {
            click: Action::Middle,
            hold: Action::Copy,
            ..Default::default()
        };
        assert!(b2.has_deferred_trigger());
    }

    #[test]
    fn a_duplicate_button_is_rejected() {
        let err =
            toml::from_str::<Config>("[[button]]\non = \"middle\"\n[[button]]\non = \"middle\"\n")
                .unwrap()
                .validate()
                .unwrap_err();
        assert!(err.to_string().contains("mapped twice"));
    }

    #[test]
    fn an_unknown_action_names_itself() {
        let err = "nonsense".parse::<Action>().unwrap_err().to_string();
        assert!(err.contains("nonsense"), "{err}");
    }
}

// ------------------------------------------------- writing the model back out
//
// The GUI edits the same file a human does, so every value needs to render back
// to the exact token the parser accepts. `key()` is that token; `label()` is what
// a dropdown shows.

/// Generates `ALL`, `key`, `label`, `position` and `from_position` for the small
/// closed enums the GUI presents as dropdowns.
macro_rules! choice_enum {
    ($name:ident, $default:ident, { $($variant:ident => $key:expr, $label:expr);* $(;)? }) => {
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),*];
            pub fn key(self) -> &'static str { match self { $(Self::$variant => $key),* } }
            pub fn label(self) -> &'static str { match self { $(Self::$variant => $label),* } }
            pub fn position(self) -> u32 {
                Self::ALL.iter().position(|v| *v == self).unwrap_or(0) as u32
            }
            pub fn from_position(i: u32) -> Self {
                *Self::ALL.get(i as usize).unwrap_or(&Self::$default)
            }
        }
    };
}

choice_enum!(ModAction, Native, {
    Native => "native", "Native — the app decides";
    Turbo => "turbo", "Turbo — scroll far";
    Precise => "precise", "Precise — scroll slowly";
    Sideways => "sideways", "Scroll sideways";
});

choice_enum!(ScrollAction, None, {
    None => "none", "Nothing";
    Horizontal => "horizontal", "Scroll sideways";
    Zoom => "zoom", "Zoom";
    Fast => "fast", "Fast scroll";
});

choice_enum!(DragAction, None, {
    None => "none", "Nothing";
    Pan => "pan", "Pan the page (pointer stays put)";
    Grab => "grab", "Grab and drag (pointer follows)";
    Workspace => "workspace", "Switch workspace";
    Navigate => "navigate", "Back / forward";
    Precision => "precision", "Slow the pointer";
    Gesture => "gesture", "Flick gestures";
});

choice_enum!(Button, Middle, {
    Middle => "middle", "Middle button";
    Back => "back", "Back (thumb)";
    Forward => "forward", "Forward (thumb)";
});

choice_enum!(ShakeEffect, Halo, {
    Halo => "halo", "Halo ring over everything";
    Zoom => "zoom", "Magnify the screen";
    CursorSize => "cursor-size", "Grow the cursor theme";
});

impl Action {
    /// The exact string this action is written as in the config file.
    pub fn key(&self) -> String {
        match self {
            Action::Keys(s) => format!("keys:{s}"),
            Action::Text(s) => format!("text:{s}"),
            Action::Exec(s) => format!("exec:{s}"),
            other => other.preset_key().unwrap_or("none").to_string(),
        }
    }

    fn preset_key(&self) -> Option<&'static str> {
        Some(match self {
            Action::None => "none",
            Action::Default => "default",
            Action::Middle => "middle",
            Action::Copy => "copy",
            Action::Paste => "paste",
            Action::Back => "back",
            Action::Forward => "forward",
            Action::WorkspaceLeft => "workspace-left",
            Action::WorkspaceRight => "workspace-right",
            Action::Overview => "overview",
            Action::ShowDesktop => "show-desktop",
            Action::NextTrack => "next-track",
            Action::PrevTrack => "prev-track",
            Action::PlayPause => "play-pause",
            Action::VolumeUp => "volume-up",
            Action::VolumeDown => "volume-down",
            Action::Mute => "mute",
            Action::Keys(_) | Action::Text(_) | Action::Exec(_) => return None,
        })
    }

    /// Is this one of the fixed choices, or something the user typed?
    pub fn is_custom(&self) -> bool {
        self.preset_key().is_none()
    }

    /// The dropdown, in order. Custom actions are offered as a final entry that
    /// reveals a text field rather than as sixteen more rows nobody reads.
    pub const PRESETS: &'static [(Action, &'static str)] = &[
        (Action::None, "Do nothing"),
        (Action::Default, "Keep it native"),
        (Action::Middle, "Middle click"),
        (Action::Back, "Back"),
        (Action::Forward, "Forward"),
        (Action::Copy, "Copy"),
        (Action::Paste, "Paste"),
        (Action::WorkspaceLeft, "Workspace left"),
        (Action::WorkspaceRight, "Workspace right"),
        (Action::Overview, "Overview"),
        (Action::ShowDesktop, "Show desktop"),
        (Action::PlayPause, "Play / pause"),
        (Action::NextTrack, "Next track"),
        (Action::PrevTrack, "Previous track"),
        (Action::VolumeUp, "Volume up"),
        (Action::VolumeDown, "Volume down"),
        (Action::Mute, "Mute"),
    ];

    pub fn labels() -> Vec<&'static str> {
        Self::PRESETS
            .iter()
            .map(|(_, l)| *l)
            .chain(std::iter::once("Custom…"))
            .collect()
    }

    /// Row this action selects in the dropdown; the last row means "custom".
    pub fn position(&self) -> u32 {
        Self::PRESETS
            .iter()
            .position(|(a, _)| a == self)
            .unwrap_or(Self::PRESETS.len()) as u32
    }

    pub fn from_position(i: u32) -> Option<Action> {
        Self::PRESETS.get(i as usize).map(|(a, _)| a.clone())
    }
}

#[cfg(test)]
mod round_trip {
    use super::*;

    /// A bare scalar is not a TOML document, so round-trips go through a one-key one.
    fn parse<T: serde::de::DeserializeOwned>(key: &str) -> T {
        #[derive(Deserialize)]
        struct Wrapper<T> {
            v: T,
        }
        toml::from_str::<Wrapper<T>>(&format!("v = \"{key}\""))
            .unwrap_or_else(|e| panic!("{key:?} is not a token the parser accepts: {e}"))
            .v
    }

    #[test]
    fn every_level_writes_a_token_it_can_read_back() {
        for s in Smoothness::ALL {
            assert_eq!(parse::<Smoothness>(s.key()), *s);
        }
        for s in Speed::ALL {
            assert_eq!(parse::<Speed>(s.key()), *s);
        }
        for a in Accel::ALL {
            assert_eq!(parse::<Accel>(a.key()), *a);
        }
        for h in HSpeed::ALL {
            assert_eq!(parse::<HSpeed>(h.key()), *h);
        }
    }

    #[test]
    fn every_choice_writes_a_token_it_can_read_back() {
        for m in ModAction::ALL {
            assert_eq!(parse::<ModAction>(m.key()), *m);
        }
        for s in ScrollAction::ALL {
            assert_eq!(parse::<ScrollAction>(s.key()), *s);
        }
        for d in DragAction::ALL {
            assert_eq!(parse::<DragAction>(d.key()), *d);
        }
        for b in Button::ALL {
            assert_eq!(parse::<Button>(b.key()), *b);
        }
        for e in ShakeEffect::ALL {
            assert_eq!(parse::<ShakeEffect>(e.key()), *e);
        }
    }

    #[test]
    fn every_action_writes_a_token_it_can_read_back() {
        let mut all: Vec<Action> = Action::PRESETS.iter().map(|(a, _)| a.clone()).collect();
        all.push(Action::Keys("CTRL+SHIFT+T".into()));
        all.push(Action::Text("hello there".into()));
        all.push(Action::Exec("hyprctl dispatch killactive".into()));
        for a in all {
            assert_eq!(
                a.key().parse::<Action>().unwrap(),
                a,
                "{a:?} did not survive a round trip"
            );
        }
    }

    #[test]
    fn the_dropdown_covers_every_preset_and_one_custom_row() {
        assert_eq!(Action::labels().len(), Action::PRESETS.len() + 1);
        assert_eq!(Action::Middle.position(), 2);
        assert_eq!(
            Action::Keys("x".into()).position() as usize,
            Action::PRESETS.len(),
            "a custom action must land on the trailing Custom row"
        );
        assert!(Action::from_position(Action::PRESETS.len() as u32).is_none());
    }
}
