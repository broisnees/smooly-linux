//! Hybrid cruise→drag scroll physics — a direct port of smooly's Windows engine
//! (`smooth.cpp`: `dragDistance` / `queueScroll` / `launchInertia` / `pay`), which
//! in turn follows Mac Mouse Fix's `HybridCurve`.
//!
//! A notch first CRUISES at a constant speed, then hands off to a drag curve
//!
//! ```text
//!     v'(t) = -a · v(t)^b
//! ```
//!
//! that decays to a stop. The cruise gives an immediate, controlled response; the
//! asymptotic drag tail is what makes the glide read as real momentum instead of a
//! timed animation landing on a mark. The split is chosen per notch so the two
//! phases together cover exactly the owed distance.
//!
//! Units are *wheel units*, where 120 = one physical detent. That is exactly the
//! Linux `REL_WHEEL_HI_RES` convention, so every constant ported from the Windows
//! build (where 120 = `WHEEL_DELTA`) carries over unchanged.

/// Cruise duration per smoothness level, in ms.
pub const BASE_MS: [f64; 6] = [0.0, 90.0, 140.0, 190.0, 220.0, 260.0];
/// Drag exponent `b` per smoothness level.
pub const DRAG_EXP: [f64; 6] = [1.0, 1.05, 1.05, 1.00, 0.90, 0.70];
/// Drag coefficient `a` per smoothness level (units/ms).
pub const DRAG_COEF: [f64; 6] = [0.0, 0.0205, 0.0205, 0.0170, 0.01343, 0.00620];
/// Speed below which the curve is considered stopped. A sub-linear exponent decays
/// very slowly at the tail, so the gentler levels need this floor to actually settle.
pub const DRAG_STOP: [f64; 6] = [0.0, 0.15, 0.10, 0.06, 0.06, 0.06];

/// Drag-to-scroll (pan/grab) reuses the same machinery with a much heavier drag, so
/// the content stays glued to the hand instead of floating behind it.
pub const PAN_A: f64 = 0.08;
pub const PAN_B: f64 = 1.0;
pub const PAN_VS: f64 = 0.30;
/// Short cruise while dragging — tight tracking, no lag balloon.
pub const PAN_CRUISE_MS: f64 = 16.0;

/// The active drag parameters for one axis.
#[derive(Clone, Copy, Debug)]
pub struct Curve {
    pub a: f64,
    pub b: f64,
    pub vs: f64,
    pub base_ms: f64,
}

impl Curve {
    /// The wheel curve for a smoothness level (1..=5).
    pub fn wheel(level: usize) -> Curve {
        let s = level.clamp(1, 5);
        Curve {
            a: DRAG_COEF[s],
            b: DRAG_EXP[s],
            vs: DRAG_STOP[s],
            base_ms: BASE_MS[s],
        }
    }
    /// The heavy curve used for drag-to-pan and its release coast.
    pub fn pan() -> Curve {
        Curve {
            a: PAN_A,
            b: PAN_B,
            vs: PAN_VS,
            base_ms: PAN_CRUISE_MS,
        }
    }
}

/// Distance a drag curve `v' = -a·v^b` covers while decaying from `v0` down to `vs`.
/// (The closed-form integral of the solved drag equation.)
pub fn drag_distance(v0: f64, a: f64, b: f64, vs: f64) -> f64 {
    if v0 <= vs || a <= 0.0 {
        return 0.0;
    }
    if (b - 1.0).abs() < 1e-9 {
        return (v0 - vs) / a;
    }
    if (b - 2.0).abs() < 1e-9 {
        return (v0 / vs).ln() / a;
    }
    let e = 2.0 - b;
    (v0.powf(e) - vs.powf(e)) / (a * e)
}

/// Inverse of [`drag_distance`]: the entry speed whose drag curve covers exactly `d`.
pub fn drag_speed_for_distance(d: f64, a: f64, b: f64, vs: f64) -> f64 {
    if d <= 0.0 || a <= 0.0 {
        return vs;
    }
    if (b - 1.0).abs() < 1e-9 {
        return vs + a * d;
    }
    if (b - 2.0).abs() < 1e-9 {
        return vs * (a * d).exp();
    }
    let e = 2.0 - b;
    (vs.powf(e) + a * e * d).powf(1.0 / e)
}

/// One scroll axis: the distance still owed and the curve paying it out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Axis {
    /// Distance still owed (wheel units, signed).
    pub rem: f64,
    /// Current payout velocity (units/ms, signed, matches `rem`).
    pub vel: f64,
    /// Distance (magnitude) still to pay at constant speed before drag takes over.
    pub cruise: f64,
    a: f64,
    b: f64,
    vs: f64,
}

impl Axis {
    pub fn is_busy(&self) -> bool {
        self.rem != 0.0
    }

    pub fn reset(&mut self) {
        *self = Axis::default();
    }

    /// Add scroll distance and (re)plan the hybrid curve.
    ///
    /// The cruise speed never drops below what the axis is already doing, so a burst
    /// of notches reads as one continuously accelerating motion instead of restarting;
    /// and the cruise/drag split is sized so the two phases land exactly on `rem`.
    pub fn queue(&mut self, dist: f64, cap: f64, curve: Curve) {
        // Crisp reversal: a notch the other way cancels what is still owed.
        if (dist > 0.0 && self.rem < 0.0) || (dist < 0.0 && self.rem > 0.0) {
            self.rem = 0.0;
            self.vel = 0.0;
            self.cruise = 0.0;
        }
        self.rem = (self.rem + dist).clamp(-cap, cap);
        self.a = curve.a;
        self.b = curve.b;
        self.vs = curve.vs;

        let d = self.rem.abs();
        if d <= 0.0 {
            self.vel = 0.0;
            self.cruise = 0.0;
            return;
        }

        let mut v = d / curve.base_ms;
        let cur = self.vel.abs();
        if v < cur {
            v = cur; // never decelerate on a fresh notch
        }

        let dd = drag_distance(v, self.a, self.b, self.vs);
        if dd >= d {
            // The tail alone would overshoot: enter slower.
            v = drag_speed_for_distance(d, self.a, self.b, self.vs);
            self.cruise = 0.0;
        } else {
            self.cruise = d - dd; // cruise pays the rest, then drag decelerates
        }
        self.vel = if self.rem > 0.0 { v } else { -v };
    }

    /// Release momentum: hand the release velocity straight to a drag curve and let
    /// the physics decide how far it coasts — a fast flick travels far, a slow one
    /// barely moves. `vel` is in units/ms.
    pub fn launch_inertia(&mut self, vel: f64, min_vel: f64, cap: f64) {
        if vel.abs() < min_vel {
            return; // too slow -> stop dead
        }
        let c = Curve::pan();
        self.a = c.a;
        self.b = c.b;
        self.vs = c.vs;
        self.cruise = 0.0;
        let d = drag_distance(vel.abs(), self.a, self.b, self.vs).min(cap);
        self.rem = if vel > 0.0 { d } else { -d };
        self.vel = vel;
    }

    /// Advance the hybrid curve across one frame and return the signed distance to
    /// emit. Integrating per frame (rather than evaluating a closed-form `d(t)`) is
    /// what lets a new notch re-plan mid-glide without reconstructing a start pose.
    pub fn advance(&mut self, dt_ms: f64) -> f64 {
        if self.rem == 0.0 {
            self.vel = 0.0;
            self.cruise = 0.0;
            return 0.0;
        }
        let sgn = if self.rem > 0.0 { 1.0 } else { -1.0 };
        let mut v = self.vel.abs();
        let mut left = dt_ms;
        let mut move_ = 0.0;

        if self.cruise > 0.0 && v > 0.0 {
            // base curve: constant speed
            let mut seg = v * left;
            if seg >= self.cruise {
                seg = self.cruise;
                left -= seg / v;
            } else {
                left = 0.0;
            }
            self.cruise -= seg;
            move_ += seg;
        }
        if left > 0.0 && v > 0.0 {
            // drag curve: v' = -a·v^b, integrated as a trapezoid across the frame
            let mut vn = v - self.a * v.powf(self.b) * left;
            if vn < self.vs {
                vn = 0.0; // below stop speed: settle
            }
            move_ += 0.5 * (v + vn) * left;
            v = vn;
        }

        let d = self.rem.abs();
        if move_ >= d || v <= 0.0 {
            // landed (or settled): pay the rest
            let m = self.rem;
            self.reset();
            return m;
        }
        self.rem -= sgn * move_;
        self.vel = sgn * v;
        if self.rem.abs() < 0.5 {
            // sub-unit dust: finish now
            let m = sgn * move_ + self.rem;
            self.reset();
            return m;
        }
        sgn * move_
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run an axis to a standstill and report (distance emitted, frames taken).
    fn settle(ax: &mut Axis, dt_ms: f64) -> (f64, usize) {
        let mut total = 0.0;
        for n in 0..20_000 {
            total += ax.advance(dt_ms);
            if !ax.is_busy() {
                return (total, n + 1);
            }
        }
        panic!("axis never settled: {ax:?}");
    }

    #[test]
    fn drag_distance_and_inverse_agree() {
        for &(a, b, vs) in &[
            (0.0205, 1.05, 0.10),
            (0.0170, 1.0, 0.06),
            (0.00620, 0.70, 0.06),
        ] {
            for d in [1.0, 50.0, 500.0, 5000.0] {
                let v = drag_speed_for_distance(d, a, b, vs);
                let back = drag_distance(v, a, b, vs);
                assert!((back - d).abs() < d * 1e-6, "d={d} back={back}");
            }
        }
    }

    #[test]
    fn one_notch_pays_out_exactly() {
        // Whatever the smoothness, a queued notch emits exactly the distance owed.
        for level in 1..=5 {
            let mut ax = Axis::default();
            ax.queue(150.0, 1350.0, Curve::wheel(level));
            let (total, frames) = settle(&mut ax, 1000.0 / 120.0);
            assert!(
                (total - 150.0).abs() < 1e-6,
                "level {level}: emitted {total}"
            );
            assert!(frames > 1, "level {level} settled in one frame");
        }
    }

    #[test]
    fn buttery_glides_longer_than_low() {
        let frames = |level| {
            let mut ax = Axis::default();
            ax.queue(150.0, 1350.0, Curve::wheel(level));
            settle(&mut ax, 1000.0 / 120.0).1
        };
        assert!(frames(5) > frames(1), "buttery must outlast low");
        assert!(frames(3) > frames(1));
    }

    #[test]
    fn reversal_cancels_the_backlog() {
        let mut ax = Axis::default();
        ax.queue(150.0, 1350.0, Curve::wheel(3));
        ax.advance(8.0);
        ax.queue(-150.0, 1350.0, Curve::wheel(3));
        assert!(
            ax.rem < 0.0,
            "a reverse notch must flip direction immediately"
        );
        assert!(
            (ax.rem + 150.0).abs() < 1e-9,
            "and start from a clean slate"
        );
    }

    #[test]
    fn a_burst_never_decelerates() {
        let mut ax = Axis::default();
        ax.queue(150.0, 1350.0, Curve::wheel(3));
        let v1 = ax.vel;
        for _ in 0..5 {
            ax.advance(8.0);
            ax.queue(150.0, 1350.0, Curve::wheel(3));
            assert!(
                ax.vel >= v1 - 1e-9,
                "sustained scrolling must keep speed: {} < {}",
                ax.vel,
                v1
            );
        }
    }

    #[test]
    fn backlog_is_capped() {
        let mut ax = Axis::default();
        for _ in 0..50 {
            ax.queue(150.0, 1350.0, Curve::wheel(3));
        }
        assert!(ax.rem <= 1350.0 + 1e-9, "cap breached: {}", ax.rem);
    }

    #[test]
    fn slow_release_does_not_coast() {
        let mut ax = Axis::default();
        ax.launch_inertia(0.5, 1.2, 4000.0);
        assert!(!ax.is_busy(), "a slow release must stop dead");
        ax.launch_inertia(6.0, 1.2, 4000.0);
        assert!(ax.is_busy(), "a fast flick must coast");
    }
}
