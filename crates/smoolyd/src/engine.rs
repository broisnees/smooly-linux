//! The engine: what every report from a grabbed mouse becomes.
//!
//! A port of `MouseProc` + the animation thread from smooly's `smooth.cpp`, with the
//! Windows-only parts dropped (UIPI, `WindowFromPoint`, `SystemParametersInfo`) and
//! the Linux equivalents put in their place. Two of them are outright better here:
//! because we own the device we can slow the pointer for Precision by scaling raw
//! deltas instead of poking a system-wide setting, and freezing the pointer for a
//! pan is simply declining to forward the motion.

use crate::actions::{self, Cmd};
use crate::config::{Action, Button, Config, DragAction, ModAction, ScrollAction, Smoothness};
use crate::devices::Report;
use crate::output::Output;
use crate::physics::{Axis, Curve};
use crate::shake::{self, Detector};
use anyhow::Result;
use evdev::{EventType, InputEvent, KeyCode};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// ---- feel constants, ported verbatim from config.h -------------------------

/// Base scroll distance per physical detent (a native detent is 120 units).
const STEP_BY_SPEED: [f64; 3] = [90.0, 150.0, 240.0];
/// Horizontal tends to feel slow, so even "Slow" is 1:1 and the default steps it up.
const HSPEED_MUL: [f64; 3] = [1.0, 1.8, 3.0];
/// Extra multiplier at full ramp, per acceleration level.
const ACCEL_BY_LEVEL: [f64; 4] = [0.0, 0.8, 1.6, 2.6];
/// Rapid detents needed to reach full boost.
const ACCEL_RAMP: f64 = 5.0;
/// Per-second decay of the built-up scroll rate.
const ACCEL_DECAY: f64 = 5.0;
const TURBO_FACTOR: f64 = 3.0;
const PRECISE_FACTOR: f64 = 0.30;
/// Owed-distance ceiling, in detent-equivalents.
const MAX_NOTCH_STACK: f64 = 9.0;
/// Fast ("swift") scroll distance multiplier.
const SWIFT_MUL: f64 = 4.0;

const HOLD: Duration = Duration::from_millis(220);
const DBL: Duration = Duration::from_millis(260);
/// Movement past this while held counts as a drag.
const DRAG_PX: i32 = 6;
/// Horizontal drag per workspace switch.
const DESK_PX: i32 = 180;
/// Horizontal drag per back/forward navigation.
const NAV_PX: i32 = 120;
/// Minimum net travel for a flick to register.
const GESTURE_MIN_PX: i32 = 24;
/// Wheel units emitted per pixel of drag.
const DRAG_PAN_UNITS: f64 = 2.2;
/// Minimum release speed (units/ms) to start a coast.
const INERTIA_MIN_VEL: f64 = 1.2;
/// Maximum coast distance (wheel units).
const INERTIA_CAP: f64 = 4000.0;
/// A release later than this after the last motion stops dead instead of coasting.
const INERTIA_STALE: Duration = Duration::from_millis(40);

pub const FRAME_HZ: u32 = 120;

// ---- shared bits -----------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    pub fn from_bits(b: u8) -> Mods {
        Mods {
            ctrl: b & 1 != 0,
            shift: b & 2 != 0,
            alt: b & 4 != 0,
        }
    }
    pub fn bit(m: crate::keys::Modifier) -> u8 {
        match m {
            crate::keys::Modifier::Ctrl => 1,
            crate::keys::Modifier::Shift => 2,
            crate::keys::Modifier::Alt => 4,
            crate::keys::Modifier::Super => 8,
        }
    }
}

pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub out: &'a Mutex<Output>,
    pub tx: &'a Sender<Cmd>,
    pub shake: &'a Sender<shake::Signal>,
    pub mods: Mods,
    /// The focused window is on the exclusion list.
    pub excluded: bool,
}

/// Which of the three mappable buttons a raw code belongs to. Mice disagree about
/// whether the thumb buttons are SIDE/EXTRA or BACK/FORWARD, so accept both.
fn button_of(code: KeyCode) -> Option<Button> {
    Some(match code {
        KeyCode::BTN_MIDDLE => Button::Middle,
        KeyCode::BTN_SIDE | KeyCode::BTN_BACK => Button::Back,
        KeyCode::BTN_EXTRA | KeyCode::BTN_FORWARD => Button::Forward,
        _ => return None,
    })
}

/// State of the one managed button that can be down at a time.
struct Press {
    button: Button,
    code: KeyCode,
    down_at: Instant,
    hold_fired: bool,
    press_fired: bool,
    scrolled: bool,
    dragged: bool,
    drag_total: i32,
    drag_acc_x: i32,
    gest_dx: i32,
    gest_dy: i32,
    gest_axis: u8, // 0 undecided, 1 horizontal, 2 vertical
    gest_fired: bool,
    drag_vx: f64,
    drag_vy: f64,
    drag_last: Instant,
    held_button: Option<KeyCode>,
    precision: bool,
}

impl Press {
    fn new(button: Button, code: KeyCode, now: Instant) -> Press {
        Press {
            button,
            code,
            down_at: now,
            hold_fired: false,
            press_fired: false,
            scrolled: false,
            dragged: false,
            drag_total: 0,
            drag_acc_x: 0,
            gest_dx: 0,
            gest_dy: 0,
            gest_axis: 0,
            gest_fired: false,
            drag_vx: 0.0,
            drag_vy: 0.0,
            drag_last: now,
            held_button: None,
            precision: false,
        }
    }
}

pub struct Engine {
    pub axis_v: Axis,
    pub axis_h: Axis,
    /// Sub-unit emission remainders.
    acc_v: f64,
    acc_h: f64,
    /// Recent-scroll accumulators driving acceleration, and when each last ticked.
    burst_v: f64,
    burst_h: f64,
    last_v: Option<Instant>,
    last_h: Option<Instant>,
    /// Fractional detents seen from a high-resolution wheel, so acceleration still
    /// counts in detents rather than in however many sub-events the mouse sends.
    notch_v: f64,
    notch_h: f64,
    /// Fractional pixels held back by Precision scaling.
    prec_x: f64,
    prec_y: f64,
    press: Option<Press>,
    pending: Option<(Action, Instant)>,
    last_click: Option<(Button, Instant)>,
    click_level: u8,
    detector: Detector,
}

impl Default for Engine {
    fn default() -> Self {
        Engine {
            axis_v: Axis::default(),
            axis_h: Axis::default(),
            acc_v: 0.0,
            acc_h: 0.0,
            burst_v: 0.0,
            burst_h: 0.0,
            last_v: None,
            last_h: None,
            notch_v: 0.0,
            notch_h: 0.0,
            prec_x: 0.0,
            prec_y: 0.0,
            press: None,
            pending: None,
            last_click: None,
            click_level: 0,
            detector: Detector::default(),
        }
    }
}

impl Engine {
    pub fn is_busy(&self) -> bool {
        self.axis_v.is_busy()
            || self.axis_h.is_busy()
            || self.press.is_some()
            || self.pending.is_some()
    }

    // ---- input -------------------------------------------------------------

    /// Transform one report and emit whatever should reach the compositor.
    pub fn on_report(&mut self, r: Report, ctx: &Ctx) -> Result<()> {
        let now = Instant::now();
        // Excluded window: hands off entirely — native wheel, native buttons. Skipped
        // while one of our buttons is still physically held, or its release would
        // strand the press state machine mid-gesture.
        if (ctx.excluded || !ctx.cfg.enabled) && self.press.is_none() {
            return self.forward_all(&r, ctx);
        }

        let mut passthrough: Vec<InputEvent> = Vec::new();

        for (code, value) in &r.keys {
            if *value == 2 {
                continue; // autorepeat: meaningless for buttons
            }
            let handled = match (button_of(*code), *value) {
                (Some(b), 1) => self.on_press(b, *code, now, ctx),
                (Some(b), 0) => self.on_release(b, now, ctx)?,
                _ => false,
            };
            if !handled {
                passthrough.push(InputEvent::new(EventType::KEY.0, code.0, *value));
            }
        }

        let (dx, dy) = self.on_motion(r.dx, r.dy, now, ctx)?;
        if dx != 0 || dy != 0 {
            ctx.out.lock().unwrap().motion(dx, dy)?;
        }
        if !passthrough.is_empty() {
            passthrough.extend(r.other.iter().copied());
            ctx.out.lock().unwrap().emit(&passthrough)?;
        } else if !r.other.is_empty() {
            ctx.out.lock().unwrap().emit(&r.other)?;
        }

        // Vertical then horizontal, each preferring the high-resolution axis.
        if r.wheel != 0 || r.wheel_hi != 0 {
            let notches = if r.wheel_hi != 0 {
                r.wheel_hi as f64 / 120.0
            } else {
                r.wheel as f64
            };
            self.on_wheel(notches, false, r.wheel, r.wheel_hi, now, ctx)?;
        }
        if r.hwheel != 0 || r.hwheel_hi != 0 {
            let notches = if r.hwheel_hi != 0 {
                r.hwheel_hi as f64 / 120.0
            } else {
                r.hwheel as f64
            };
            self.on_wheel(notches, true, r.hwheel, r.hwheel_hi, now, ctx)?;
        }
        Ok(())
    }

    fn forward_all(&self, r: &Report, ctx: &Ctx) -> Result<()> {
        let mut out = ctx.out.lock().unwrap();
        let mut ev: Vec<InputEvent> = Vec::new();
        for (code, value) in &r.keys {
            ev.push(InputEvent::new(EventType::KEY.0, code.0, *value));
        }
        ev.extend(r.other.iter().copied());
        out.emit(&ev)?;
        out.motion(r.dx, r.dy)?;
        out.wheel_passthrough(false, r.wheel, r.wheel_hi)?;
        out.wheel_passthrough(true, r.hwheel, r.hwheel_hi)?;
        Ok(())
    }

    /// Returns true when the press was swallowed.
    fn on_press(&mut self, b: Button, code: KeyCode, now: Instant, ctx: &Ctx) -> bool {
        let Some(m) = ctx.cfg.map_for(b) else {
            return false;
        };
        if !m.is_active() {
            return false;
        }
        let mut press = Press::new(b, code, now);

        // Mac Mouse Fix fires a click as early as it possibly can. If nothing else
        // hangs off this button — no higher click level, nothing on hold, drag or
        // scroll — there is nothing left to wait for, so act on the press. That is
        // the difference between a remap that feels instant and one a beat behind.
        if !m.has_deferred_trigger() && !matches!(m.click, Action::None | Action::Default) {
            press.press_fired = true;
            let _ = ctx.tx.send(Cmd::Run(m.click.clone()));
            self.press = Some(press);
            return true;
        }
        if m.drag == DragAction::Precision {
            press.precision = true;
        }
        self.press = Some(press);
        true
    }

    /// Returns true when the release was swallowed.
    fn on_release(&mut self, b: Button, now: Instant, ctx: &Ctx) -> Result<bool> {
        let Some(press) = self.press.take_if(|p| p.button == b) else {
            return Ok(false);
        };

        if let Some(held) = press.held_button {
            let _ = ctx.tx.send(Cmd::Up(held)); // never leave a button stuck down
        }
        if press.press_fired || press.precision {
            return Ok(true);
        }
        let Some(m) = ctx.cfg.map_for(b) else {
            return Ok(true);
        };

        // A flick already fired mid-drag: no click. A Gesture press that never
        // cleared the threshold falls through to normal click handling.
        if m.drag == DragAction::Gesture && press.gest_fired {
            return Ok(true);
        }
        // Coast only if the hand was still moving at release; holding still first
        // (stale velocity) should stop dead.
        if press.dragged
            && matches!(m.drag, DragAction::Pan | DragAction::Grab)
            && now.duration_since(press.drag_last) < INERTIA_STALE
        {
            self.axis_v
                .launch_inertia(press.drag_vy, INERTIA_MIN_VEL, INERTIA_CAP);
            self.axis_h
                .launch_inertia(press.drag_vx, INERTIA_MIN_VEL, INERTIA_CAP);
        }
        if press.scrolled || press.hold_fired || press.dragged {
            return Ok(true);
        }

        // Mac Mouse Fix's ClickCycle: presses landing within DBL of each other raise
        // the click level. The level is capped by the highest one this button
        // actually has mapped, and AT that cap the action fires immediately — there
        // is nothing higher left to wait for. Below the cap we defer.
        let max = m.max_click_level();
        let consecutive =
            matches!(self.last_click, Some((lb, at)) if lb == b && now.duration_since(at) <= DBL);
        self.click_level = if consecutive {
            (self.click_level + 1).min(max)
        } else {
            1
        };
        self.last_click = Some((b, now));

        let level = self.click_level.clamp(1, 3);
        let action = match level {
            1 => &m.click,
            2 => &m.double,
            _ => &m.triple,
        };
        let cmd = match action {
            Action::Default => Cmd::Click(press.code),
            a => Cmd::Run(a.clone()),
        };
        if level >= max {
            self.last_click = None;
            self.click_level = 0;
            self.pending = None; // drop the lower level
            let _ = ctx.tx.send(cmd);
        } else {
            self.pending = Some((action.clone(), now + DBL));
        }
        Ok(true)
    }

    /// Returns the motion that should actually reach the compositor.
    fn on_motion(&mut self, dx: i32, dy: i32, now: Instant, ctx: &Ctx) -> Result<(i32, i32)> {
        if dx == 0 && dy == 0 {
            return Ok((0, 0));
        }
        let Some(press) = self.press.as_mut() else {
            // Real hand movement with nothing held: this is what shake looks at.
            if ctx.cfg.shake.enabled && self.detector.feed(dx, now, &ctx.cfg.shake) {
                shake::poke(ctx.shake, ctx.cfg.shake.hold_ms);
            }
            return Ok((dx, dy));
        };
        let Some(m) = ctx.cfg.map_for(press.button) else {
            return Ok((dx, dy));
        };

        if press.precision {
            // We own the device, so Precision is just a smaller delta — no system
            // pointer-speed setting to save and restore.
            let f = ctx.cfg.pointer.precision_factor;
            let (sx, sy) = (dx as f64 * f + self.prec_x, dy as f64 * f + self.prec_y);
            let (ix, iy) = (sx.trunc(), sy.trunc());
            self.prec_x = sx - ix;
            self.prec_y = sy - iy;
            return Ok((ix as i32, iy as i32));
        }
        if m.drag == DragAction::None {
            return Ok((dx, dy));
        }

        if m.drag == DragAction::Gesture && !press.gest_fired {
            press.gest_dx += dx;
            press.gest_dy += dy;
            let (adx, ady) = (press.gest_dx.abs(), press.gest_dy.abs());
            // Commit to an axis the first time either clears the threshold and STAY
            // on it — re-deciding each frame lets a diagonal flick flip direction
            // part-way through.
            if press.gest_axis == 0 && (adx >= GESTURE_MIN_PX || ady >= GESTURE_MIN_PX) {
                press.gest_axis = if adx >= ady { 1 } else { 2 };
            }
            if press.gest_axis != 0 {
                let g = &m.gestures;
                let action = if press.gest_axis == 1 {
                    if press.gest_dx > 0 {
                        &g.right
                    } else {
                        &g.left
                    }
                } else if press.gest_dy > 0 {
                    &g.down
                } else {
                    &g.up
                };
                // Act the moment the direction is unambiguous; waiting for the
                // release makes every flick feel a beat late.
                if !action.is_none() {
                    let _ = ctx.tx.send(Cmd::Run(action.clone()));
                }
                press.gest_fired = true;
            }
        }

        press.drag_total += dx.abs() + dy.abs();
        if press.drag_total < DRAG_PX && !press.dragged {
            return Ok((0, 0)); // still deciding whether this is a drag: hold the pointer
        }
        let first = !press.dragged;
        press.dragged = true;

        match m.drag {
            DragAction::Pan | DragAction::Grab => {
                // Feed the drag through the smooth engine with a SHORT cruise so the
                // content tracks the hand tightly. Drag down -> content down.
                let uv = dy as f64 * DRAG_PAN_UNITS;
                let uh = -(dx as f64) * DRAG_PAN_UNITS;
                if first {
                    press.drag_vx = 0.0;
                    press.drag_vy = 0.0;
                } else {
                    let dtm = now.duration_since(press.drag_last).as_secs_f64() * 1000.0;
                    if dtm > 0.5 {
                        press.drag_vy = press.drag_vy * 0.6 + (uv / dtm) * 0.4;
                        press.drag_vx = press.drag_vx * 0.6 + (uh / dtm) * 0.4;
                    }
                }
                press.drag_last = now;
                self.axis_v.queue(uv, INERTIA_CAP, Curve::pan());
                self.axis_h.queue(uh, INERTIA_CAP, Curve::pan());
                // Pan freezes the pointer (classic pan); Grab lets it travel.
                Ok(if m.drag == DragAction::Grab {
                    (dx, dy)
                } else {
                    (0, 0)
                })
            }
            DragAction::Workspace => {
                press.drag_acc_x += dx;
                if press.drag_acc_x >= DESK_PX {
                    press.drag_acc_x = 0;
                    let _ = ctx.tx.send(Cmd::Run(Action::WorkspaceRight));
                } else if press.drag_acc_x <= -DESK_PX {
                    press.drag_acc_x = 0;
                    let _ = ctx.tx.send(Cmd::Run(Action::WorkspaceLeft));
                }
                Ok((0, 0))
            }
            DragAction::Navigate => {
                press.drag_acc_x += dx;
                if press.drag_acc_x >= NAV_PX {
                    press.drag_acc_x = 0;
                    let _ = ctx.tx.send(Cmd::Run(Action::Forward));
                } else if press.drag_acc_x <= -NAV_PX {
                    press.drag_acc_x = 0;
                    let _ = ctx.tx.send(Cmd::Run(Action::Back));
                }
                Ok((0, 0))
            }
            _ => Ok((0, 0)),
        }
    }

    fn on_wheel(
        &mut self,
        notches: f64,
        horizontal: bool,
        raw_detents: i32,
        raw_hi: i32,
        now: Instant,
        ctx: &Ctx,
    ) -> Result<()> {
        let pass = |ctx: &Ctx| -> Result<()> {
            ctx.out
                .lock()
                .unwrap()
                .wheel_passthrough(horizontal, raw_detents, raw_hi)
        };
        let s = &ctx.cfg.scroll;

        // Click + Scroll, while one of our buttons is held.
        if !horizontal {
            if let Some(press) = self.press.as_mut() {
                if let Some(m) = ctx.cfg.map_for(press.button) {
                    match m.scroll {
                        ScrollAction::None => {}
                        ScrollAction::Horizontal => {
                            press.scrolled = true;
                            let step =
                                STEP_BY_SPEED[s.speed.idx()] * HSPEED_MUL[s.horizontal_speed.idx()];
                            // Wheel up scrolls left, the way a tilt wheel would.
                            self.axis_h.queue(
                                -notches * step,
                                step * MAX_NOTCH_STACK,
                                Curve::wheel(s.smoothness.idx()),
                            );
                            return Ok(());
                        }
                        ScrollAction::Zoom => {
                            press.scrolled = true;
                            let d = if raw_detents != 0 {
                                raw_detents
                            } else if notches > 0.0 {
                                1
                            } else {
                                -1
                            };
                            let _ = ctx.tx.send(Cmd::Zoom(d));
                            return Ok(());
                        }
                        ScrollAction::Fast => {
                            press.scrolled = true;
                            let dir = if s.natural { -notches } else { notches };
                            let step = STEP_BY_SPEED[s.speed.idx()] * SWIFT_MUL;
                            self.axis_v.queue(
                                dir * step,
                                step * MAX_NOTCH_STACK,
                                Curve::wheel(s.smoothness.idx()),
                            );
                            return Ok(());
                        }
                    }
                }
            }
        }

        if s.smoothness == Smoothness::Off {
            return pass(ctx);
        }
        if horizontal && !s.horizontal {
            return pass(ctx);
        }

        // Ctrl wins over Alt when both are down. A modifier left on Native must pass
        // through UNSMOOTHED: Ctrl+wheel is zoom in almost every app, and smoothing
        // one detent into a dozen sub-unit emissions turns one zoom step into a dozen.
        let mod_act = if ctx.mods.ctrl {
            s.ctrl
        } else if ctx.mods.alt {
            s.alt
        } else {
            ModAction::Native
        };
        if mod_act == ModAction::Native && (ctx.mods.ctrl || ctx.mods.alt) {
            return pass(ctx);
        }

        // Shift+wheel is emitted as a *vertical* wheel so the app applies its own
        // Shift->horizontal flip. Emitting a horizontal axis while Shift is physically
        // held makes browsers flip it back to vertical.
        let shift_scroll = ctx.mods.shift && s.shift_horizontal && !horizontal;
        let to_horiz = horizontal || mod_act == ModAction::Sideways;

        let (notch_acc, burst, last) = if to_horiz {
            (&mut self.notch_h, &mut self.burst_h, &mut self.last_h)
        } else {
            (&mut self.notch_v, &mut self.burst_v, &mut self.last_v)
        };

        // Acceleration builds with *sustained* fast scrolling rather than reacting to
        // a single detent, so a short quick flick doesn't overshoot. Counted per whole
        // detent so a free-spinning hi-res wheel doesn't inflate it.
        let amount = ACCEL_BY_LEVEL[s.accel.idx()];
        let mut boost = 1.0;
        if amount > 0.0 {
            *notch_acc += notches.abs();
            while *notch_acc >= 1.0 {
                *notch_acc -= 1.0;
                let dt = last.map_or(5.0, |t| now.duration_since(t).as_secs_f64().min(5.0));
                *burst = *burst * (-ACCEL_DECAY * dt).exp() + 1.0;
                *last = Some(now);
            }
            let ramp = ((*burst - 1.0) / (ACCEL_RAMP - 1.0)).clamp(0.0, 1.0);
            boost = 1.0 + amount * ramp;
        } else {
            *last = Some(now);
        }

        let step = STEP_BY_SPEED[s.speed.idx()];
        let hmul = if to_horiz || shift_scroll {
            HSPEED_MUL[s.horizontal_speed.idx()]
        } else {
            1.0
        };
        // Sideways scrolling ignores the vertical `natural` flip.
        let signed = if to_horiz || (!s.natural) {
            notches
        } else {
            -notches
        };

        let mut dist = signed * step * boost * hmul;
        match mod_act {
            ModAction::Turbo => dist *= TURBO_FACTOR,
            ModAction::Precise => dist *= PRECISE_FACTOR,
            _ => {}
        }
        // Backlog cap: at most nine detents of *this size* owed, so accelerated
        // scrolling isn't silently clipped.
        let cap = dist.abs() * MAX_NOTCH_STACK;
        let curve = Curve::wheel(s.smoothness.idx());
        // shift_scroll deliberately stays on the vertical axis (see above).
        if to_horiz {
            self.axis_h.queue(dist, cap, curve);
        } else {
            self.axis_v.queue(dist, cap, curve);
        }
        Ok(())
    }

    // ---- frame -------------------------------------------------------------

    /// One animation frame. Returns whether anything is still in flight.
    pub fn tick(&mut self, dt_ms: f64, ctx: &Ctx) -> Result<bool> {
        let now = Instant::now();

        // Hold: the button has been down long enough and nothing else claimed it.
        if let Some(press) = self.press.as_mut() {
            if !press.hold_fired && !press.scrolled && !press.dragged {
                if let Some(m) = ctx.cfg.map_for(press.button) {
                    if !m.hold.is_none() && now.duration_since(press.down_at) >= HOLD {
                        press.hold_fired = true;
                        match actions::as_button(&m.hold) {
                            // Press and hold until release, like really holding it.
                            Some(b) => {
                                press.held_button = Some(b);
                                let _ = ctx.tx.send(Cmd::Down(b));
                            }
                            None => {
                                let _ = ctx.tx.send(Cmd::Run(m.hold.clone()));
                            }
                        }
                    }
                }
            }
        }

        // A click one level below this button's maximum, whose window has now expired.
        if let Some((action, due)) = &self.pending {
            if now >= *due {
                let action = action.clone();
                self.pending = None;
                let _ = ctx.tx.send(Cmd::Run(action));
            }
        }

        let emit_v = self.axis_v.advance(dt_ms);
        let emit_h = self.axis_h.advance(dt_ms);
        if emit_v != 0.0 || emit_h != 0.0 {
            let mut out = ctx.out.lock().unwrap();
            if emit_v != 0.0 {
                self.acc_v += emit_v;
                let w = self.acc_v.trunc();
                self.acc_v -= w;
                out.wheel(false, w as i32)?;
            }
            if emit_h != 0.0 {
                self.acc_h += emit_h;
                let w = self.acc_h.trunc();
                self.acc_h -= w;
                out.wheel(true, w as i32)?;
            }
        }
        Ok(self.is_busy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ButtonMap, Gestures};

    #[test]
    fn thumb_buttons_are_recognised_under_both_names() {
        assert_eq!(button_of(KeyCode::BTN_SIDE), Some(Button::Back));
        assert_eq!(button_of(KeyCode::BTN_BACK), Some(Button::Back));
        assert_eq!(button_of(KeyCode::BTN_EXTRA), Some(Button::Forward));
        assert_eq!(button_of(KeyCode::BTN_FORWARD), Some(Button::Forward));
        assert_eq!(button_of(KeyCode::BTN_MIDDLE), Some(Button::Middle));
        assert_eq!(
            button_of(KeyCode::BTN_LEFT),
            None,
            "the primary button is never managed"
        );
        assert_eq!(button_of(KeyCode::BTN_RIGHT), None, "nor the secondary one");
    }

    #[test]
    fn modifier_bits_round_trip() {
        let m = Mods::from_bits(1 | 4);
        assert!(m.ctrl && m.alt && !m.shift);
        assert_eq!(Mods::bit(crate::keys::Modifier::Shift), 2);
    }

    #[test]
    fn a_click_only_map_fires_on_press_and_a_richer_one_waits() {
        let plain = ButtonMap {
            click: Action::Middle,
            ..Default::default()
        };
        assert!(!plain.has_deferred_trigger());
        let rich = ButtonMap {
            click: Action::Middle,
            drag: DragAction::Grab,
            gestures: Gestures::default(),
            ..Default::default()
        };
        assert!(rich.has_deferred_trigger());
    }

    #[test]
    fn precision_keeps_the_fraction_it_cannot_send() {
        // 0.35 of one pixel a frame must still add up to movement, not vanish.
        let mut acc = 0.0f64;
        let mut sent = 0i32;
        for _ in 0..100 {
            let s = 1.0 * 0.35 + acc;
            let i = s.trunc();
            acc = s - i;
            sent += i as i32;
        }
        // Truncating each frame on its own would send nothing at all.
        assert!(
            (34..=35).contains(&sent),
            "100px of hand travel at 0.35 sent {sent}px"
        );
    }
}
