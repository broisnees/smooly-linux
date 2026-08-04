//! Running a bound [`Action`].
//!
//! On its own thread, because half of these shell out to `hyprctl` and a subprocess
//! spawn on the input thread would be felt as a stutter in the pointer.

use crate::config::Action;
use crate::hypr;
use crate::keys::{self, Combo};
use crate::output::Output;
use anyhow::Result;
use evdev::KeyCode;
use std::sync::Mutex;

/// A unit of work for the action thread.
#[derive(Clone, Debug)]
pub enum Cmd {
    Run(Action),
    /// Press a virtual mouse button and leave it down (a Hold gesture bound to a
    /// mouse button should behave like really holding that button).
    Down(KeyCode),
    Up(KeyCode),
    /// A plain synthetic click — how `Action::Default` on a swallowed button gets
    /// its native meaning back.
    Click(KeyCode),
    /// Ctrl + wheel, for the zoom scroll gesture.
    Zoom(i32),
}

/// The mouse button an action maps to, if it is one.
pub fn as_button(action: &Action) -> Option<KeyCode> {
    Some(match action {
        Action::Middle => KeyCode::BTN_MIDDLE,
        Action::Back => KeyCode::BTN_SIDE,
        Action::Forward => KeyCode::BTN_EXTRA,
        _ => return None,
    })
}

fn combo_for(action: &Action) -> Option<Result<Combo>> {
    let literal = match action {
        Action::Copy => "CTRL+C",
        Action::Paste => "CTRL+V",
        Action::NextTrack => "KEY_NEXTSONG",
        Action::PrevTrack => "KEY_PREVIOUSSONG",
        Action::PlayPause => "KEY_PLAYPAUSE",
        Action::VolumeUp => "KEY_VOLUMEUP",
        Action::VolumeDown => "KEY_VOLUMEDOWN",
        Action::Mute => "KEY_MUTE",
        Action::Keys(s) => s.as_str(),
        _ => return None,
    };
    Some(keys::parse_combo(literal))
}

fn dispatch_for(action: &Action) -> Option<&'static str> {
    Some(match action {
        Action::WorkspaceLeft => "workspace e-1",
        Action::WorkspaceRight => "workspace e+1",
        // hyprexpo is the usual overview plugin on Hyprland; bind `exec:` instead if
        // you run something else.
        Action::Overview => "hyprexpo:expo toggle",
        Action::ShowDesktop => "workspace empty",
        _ => return None,
    })
}

pub fn run(cmd: &Cmd, out: &Mutex<Output>) -> Result<()> {
    match cmd {
        Cmd::Down(b) => out.lock().unwrap().button(*b, true)?,
        Cmd::Up(b) => out.lock().unwrap().button(*b, false)?,
        Cmd::Click(b) => out.lock().unwrap().click(*b)?,
        Cmd::Zoom(detents) => {
            let mut o = out.lock().unwrap();
            o.key_state(KeyCode::KEY_LEFTCTRL, true)?;
            o.wheel_passthrough(false, *detents, detents * 120)?;
            o.key_state(KeyCode::KEY_LEFTCTRL, false)?;
        }
        Cmd::Run(action) => match action {
            Action::None | Action::Default => {}
            Action::Text(t) => out.lock().unwrap().type_text(t)?,
            Action::Exec(c) => {
                std::process::Command::new("sh").arg("-c").arg(c).spawn()?;
            }
            _ => {
                if let Some(btn) = as_button(action) {
                    out.lock().unwrap().click(btn)?;
                } else if let Some(combo) = combo_for(action) {
                    out.lock().unwrap().key_combo(&combo?)?;
                } else if let Some(d) = dispatch_for(action) {
                    hypr::dispatch(d)?;
                }
            }
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_exactly_one_execution_path() {
        let all = [
            Action::None,
            Action::Default,
            Action::Middle,
            Action::Copy,
            Action::Paste,
            Action::Back,
            Action::Forward,
            Action::Keys("CTRL+T".into()),
            Action::Text("hi".into()),
            Action::Exec("true".into()),
            Action::WorkspaceLeft,
            Action::WorkspaceRight,
            Action::Overview,
            Action::ShowDesktop,
            Action::NextTrack,
            Action::PrevTrack,
            Action::PlayPause,
            Action::VolumeUp,
            Action::VolumeDown,
            Action::Mute,
        ];
        for a in all {
            let inert = matches!(a, Action::None | Action::Default);
            let special = matches!(a, Action::Text(_) | Action::Exec(_));
            let paths = usize::from(as_button(&a).is_some())
                + usize::from(combo_for(&a).is_some())
                + usize::from(dispatch_for(&a).is_some());
            if inert || special {
                assert_eq!(paths, 0, "{a:?} should not also match a generic path");
            } else {
                assert_eq!(paths, 1, "{a:?} has {paths} execution paths, expected 1");
            }
        }
    }

    #[test]
    fn builtin_combos_all_parse() {
        for a in [
            Action::Copy,
            Action::Paste,
            Action::NextTrack,
            Action::PrevTrack,
            Action::PlayPause,
            Action::VolumeUp,
            Action::VolumeDown,
            Action::Mute,
        ] {
            combo_for(&a)
                .unwrap()
                .unwrap_or_else(|e| panic!("{a:?}: {e}"));
        }
    }
}
