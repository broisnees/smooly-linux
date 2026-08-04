//! Shake to locate.
//!
//! macOS grows the pointer itself. Nothing outside the compositor can do that on
//! Wayland, so the default effect draws a halo over everything on a wlr-layer-shell
//! surface instead — same job, honest about what a client is allowed to do. Two
//! compositor-side fallbacks are available for setups where an overlay is unwelcome.

use crate::config::{Shake, ShakeEffect};
use crate::halo;
use crate::hypr;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Detects the rapid back-and-forth wiggle. Port of `DetectShake` in `smooth.cpp`:
/// count direction reversals of horizontal travel inside a rolling window.
#[derive(Default)]
pub struct Detector {
    last_sign: i32,
    reversals: [Option<Instant>; 8],
    next: usize,
}

impl Detector {
    /// Feed one frame's horizontal travel. Returns true when a shake fires.
    pub fn feed(&mut self, dx: i32, now: Instant, cfg: &Shake) -> bool {
        if dx.abs() < cfg.min_dx {
            return false;
        }
        let sign = if dx > 0 { 1 } else { -1 };
        let mut fired = false;
        if self.last_sign != 0 && sign != self.last_sign {
            self.reversals[self.next & 7] = Some(now);
            self.next += 1;
            let window = Duration::from_millis(cfg.window_ms);
            let count = self
                .reversals
                .iter()
                .flatten()
                .filter(|t| now.duration_since(**t) <= window)
                .count();
            if count >= cfg.min_reversals {
                fired = true;
                self.reversals = [None; 8]; // one trigger per wiggle, not one per flip
            }
        }
        self.last_sign = sign;
        fired
    }
}

/// What the driver thread is told.
pub enum Signal {
    /// Stay lit until this instant (extended by every further wiggle).
    Until(Instant),
}

const FRAME: Duration = Duration::from_millis(16);
/// Ease-in speed of the zoom, per second (`kShakeGrowRate`).
const GROW_RATE: f64 = 22.0;
/// Ease-out speed back to normal (`kShakeShrinkRate`).
const SHRINK_RATE: f64 = 15.0;

/// Runs the chosen effect. Parks on the channel while nothing is happening, so the
/// idle cost is one blocked thread.
pub fn thread(rx: Receiver<Signal>, cfg: Shake) {
    let mut until: Option<Instant> = None;
    let mut scale = 1.0f64;
    let mut effect = Effect::new(&cfg);

    loop {
        // Park until something asks for a shake; once lit, tick at frame rate.
        let wait = if until.is_some() {
            FRAME
        } else {
            Duration::from_secs(3600)
        };
        match rx.recv_timeout(wait) {
            Ok(Signal::Until(t)) => until = Some(until.map_or(t, |u: Instant| u.max(t))),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if until.is_none() && scale <= 1.0 {
            continue;
        }

        let now = Instant::now();
        let want_big = until.is_some_and(|u| u > now);
        let target = if want_big { cfg.factor } else { 1.0 };
        let rate = if target > scale {
            GROW_RATE
        } else {
            SHRINK_RATE
        };
        let dt = FRAME.as_secs_f64();
        scale += (target - scale) * (1.0 - (-rate * dt).exp());
        if want_big && scale > cfg.factor - 0.03 {
            scale = cfg.factor;
        }
        if !want_big && scale < 1.03 {
            scale = 1.0;
            until = None;
        }

        if let Err(e) = effect.render(scale) {
            eprintln!("smoolyd: shake effect failed ({e:#}); disabling it for this session");
            effect = Effect::Noop;
            until = None;
            scale = 1.0;
        }
    }
    let _ = effect.render(1.0);
}

enum Effect {
    Halo(Box<halo::Halo>),
    /// Animate Hyprland's own magnifier. No overlay surface, but it magnifies the
    /// screen rather than the pointer.
    Zoom {
        last: f64,
    },
    /// Swap the whole cursor theme up a size and back. Coarse — the compositor
    /// reloads the theme — but it is the only effect that touches the real pointer.
    CursorSize {
        theme: String,
        base: u32,
        applied: u32,
    },
    Noop,
}

impl Effect {
    fn new(cfg: &Shake) -> Effect {
        match cfg.effect {
            ShakeEffect::Halo => match halo::Halo::new() {
                Ok(h) => Effect::Halo(Box::new(h)),
                Err(e) => {
                    eprintln!(
                        "smoolyd: no wlr-layer-shell overlay ({e:#}); \
                         falling back to shake.effect = \"zoom\""
                    );
                    Effect::Zoom { last: 1.0 }
                }
            },
            ShakeEffect::Zoom => Effect::Zoom { last: 1.0 },
            ShakeEffect::CursorSize => {
                let theme = if cfg.cursor_theme.is_empty() {
                    std::env::var("XCURSOR_THEME").unwrap_or_default()
                } else {
                    cfg.cursor_theme.clone()
                };
                let base = std::env::var("XCURSOR_SIZE")
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(24);
                Effect::CursorSize {
                    theme,
                    base,
                    applied: base,
                }
            }
        }
    }

    fn render(&mut self, scale: f64) -> anyhow::Result<()> {
        match self {
            Effect::Noop => Ok(()),
            Effect::Halo(h) => {
                if scale <= 1.0 {
                    h.hide()
                } else {
                    let (x, y) = hypr::cursor_pos()?;
                    h.show(x, y, scale)
                }
            }
            Effect::Zoom { last } => {
                // Map the 1..factor pointer scale onto a gentle screen magnification.
                let z = 1.0 + (scale - 1.0) * 0.25;
                if (z - *last).abs() < 0.005 {
                    return Ok(());
                }
                *last = z;
                hypr::keyword("cursor:zoom_factor", &format!("{z:.3}"))
            }
            Effect::CursorSize {
                theme,
                base,
                applied,
            } => {
                if theme.is_empty() {
                    return Ok(());
                }
                let want = ((*base as f64) * scale).round() as u32;
                // The theme reload is expensive, so only step in visible increments.
                if want.abs_diff(*applied) < 8 && want != *base {
                    return Ok(());
                }
                *applied = want;
                hypr::request(&format!("setcursor {theme} {want}")).map(|_| ())
            }
        }
    }
}

/// Convenience for the engine: send a signal without caring whether the driver is up.
pub fn poke(tx: &Sender<Signal>, hold_ms: u64) {
    let _ = tx.send(Signal::Until(
        Instant::now() + Duration::from_millis(hold_ms),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Shake {
        Shake::default()
    }

    #[test]
    fn three_reversals_in_the_window_fire() {
        let mut d = Detector::default();
        let t0 = Instant::now();
        let c = cfg();
        assert!(!d.feed(20, t0, &c));
        assert!(!d.feed(-20, t0 + Duration::from_millis(50), &c)); // reversal 1
        assert!(!d.feed(20, t0 + Duration::from_millis(100), &c)); // reversal 2
        assert!(d.feed(-20, t0 + Duration::from_millis(150), &c)); // reversal 3 -> fire
    }

    #[test]
    fn slow_waving_does_not_fire() {
        let mut d = Detector::default();
        let c = cfg();
        let t0 = Instant::now();
        for i in 0..8 {
            let dx = if i % 2 == 0 { 20 } else { -20 };
            // One reversal every 400ms: never three inside a 600ms window.
            assert!(
                !d.feed(dx, t0 + Duration::from_millis(400 * i), &c),
                "fired at step {i}"
            );
        }
    }

    #[test]
    fn tiny_jitter_is_ignored() {
        let mut d = Detector::default();
        let c = cfg();
        let t0 = Instant::now();
        for i in 0..10 {
            let dx = if i % 2 == 0 { 2 } else { -2 };
            assert!(!d.feed(dx, t0 + Duration::from_millis(10 * i), &c));
        }
    }

    #[test]
    fn a_straight_sweep_does_not_fire() {
        let mut d = Detector::default();
        let c = cfg();
        let t0 = Instant::now();
        for i in 0..20 {
            assert!(!d.feed(30, t0 + Duration::from_millis(8 * i), &c));
        }
    }
}
