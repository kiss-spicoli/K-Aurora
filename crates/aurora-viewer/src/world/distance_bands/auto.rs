//! "From the scene" (Aurora's own): where Mid and Far start, found from the
//! distances the camera sees at a grid of points over the picture. The grid's
//! depth comes from the renderer (`aurora_render::DepthGrid`); here the two
//! distances are taken from it and kept calm while things move.

use std::collections::VecDeque;

use aurora_render::DepthGrid;
use glam::Vec3;

use super::{INNER_RANGE, MIN_EDGE_SPACING, OUTER_RANGE};

/// The grid's sizes, in points.
pub const POINTS: [u32; 6] = [9, 16, 25, 64, 144, 256];

/// Seconds between two readings.
const INTERVAL: f32 = 0.2;
/// Readings of a point whose middle one counts.
const HISTORY: usize = 3;
/// A proposal within this factor of the accepted distances moves nothing.
const DEAD_ZONE: f32 = 1.15;
/// Readings that must agree before the draw distance's rule takes over from
/// the scene, or gives way to it.
const KIND_AGREE: u8 = 3;
/// The easing's time constant in seconds, and the most it moves in one.
const EASE: f32 = 0.45;
const EASE_FASTEST: f32 = std::f32::consts::LN_2;
/// A camera that moved this far in one frame has jumped: nothing to keep calm.
const JUMP: f32 = 10.0;
/// The sky counts as this many times the farthest thing seen.
const SKY_BEYOND: f32 = 1.6;

/// The grid size that stands for a saved number of points.
pub fn snap_points(points: u32) -> u32 {
    POINTS.into_iter().min_by_key(|p| p.abs_diff(points)).unwrap_or(25)
}

/// What one point of the grid sees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reading {
    Sky,
    /// Metres from the camera to the water's surface.
    Water(f32),
    /// Metres from the camera to what was drawn.
    Solid(f32),
}

impl Reading {
    /// Metres, the sky past everything.
    fn metres(self) -> f32 {
        match self {
            Reading::Sky => f32::INFINITY,
            Reading::Water(d) | Reading::Solid(d) => d,
        }
    }
}

/// The readings of a grid. The water is not in the picture's depth, so a
/// point's ray is met with the water's plane, and the nearer of the two counts.
pub fn readings(grid: &DepthGrid, water_height: Option<f32>) -> Vec<Reading> {
    (0..grid.len())
        .map(|i| {
            let solid = grid.point(i).map(|p| p.distance(grid.camera));
            let water = water_height
                .filter(|h| grid.camera.z > *h)
                .zip(grid.ray(i))
                .and_then(|(h, (origin, dir))| water_distance(h, grid.camera, origin, dir));
            reading(solid, water)
        })
        .collect()
}

/// Metres from the camera to where a ray meets the water below it.
fn water_distance(height: f32, camera: Vec3, origin: Vec3, dir: Vec3) -> Option<f32> {
    let t = (height - origin.z) / dir.z;
    (dir.z < 0.0 && t > 0.0).then(|| (origin + dir * t).distance(camera))
}

fn reading(solid: Option<f32>, water: Option<f32>) -> Reading {
    match (solid, water) {
        (Some(s), Some(w)) if w < s => Reading::Water(w),
        (Some(s), _) => Reading::Solid(s),
        (None, Some(w)) => Reading::Water(w),
        (None, None) => Reading::Sky,
    }
}

/// Where Mid and Far start for these readings; None where the scene has no
/// say (few things, all at one distance, only water) and the draw distance's
/// rule `rule` stands.
pub fn split(readings: &[Reading], draw_distance: f32, rule: (f32, f32)) -> Option<(f32, f32)> {
    let n = readings.len();
    let cap = draw_distance.max(1.0);
    let log = |d: f32| d.clamp(0.1, cap).ln();
    let mut hits: Vec<f32> = readings.iter().filter(|r| **r != Reading::Sky).map(|r| log(r.metres())).collect();
    if hits.len() * 4 < n || !readings.iter().any(|r| matches!(r, Reading::Solid(_))) {
        return None;
    }
    hits.sort_by(f32::total_cmp);
    let trim = hits.len() / 10;
    if hits[hits.len() - 1 - trim] - hits[trim] < MIN_EDGE_SPACING.ln() {
        return None;
    }
    let sky = hits[hits.len() - 1] + SKY_BEYOND.ln();
    let mut values = hits;
    values.resize(n, sky);

    // the split into three neighbouring groups with the least spread within them
    let least = n.div_ceil(20).max(2);
    if n < 3 * least {
        return None;
    }
    let mut sums = vec![(0.0_f64, 0.0_f64)];
    for v in &values {
        let (s, q) = sums[sums.len() - 1];
        sums.push((s + f64::from(*v), q + f64::from(*v) * f64::from(*v)));
    }
    let spread = |from: usize, to: usize| {
        let (s, q) = (sums[to].0 - sums[from].0, sums[to].1 - sums[from].1);
        q - s * s / (to - from) as f64
    };
    let mut best = (f64::INFINITY, least, 2 * least);
    for i in least..=n - 2 * least {
        for j in i + least..=n - least {
            let cost = spread(0, i) + spread(i, j) + spread(j, n);
            if cost < best.0 {
                best = (cost, i, j);
            }
        }
    }
    let (_, i, j) = best;
    let middle = |from: usize, to: usize| ((sums[to].0 - sums[from].0) / (to - from) as f64) as f32;
    let border = |at: usize| ((values[at - 1] + values[at]) * 0.5).exp();
    // (a hair under the factor: the sky alone stands exactly that far out)
    let apart = |a: f32, b: f32| b - a >= MIN_EDGE_SPACING.ln() - 0.001;
    let (near, mid, far) = (middle(0, i), middle(i, j), middle(j, n));
    let (inner, outer) = match (apart(near, mid), apart(mid, far)) {
        (true, true) => (border(i), border(j)),
        // two groups: Mid starts before the one that stands apart
        (false, true) => (border(j), rule.1),
        (true, false) => (border(i), rule.1),
        (false, false) => return None,
    };
    Some(within_sliders(inner, outer))
}

/// The two distances within the sliders' ranges, Far kept past Mid.
fn within_sliders(inner: f32, outer: f32) -> (f32, f32) {
    let inner = inner.clamp(*INNER_RANGE.start(), *INNER_RANGE.end());
    let outer = outer.max(inner * MIN_EDGE_SPACING).min(*OUTER_RANGE.end());
    (inner.min(outer / MIN_EDGE_SPACING), outer)
}

fn differs(a: (f32, f32), b: (f32, f32)) -> bool {
    let far = |x: f32, y: f32| (x / y).ln().abs() > DEAD_ZONE.ln();
    far(a.0, b.0) || far(a.1, b.1)
}

/// The viewer's running state: what was read, and the distances in force.
/// Nothing of it is saved.
#[derive(Debug, Default)]
pub struct Finder {
    /// The last readings of each point, the newest last.
    history: Vec<VecDeque<Reading>>,
    /// The readings last taken, as they came.
    last: Vec<Reading>,
    /// The accepted distances, and whether the scene gave them.
    target: Option<((f32, f32), bool)>,
    /// The distances in force, on their way to the accepted ones.
    shown: Option<(f32, f32)>,
    /// The last reading asked to move; the next one decides.
    pending: bool,
    /// Readings in a row that are of the other kind than the target.
    other_kind: u8,
    camera: Option<Vec3>,
    /// Seconds until the next reading is asked for.
    wait: f32,
    snap: bool,
}

impl Finder {
    /// Where Mid and Far start now; None before the first reading.
    pub fn edges(&self) -> Option<(f32, f32)> {
        self.shown
    }

    /// The readings last taken.
    pub fn last(&self) -> &[Reading] {
        &self.last
    }

    /// Once a frame: eases the distances, and says how many points a side to
    /// read this frame (0: none). `held` (a photo, a film, the loading screen)
    /// leaves everything where it is.
    pub fn step(&mut self, camera: Vec3, dt: f32, points: u32, held: bool) -> u32 {
        if self.camera.replace(camera).is_some_and(|c| c.distance(camera) > JUMP) {
            self.history.clear();
            self.snap = true;
            self.wait = 0.0;
        }
        if held {
            return 0;
        }
        self.ease(dt);
        self.wait -= dt;
        if self.wait > 0.0 {
            return 0;
        }
        self.wait = INTERVAL;
        snap_points(points).isqrt()
    }

    fn ease(&mut self, dt: f32) {
        let (Some(shown), Some((target, _))) = (self.shown, self.target) else {
            return;
        };
        let dt = dt.clamp(0.0, 0.5);
        let share = 1.0 - (-dt / EASE).exp();
        let most = EASE_FASTEST * dt;
        let towards = |from: f32, to: f32| from * ((to / from).ln() * share).clamp(-most, most).exp();
        self.shown = Some(within_sliders(towards(shown.0, target.0), towards(shown.1, target.1)));
    }

    /// Takes a reading made from `from`; one from before a jump of the camera
    /// is left.
    pub fn take(&mut self, readings: Vec<Reading>, from: Vec3, draw_distance: f32, rule: (f32, f32)) {
        if self.camera.is_some_and(|c| c.distance(from) > JUMP) {
            return;
        }
        if readings.len() != self.history.len() {
            self.history = vec![VecDeque::new(); readings.len()];
        }
        let middles: Vec<Reading> = self
            .history
            .iter_mut()
            .zip(&readings)
            .map(|(history, r)| {
                history.push_back(*r);
                if history.len() > HISTORY {
                    history.pop_front();
                }
                let mut sorted: Vec<Reading> = history.iter().copied().collect();
                sorted.sort_by(|a, b| a.metres().total_cmp(&b.metres()));
                sorted[sorted.len() / 2]
            })
            .collect();
        self.last = readings;
        let found = split(&middles, draw_distance, rule);
        self.accept(found.unwrap_or(within_sliders(rule.0, rule.1)), found.is_some());
    }

    fn accept(&mut self, proposal: (f32, f32), from_scene: bool) {
        let snap = std::mem::take(&mut self.snap);
        let Some((target, target_from_scene)) = self.target.filter(|_| !snap) else {
            self.target = Some((proposal, from_scene));
            self.shown = Some(proposal);
            (self.pending, self.other_kind) = (false, 0);
            return;
        };
        if from_scene != target_from_scene {
            self.pending = false;
            self.other_kind += 1;
            if self.other_kind >= KIND_AGREE {
                self.target = Some((proposal, from_scene));
                self.other_kind = 0;
            }
            return;
        }
        self.other_kind = 0;
        if !differs(proposal, target) {
            self.pending = false;
        } else if self.pending {
            self.target = Some((proposal, from_scene));
            self.pending = false;
        } else {
            self.pending = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: (f32, f32) = (5.12, 25.6);

    fn solid(groups: &[(usize, f32)]) -> Vec<Reading> {
        groups
            .iter()
            .flat_map(|&(n, d)| std::iter::repeat_n(Reading::Solid(d), n))
            .collect()
    }

    #[test]
    fn three_depths_are_parted_between_them() {
        for count in [3, 12, 85] {
            let (inner, outer) = split(&solid(&[(count, 2.0), (count, 10.0), (count, 60.0)]), 256.0, RULE).expect("found");
            assert!((inner - (2.0f32 * 10.0).sqrt()).abs() < 0.05, "{inner}");
            assert!((outer - (10.0f32 * 60.0).sqrt()).abs() < 0.3, "{outer}");
        }
    }

    #[test]
    fn the_sky_counts_to_far() {
        let mut r = solid(&[(8, 2.0), (8, 8.0)]);
        r.extend(std::iter::repeat_n(Reading::Sky, 9));
        let (inner, outer) = split(&r, 256.0, RULE).expect("found");
        assert!(inner > 2.0 && inner < 8.0 && outer > 8.0, "{inner} {outer}");
    }

    #[test]
    fn two_depths_give_mid_between_them_and_far_by_the_rule() {
        let (inner, outer) = split(&solid(&[(12, 2.0), (13, 9.0)]), 256.0, RULE).expect("found");
        assert!(inner > 2.0 && inner < 9.0, "{inner}");
        assert!((outer - RULE.1).abs() < 0.01, "{outer}");
    }

    #[test]
    fn a_wall_the_sky_and_open_sea_leave_the_rule() {
        assert_eq!(split(&solid(&[(25, 3.0)]), 256.0, RULE), None);
        assert_eq!(split(&[Reading::Sky; 25], 256.0, RULE), None);
        let sea: Vec<Reading> = (1..=25).map(|i| Reading::Water(i as f32 * 4.0)).collect();
        assert_eq!(split(&sea, 256.0, RULE), None);
        let mut few = solid(&[(2, 3.0), (2, 30.0)]);
        few.resize(25, Reading::Sky);
        assert_eq!(split(&few, 256.0, RULE), None);
    }

    #[test]
    fn one_stray_point_does_not_move_the_distances() {
        let base = solid(&[(8, 2.0), (8, 10.0), (9, 60.0)]);
        let before = split(&base, 256.0, RULE).expect("found");
        let mut stray = base.clone();
        stray[0] = Reading::Solid(200.0);
        let after = split(&stray, 256.0, RULE).expect("found");
        assert!(!differs(before, after), "{before:?} {after:?}");
    }

    #[test]
    fn what_was_read_stays_within_the_sliders() {
        let (inner, outer) = split(&solid(&[(9, 0.01), (8, 300.0), (8, 4000.0)]), 4096.0, RULE).expect("found");
        assert!(INNER_RANGE.contains(&inner) && OUTER_RANGE.contains(&outer) && outer >= inner * MIN_EDGE_SPACING - 0.001);
    }

    #[test]
    fn water_counts_where_it_is_nearer() {
        assert_eq!(reading(Some(30.0), Some(10.0)), Reading::Water(10.0));
        assert_eq!(reading(Some(5.0), Some(10.0)), Reading::Solid(5.0));
        assert_eq!(reading(None, None), Reading::Sky);
        let down = Vec3::new(0.0, 0.6, -0.8);
        let d = water_distance(20.0, Vec3::new(0.0, 0.0, 24.0), Vec3::new(0.0, 0.0, 24.0), down).expect("met");
        assert!((d - 5.0).abs() < 1e-4, "{d}");
        assert_eq!(water_distance(20.0, Vec3::ZERO, Vec3::new(0.0, 0.0, 24.0), Vec3::Y), None);
    }

    fn fed(finder: &mut Finder, readings: &[Reading], times: usize) {
        for _ in 0..times {
            finder.take(readings.to_vec(), Vec3::ZERO, 256.0, RULE);
            for _ in 0..6 {
                finder.step(Vec3::ZERO, 1.0 / 30.0, 25, false);
            }
        }
    }

    #[test]
    fn a_change_waits_for_a_second_reading_then_eases() {
        let mut f = Finder::default();
        fed(&mut f, &solid(&[(8, 2.0), (8, 10.0), (9, 60.0)]), 3);
        let start = f.edges().expect("read");
        let other = solid(&[(8, 4.0), (8, 20.0), (9, 120.0)]);
        // the middle of three: one other reading is not yet the point's own
        fed(&mut f, &other, 1);
        assert_eq!(f.edges(), Some(start));
        fed(&mut f, &other, 2);
        let moving = f.edges().expect("read");
        assert!(moving.0 > start.0 && moving.0 < 8.9, "{start:?} {moving:?}");
        fed(&mut f, &other, 30);
        let there = f.edges().expect("read");
        assert!((there.0 - 80.0f32.sqrt()).abs() < 0.2, "{there:?}");
    }

    #[test]
    fn a_small_change_moves_nothing() {
        let mut f = Finder::default();
        fed(&mut f, &solid(&[(8, 2.0), (8, 10.0), (9, 60.0)]), 3);
        let start = f.edges();
        fed(&mut f, &solid(&[(8, 2.1), (8, 10.5), (9, 63.0)]), 10);
        assert_eq!(f.edges(), start);
    }

    #[test]
    fn a_jump_is_taken_at_once_and_an_old_reading_is_left() {
        let mut f = Finder::default();
        fed(&mut f, &solid(&[(8, 2.0), (8, 10.0), (9, 60.0)]), 3);
        let start = f.edges();
        let there = Vec3::new(100.0, 0.0, 0.0);
        assert_eq!(f.step(there, 0.03, 25, false), 5);
        let other = solid(&[(8, 4.0), (8, 20.0), (9, 120.0)]);
        f.take(other.clone(), Vec3::ZERO, 256.0, RULE);
        assert_eq!(f.edges(), start);
        f.take(other, there, 256.0, RULE);
        assert!((f.edges().expect("read").0 - 80.0f32.sqrt()).abs() < 0.2);
    }

    #[test]
    fn held_asks_nothing_and_readings_come_five_a_second() {
        let mut f = Finder::default();
        let asked = (0..60).filter(|_| f.step(Vec3::ZERO, 1.0 / 30.0, 256, false) == 16).count();
        assert!((9..=11).contains(&asked), "{asked}");
        assert!((0..60).all(|_| f.step(Vec3::ZERO, 1.0 / 30.0, 9, true) == 0));
    }

    #[test]
    fn a_saved_number_snaps_to_a_grid() {
        assert_eq!(snap_points(0), 9);
        assert_eq!(snap_points(30), 25);
        assert_eq!(snap_points(9999), 256);
        for p in POINTS {
            assert_eq!(p.isqrt() * p.isqrt(), p);
        }
    }
}
