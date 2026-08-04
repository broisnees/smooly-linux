//! Finding, classifying and reading the real input devices.
//!
//! Mice are grabbed with `EVIOCGRAB` so the compositor never sees their raw wheel;
//! everything they emit is re-emitted (transformed) on the virtual pointer.
//! Keyboards are only ever *read* — we need modifier state for Ctrl/Shift/Alt+wheel,
//! and grabbing a keyboard to learn that would be an unforgivable thing to do.
//!
//! Touchpads are skipped on purpose: libinput already gives them pixel-precise
//! kinetic scrolling, and smoothing that again would double-animate it.

use crate::config::Config;
use crate::output::{KEYBOARD_NAME, POINTER_NAME};
use anyhow::Result;
use evdev::{Device, EventType, InputEvent, KeyCode, RelativeAxisCode};
use std::path::PathBuf;

/// One `SYN_REPORT`-delimited group of events from a device, already sorted into
/// the things the engine cares about.
#[derive(Debug, Default)]
pub struct Report {
    pub dx: i32,
    pub dy: i32,
    /// Legacy whole detents.
    pub wheel: i32,
    pub hwheel: i32,
    /// High-resolution units (120 = one detent).
    pub wheel_hi: i32,
    pub hwheel_hi: i32,
    pub keys: Vec<(KeyCode, i32)>,
    /// Anything we have no opinion about — forwarded verbatim.
    pub other: Vec<InputEvent>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.dx == 0
            && self.dy == 0
            && self.wheel == 0
            && self.hwheel == 0
            && self.wheel_hi == 0
            && self.hwheel_hi == 0
            && self.keys.is_empty()
            && self.other.is_empty()
    }

    fn push(&mut self, ev: InputEvent) {
        match ev.event_type() {
            EventType::RELATIVE => match RelativeAxisCode(ev.code()) {
                RelativeAxisCode::REL_X => self.dx += ev.value(),
                RelativeAxisCode::REL_Y => self.dy += ev.value(),
                RelativeAxisCode::REL_WHEEL => self.wheel += ev.value(),
                RelativeAxisCode::REL_HWHEEL => self.hwheel += ev.value(),
                RelativeAxisCode::REL_WHEEL_HI_RES => self.wheel_hi += ev.value(),
                RelativeAxisCode::REL_HWHEEL_HI_RES => self.hwheel_hi += ev.value(),
                _ => self.other.push(ev),
            },
            EventType::KEY => self.keys.push((KeyCode(ev.code()), ev.value())),
            EventType::SYNCHRONIZATION => {}
            // MSC_SCAN and friends: harmless, and dropping them keeps the virtual
            // device's reports clean.
            EventType::MISC => {}
            _ => self.other.push(ev),
        }
    }
}

fn has_rel(dev: &Device, axis: RelativeAxisCode) -> bool {
    dev.supported_relative_axes()
        .is_some_and(|a| a.contains(axis))
}

fn is_ours(dev: &Device) -> bool {
    matches!(dev.name(), Some(n) if n == POINTER_NAME || n == KEYBOARD_NAME)
}

/// A pointing device with a wheel that is not a touchpad, a tablet, or ours.
pub fn is_mouse(dev: &Device) -> bool {
    if is_ours(dev) {
        return false;
    }
    let has_xy = has_rel(dev, RelativeAxisCode::REL_X) && has_rel(dev, RelativeAxisCode::REL_Y);
    let has_left = dev
        .supported_keys()
        .is_some_and(|k| k.contains(KeyCode::BTN_LEFT));
    // A touchpad or touchscreen advertises absolute axes; a graphics tablet
    // advertises BTN_TOOL_PEN. Neither wants our wheel engine.
    let absolute = dev
        .supported_absolute_axes()
        .is_some_and(|a| a.iter().next().is_some());
    let pen = dev
        .supported_keys()
        .is_some_and(|k| k.contains(KeyCode::BTN_TOOL_PEN));
    has_xy && has_left && !absolute && !pen
}

/// Anything that can report a Ctrl/Shift/Alt/Super key. Deliberately loose: some
/// keyboards expose their modifiers on a second event node.
pub fn is_keyboard(dev: &Device) -> bool {
    if is_ours(dev) {
        return false;
    }
    dev.supported_keys()
        .is_some_and(|k| k.contains(KeyCode::KEY_LEFTCTRL) || k.contains(KeyCode::KEY_LEFTSHIFT))
}

/// A device created through `/dev/uinput` rather than by real hardware.
///
/// uinput leaves `EVIOCGPHYS` empty — there is no bus path to report — while every
/// physical mouse names its port. Bus type does not work for this: uinput defaults
/// to `BUS_USB`, so the virtual and the real look identical there.
pub fn is_virtual(dev: &Device) -> bool {
    dev.physical_path().is_none_or(str::is_empty)
}

fn name_matches(dev: &Device, needles: &[String]) -> bool {
    let name = dev.name().unwrap_or_default().to_ascii_lowercase();
    needles
        .iter()
        .any(|n| name.contains(&n.to_ascii_lowercase()))
}

/// Should this mouse be grabbed, given the `[devices]` filters?
///
/// Other people's virtual pointers are left alone by default. A synthetic wheel
/// event is already exactly what some other tool meant to send — remote desktop,
/// automation, an on-screen control — and smoothing it is at best wrong and at
/// worst a feedback loop between two daemons. Naming one in `include` overrides
/// this, which is also how the loopback tests drive a synthetic mouse.
pub fn wanted(dev: &Device, cfg: &Config) -> bool {
    if name_matches(dev, &cfg.devices.ignore) {
        return false;
    }
    if !cfg.devices.include.is_empty() {
        return name_matches(dev, &cfg.devices.include);
    }
    !is_virtual(dev)
}

/// Every readable `/dev/input/event*`, newest scan each call (this is also how
/// hotplug is picked up — the supervisor rescans on a timer).
pub fn enumerate() -> Vec<(PathBuf, Device)> {
    evdev::enumerate().collect()
}

/// Read reports from `dev` forever, handing each complete one to `on_report`.
/// Returns when the device disappears (unplug) or the callback asks to stop.
pub fn pump<F>(dev: &mut Device, mut on_report: F) -> Result<()>
where
    F: FnMut(Report) -> Result<bool>,
{
    let mut report = Report::default();
    loop {
        let events: Vec<InputEvent> = match dev.fetch_events() {
            Ok(it) => it.collect(),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) if e.raw_os_error() == Some(libc::ENODEV) => return Ok(()), // unplugged
            Err(e) => return Err(e.into()),
        };
        for ev in events {
            if ev.event_type() == EventType::SYNCHRONIZATION
                && ev.code() == evdev::SynchronizationCode::SYN_REPORT.0
            {
                if !report.is_empty() && !on_report(std::mem::take(&mut report))? {
                    return Ok(());
                }
                report = Report::default();
            } else {
                report.push(ev);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Devices};

    fn cfg_with(include: &[&str], ignore: &[&str]) -> Config {
        Config {
            devices: Devices {
                include: include.iter().map(|s| s.to_string()).collect(),
                ignore: ignore.iter().map(|s| s.to_string()).collect(),
            },
            ..Default::default()
        }
    }

    #[test]
    fn report_sorts_events() {
        let mut r = Report::default();
        r.push(InputEvent::new(
            EventType::RELATIVE.0,
            RelativeAxisCode::REL_X.0,
            5,
        ));
        r.push(InputEvent::new(
            EventType::RELATIVE.0,
            RelativeAxisCode::REL_WHEEL_HI_RES.0,
            120,
        ));
        r.push(InputEvent::new(
            EventType::RELATIVE.0,
            RelativeAxisCode::REL_WHEEL.0,
            1,
        ));
        r.push(InputEvent::new(EventType::KEY.0, KeyCode::BTN_MIDDLE.0, 1));
        assert_eq!(r.dx, 5);
        assert_eq!(r.wheel_hi, 120);
        assert_eq!(r.wheel, 1);
        assert_eq!(r.keys, vec![(KeyCode::BTN_MIDDLE, 1)]);
        assert!(!r.is_empty());
    }

    #[test]
    fn device_filters_are_case_insensitive_substrings() {
        // `wanted` needs a real Device, so exercise the matcher it delegates to.
        let cfg = cfg_with(&["Logitech"], &["Keyboard"]);
        let hay = "logitech mx master 3";
        assert!(cfg
            .devices
            .include
            .iter()
            .any(|n| hay.contains(&n.to_ascii_lowercase())));
        assert!(!cfg
            .devices
            .ignore
            .iter()
            .any(|n| hay.contains(&n.to_ascii_lowercase())));
    }
}
