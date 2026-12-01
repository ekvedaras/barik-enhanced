//! Animation curves by time in seconds, matching the Swift script widget's
//! `phaseAnimator` timings.

/// 1 -> 0.4 -> 1, ease in and out, one second each way.
pub fn pulse_opacity(t: f64) -> f64 {
    let phase = t.rem_euclid(2.0);
    let u = if phase < 1.0 { phase } else { 2.0 - phase };
    let eased = u * u * (3.0 - 2.0 * u);
    1.0 - 0.6 * eased
}

/// 0 -> 0.85 -> 0, ease in and out, one second each way.
pub fn blink_opacity(t: f64) -> f64 {
    0.85 * (1.0 - pulse_opacity(t)) / 0.6
}

const SHAKE_OFFSETS: [f64; 7] = [0.0, -2.5, 2.5, -2.0, 2.0, -1.0, 0.0];
const SHAKE_REST: f64 = 1.65;
const SHAKE_STEP: f64 = 0.06;

/// Horizontal offset: rest, then a wiggle through `SHAKE_OFFSETS`.
pub fn shake_offset(t: f64) -> f64 {
    let cycle = SHAKE_REST + SHAKE_STEP * (SHAKE_OFFSETS.len() - 1) as f64;
    let phase = t.rem_euclid(cycle) - SHAKE_REST;
    if phase <= 0.0 {
        return 0.0;
    }
    let k = phase / SHAKE_STEP;
    let i = (k.floor() as usize).min(SHAKE_OFFSETS.len() - 2);
    let f = k - i as f64;
    SHAKE_OFFSETS[i] + (SHAKE_OFFSETS[i + 1] - SHAKE_OFFSETS[i]) * f.min(1.0)
}

/// Radians; one turn every 1.5 s.
pub fn spin_angle(t: f64) -> f64 {
    std::f64::consts::TAU * (t / 1.5).fract()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn pulse_runs_between_full_and_forty_percent() {
        assert!(close(pulse_opacity(0.0), 1.0));
        assert!(close(pulse_opacity(1.0), 0.4));
        assert!(close(pulse_opacity(0.5), 0.7));
        assert!(close(pulse_opacity(2.0), 1.0));
    }

    #[test]
    fn blink_runs_between_clear_and_85_percent() {
        assert!(close(blink_opacity(0.0), 0.0));
        assert!(close(blink_opacity(1.0), 0.85));
    }

    #[test]
    fn shake_rests_then_wiggles() {
        assert_eq!(shake_offset(0.0), 0.0);
        assert_eq!(shake_offset(1.6), 0.0);
        assert!(close(shake_offset(SHAKE_REST + SHAKE_STEP), -2.5));
        assert!(close(shake_offset(SHAKE_REST + 2.0 * SHAKE_STEP), 2.5));
        assert!(close(shake_offset(SHAKE_REST + 6.0 * SHAKE_STEP - 1e-12), 0.0));
    }

    #[test]
    fn spin_turns_once_every_one_and_a_half_seconds() {
        assert!(close(spin_angle(0.75), std::f64::consts::PI));
        assert!(close(spin_angle(1.5), 0.0));
    }
}
