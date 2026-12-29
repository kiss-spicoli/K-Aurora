//! Where the world's clock stands, when it does: what is drawn from the
//! seconds since the viewer started (the water's waves, the clouds, animated
//! textures) is then drawn from one named number, the same in every start.
//!
//! Only the drawing follows. Fades, rebakes, throttles and event lifetimes
//! keep the running clock: a standing one would never let them finish.
//! `AURORA_DEMO_WORLD_CLOCK=<seconds>` sets it in the offline demo.

use std::sync::atomic::{AtomicU32, Ordering};

/// The bits of the seconds; a NaN's while the clock runs.
static STANDS: AtomicU32 = AtomicU32::new(u32::MAX);

/// The longest a clock may stand at (s).
const MOST: f32 = 86_400.0;

/// The world's clock stands at `at` seconds from now on, or runs again
/// (None, and what is no time: negative, not finite or past a day).
pub fn stand(at: Option<f32>) {
    let bits = at.filter(|s| (0.0..=MOST).contains(s)).map_or(u32::MAX, f32::to_bits);
    STANDS.store(bits, Ordering::Relaxed);
}

/// Where the clock stands; None while it runs.
pub fn stands() -> Option<f32> {
    let at = f32::from_bits(STANDS.load(Ordering::Relaxed));
    at.is_finite().then_some(at)
}

/// The demo's switch (the caller has checked that this is the demo).
pub fn from_demo_env() {
    stand(std::env::var("AURORA_DEMO_WORLD_CLOCK").ok().and_then(|v| v.trim().parse().ok()));
}

/// The time the world is drawn at, `running` being the clock's.
pub fn drawn(stands: Option<f32>, running: f32) -> f32 {
    stands.unwrap_or(running)
}

/// The clouds' place after a frame: added up from the frames' times, or, the
/// clock standing, where `rate` has taken them in that many seconds.
pub fn cloud_scroll<T>(stands: Option<f32>, before: T, rate: T, world_dt: f32) -> T
where
    T: std::ops::Mul<f32, Output = T> + std::ops::Div<f32, Output = T> + std::ops::Add<Output = T>,
{
    match stands {
        Some(at) => rate * at / 100.0,
        None => before + rate * world_dt / 100.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_clock_changes_nothing() {
        for running in [0.0, 1.5, 12_345.678] {
            assert_eq!(drawn(None, running).to_bits(), running.to_bits());
        }
        let (before, rate, dt) = (0.37_f32, 0.011_f32, 0.016_f32);
        assert_eq!(
            cloud_scroll(None, before, rate, dt).to_bits(),
            (before + rate * dt / 100.0).to_bits()
        );
    }

    #[test]
    fn a_standing_clock_is_the_same_whatever_has_run() {
        assert_eq!(drawn(Some(8.0), 3.0), 8.0);
        assert_eq!(drawn(Some(8.0), 900.0), 8.0);
        assert_eq!(
            cloud_scroll(Some(8.0), 0.1_f32, 2.0, 0.5),
            cloud_scroll(Some(8.0), 7.0_f32, 2.0, 0.0)
        );
    }

    #[test]
    fn only_a_time_can_be_stood_at() {
        // (the one test that touches the shared value)
        for refused in [f32::NAN, f32::INFINITY, -1.0, MOST + 1.0] {
            stand(Some(refused));
            assert_eq!(stands(), None);
        }
        stand(Some(8.0));
        assert_eq!(stands(), Some(8.0));
        stand(None);
        assert_eq!(stands(), None);
    }
}
