//! The virtual devices everything is emitted through.
//!
//! Two of them, because libinput classifies a device by what it advertises: a
//! pointer that also claimed every `KEY_*` would be treated as a keyboard-with-mouse
//! and picked up by things that enumerate keyboards.
//!
//! Wheel output is high-resolution. `REL_WHEEL_HI_RES` carries 120 units per detent —
//! the same number Windows uses for `WHEEL_DELTA` — so the physics constants ported
//! from the Windows build need no conversion at all. A legacy `REL_WHEEL` is emitted
//! alongside every whole detent, exactly as `hid-input` does for real hi-res mice;
//! libinput ignores it when hi-res is present, and clients that never learned about
//! hi-res still see something.

use anyhow::{Context, Result};
use evdev::{
    uinput::VirtualDevice, AttributeSet, EventType, InputEvent, KeyCode, PropType, RelativeAxisCode,
};

/// Advertised on the virtual pointer so we can recognise (and never grab) it.
pub const POINTER_NAME: &str = "smooly virtual pointer";
pub const KEYBOARD_NAME: &str = "smooly virtual keyboard";

fn rel(axis: RelativeAxisCode, value: i32) -> InputEvent {
    InputEvent::new(EventType::RELATIVE.0, axis.0, value)
}
fn key(code: KeyCode, value: i32) -> InputEvent {
    InputEvent::new(EventType::KEY.0, code.0, value)
}
fn syn() -> InputEvent {
    InputEvent::new(EventType::SYNCHRONIZATION.0, 0, 0)
}

pub struct Output {
    pointer: VirtualDevice,
    keyboard: VirtualDevice,
    /// Hi-res units already emitted but not yet worth a whole legacy detent.
    lores_v: f64,
    lores_h: f64,
}

impl Output {
    pub fn new() -> Result<Output> {
        let mut buttons = AttributeSet::<KeyCode>::new();
        for b in [
            KeyCode::BTN_LEFT,
            KeyCode::BTN_RIGHT,
            KeyCode::BTN_MIDDLE,
            KeyCode::BTN_SIDE,
            KeyCode::BTN_EXTRA,
            KeyCode::BTN_FORWARD,
            KeyCode::BTN_BACK,
            KeyCode::BTN_TASK,
        ] {
            buttons.insert(b);
        }
        let mut axes = AttributeSet::<RelativeAxisCode>::new();
        for a in [
            RelativeAxisCode::REL_X,
            RelativeAxisCode::REL_Y,
            RelativeAxisCode::REL_WHEEL,
            RelativeAxisCode::REL_HWHEEL,
            RelativeAxisCode::REL_WHEEL_HI_RES,
            RelativeAxisCode::REL_HWHEEL_HI_RES,
        ] {
            axes.insert(a);
        }
        let mut props = AttributeSet::<PropType>::new();
        props.insert(PropType::POINTER);

        let pointer = VirtualDevice::builder()
            .context("opening /dev/uinput (is the user in the `input` group?)")?
            .name(POINTER_NAME)
            .with_keys(&buttons)?
            .with_relative_axes(&axes)?
            .with_properties(&props)?
            .build()
            .context("creating the virtual pointer")?;

        // Every real key, so any combo the user configures can actually be sent.
        let mut all_keys = AttributeSet::<KeyCode>::new();
        for code in 1u16..=248 {
            all_keys.insert(KeyCode::new(code));
        }
        let keyboard = VirtualDevice::builder()?
            .name(KEYBOARD_NAME)
            .with_keys(&all_keys)?
            .build()
            .context("creating the virtual keyboard")?;

        Ok(Output {
            pointer,
            keyboard,
            lores_v: 0.0,
            lores_h: 0.0,
        })
    }

    /// Send a batch of already-built pointer events as one report.
    pub fn emit(&mut self, events: &[InputEvent]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        self.pointer.emit(events)?;
        Ok(())
    }

    pub fn motion(&mut self, dx: i32, dy: i32) -> Result<()> {
        let mut ev = Vec::with_capacity(2);
        if dx != 0 {
            ev.push(rel(RelativeAxisCode::REL_X, dx));
        }
        if dy != 0 {
            ev.push(rel(RelativeAxisCode::REL_Y, dy));
        }
        self.emit(&ev)
    }

    /// Emit smoothed scroll. `units` is in wheel units (120 = one detent).
    pub fn wheel(&mut self, horizontal: bool, units: i32) -> Result<()> {
        if units == 0 {
            return Ok(());
        }
        let (hi_axis, lo_axis, acc) = if horizontal {
            (
                RelativeAxisCode::REL_HWHEEL_HI_RES,
                RelativeAxisCode::REL_HWHEEL,
                &mut self.lores_h,
            )
        } else {
            (
                RelativeAxisCode::REL_WHEEL_HI_RES,
                RelativeAxisCode::REL_WHEEL,
                &mut self.lores_v,
            )
        };
        let mut ev = vec![rel(hi_axis, units)];
        *acc += units as f64;
        let detents = (*acc / 120.0).trunc();
        if detents != 0.0 {
            *acc -= detents * 120.0;
            ev.push(rel(lo_axis, detents as i32));
        }
        self.pointer.emit(&ev)?;
        Ok(())
    }

    /// A detent the engine is deliberately not smoothing (a `native` modifier, an
    /// excluded window). Forwarded verbatim so the app sees exactly its own hardware.
    pub fn wheel_passthrough(&mut self, horizontal: bool, detents: i32, hi_res: i32) -> Result<()> {
        let (hi_axis, lo_axis) = if horizontal {
            (
                RelativeAxisCode::REL_HWHEEL_HI_RES,
                RelativeAxisCode::REL_HWHEEL,
            )
        } else {
            (
                RelativeAxisCode::REL_WHEEL_HI_RES,
                RelativeAxisCode::REL_WHEEL,
            )
        };
        let mut ev = Vec::with_capacity(2);
        if hi_res != 0 {
            ev.push(rel(hi_axis, hi_res));
        }
        if detents != 0 {
            ev.push(rel(lo_axis, detents));
        }
        self.emit(&ev)
    }

    pub fn button(&mut self, code: KeyCode, down: bool) -> Result<()> {
        self.pointer.emit(&[key(code, i32::from(down))])?;
        Ok(())
    }

    pub fn click(&mut self, code: KeyCode) -> Result<()> {
        self.button(code, true)?;
        self.button(code, false)
    }

    /// Hold the modifiers, tap the key, release in reverse order.
    pub fn key_combo(&mut self, combo: &crate::keys::Combo) -> Result<()> {
        let mut ev: Vec<InputEvent> = combo.mods.iter().map(|m| key(*m, 1)).collect();
        ev.push(key(combo.key, 1));
        ev.push(syn());
        ev.push(key(combo.key, 0));
        ev.extend(combo.mods.iter().rev().map(|m| key(*m, 0)));
        self.keyboard.emit(&ev)?;
        Ok(())
    }

    /// Hold or release a single key on the virtual keyboard (used to wrap a wheel
    /// event in Ctrl for the zoom gesture).
    pub fn key_state(&mut self, code: KeyCode, down: bool) -> Result<()> {
        self.keyboard.emit(&[key(code, i32::from(down))])?;
        Ok(())
    }

    /// Type a literal string. Characters with no US-layout mapping are skipped.
    pub fn type_text(&mut self, text: &str) -> Result<()> {
        for c in text.chars() {
            let Some((code, shift)) = crate::keys::char_to_key(c) else {
                continue;
            };
            let mut ev = Vec::with_capacity(5);
            if shift {
                ev.push(key(KeyCode::KEY_LEFTSHIFT, 1));
            }
            ev.push(key(code, 1));
            ev.push(syn());
            ev.push(key(code, 0));
            if shift {
                ev.push(key(KeyCode::KEY_LEFTSHIFT, 0));
            }
            self.keyboard.emit(&ev)?;
        }
        Ok(())
    }
}
