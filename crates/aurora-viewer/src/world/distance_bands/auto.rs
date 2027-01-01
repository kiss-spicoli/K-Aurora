//! "From the scene" (Aurora's own): where Mid and Far start. Mid begins at the
//! subject (the point in focus, else our avatar, else what stands at the middle
//! of the picture); Far is found from the distances the camera sees behind it,
//! at a grid of points over the picture. Where no subject is near, the scene
//! gives both. The grid's depth comes from the renderer
//! (`aurora_render::DepthGrid`); here the two distances are taken from it and
//! kept calm while things move.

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
/// A subject farther than this is part of a landscape: the scene decides Mid.
const LANDSCAPE: f32 = 20.0;
/// From `LANDSCAPE` to this many times it, the subject's distances give way to
/// the scene's.
const HANDOVER: f32 = 1.25;
/// Mid's soft change is over this many metres before the subject.
const LEAD: f32 = 0.5;
/// The soft change reaches from the edge divided by this to the edge times it
/// (`aurora_render::DistanceBands::EDGE_BLEND_RATIO`).
const SOFT: f32 = 1.25;
/// What is this many times farther than the subject is behind it.
const BEHIND: f32 = 1.3;
/// Each stretch of distance, this factor long, counts once however many
/// points see it: a wide floor or a large wall pulls no harder than a figure.
const STRETCH: f32 = 1.3;
/// A grouping stays until a new one has less than this share of its spread.
const KEEP: f64 = 0.9;
/// A Mid given by a known subject follows it beyond this factor.
const FOLLOW: f32 = 1.02;
/// The scene stands still when what the last `SETTLE` readings ask for by
/// themselves (three seconds of them) lies within the factor `STEADY`.
const SETTLE: usize = 15;
const STEADY: f32 = 1.02;
/// Towards what a still scene asks for, the distances move this much (as a
/// logarithm, 0.5 %) in a second: too slowly to be seen.
const CREEP: f32 = 0.005;
/// After a start or a jump of the camera, things are still arriving: what is
/// read is taken as it comes until the scene first stands still, for this many
/// readings (15 seconds) at most.
const ARRIVING: u16 = 75;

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
        .map(|i| reading_at(grid.camera, grid.point(i), grid.ray(i), water_height))
        .collect()
}

fn reading_at(camera: Vec3, point: Option<Vec3>, ray: Option<(Vec3, Vec3)>, water_height: Option<f32>) -> Reading {
    let solid = point.map(|p| p.distance(camera));
    let water = water_height
        .filter(|h| camera.z > *h)
        .zip(ray)
        .and_then(|(h, (origin, dir))| water_distance(h, camera, origin, dir));
    reading(solid, water)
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

/// Distances as logarithms, sorted, each stretch of them weighing one.
struct Weighed {
    values: Vec<f32>,
    /// Running sums of weight, weight x value and weight x value squared.
    sums: Vec<[f64; 3]>,
}

impl Weighed {
    fn new(values: Vec<f32>) -> Self {
        let stretch = |v: f32| (v / STRETCH.ln()).floor() as i32;
        let mut sums = vec![[0.0_f64; 3]];
        for v in &values {
            let count = values.iter().filter(|o| stretch(**o) == stretch(*v)).count();
            let (w, v) = (1.0 / count as f64, f64::from(*v));
            let [m, s, q] = sums[sums.len() - 1];
            sums.push([m + w, s + w * v, q + w * v * v]);
        }
        Weighed { values, sums }
    }

    fn part(&self, from: usize, to: usize) -> [f64; 3] {
        std::array::from_fn(|k| self.sums[to][k] - self.sums[from][k])
    }

    fn spread(&self, from: usize, to: usize) -> f64 {
        let [m, s, q] = self.part(from, to);
        q - s * s / m
    }

    fn middle(&self, from: usize, to: usize) -> f32 {
        let [m, s, _] = self.part(from, to);
        (s / m) as f32
    }

    fn border(&self, at: usize) -> f32 {
        ((self.values[at - 1] + self.values[at]) * 0.5).exp()
    }

    /// How many values lie at or before `edge` metres.
    fn before(&self, edge: f32) -> usize {
        self.values.iter().filter(|v| **v <= edge.ln()).count()
    }
}

fn log_metres(r: &Reading, draw_distance: f32) -> f32 {
    r.metres().clamp(0.1, draw_distance.max(1.0)).ln()
}

/// Where Mid and Far start by the scene alone; None where it has no say (few
/// things, all at one distance, only water) and the draw distance's rule
/// `rule` stands. The sky is no group of its own. `kept` is the split in force.
pub fn split(readings: &[Reading], draw_distance: f32, rule: (f32, f32), kept: Option<(f32, f32)>) -> Option<(f32, f32)> {
    let n = readings.len();
    let mut hits: Vec<f32> = readings
        .iter()
        .filter(|r| **r != Reading::Sky)
        .map(|r| log_metres(r, draw_distance))
        .collect();
    if hits.len() * 4 < n || !readings.iter().any(|r| matches!(r, Reading::Solid(_))) {
        return None;
    }
    hits.sort_by(f32::total_cmp);
    let trim = hits.len() / 10;
    if hits[hits.len() - 1 - trim] - hits[trim] < MIN_EDGE_SPACING.ln() {
        return None;
    }

    // the split into three neighbouring groups with the least spread within them
    let n = hits.len();
    let least = n.div_ceil(20).max(2);
    if n < 3 * least {
        return None;
    }
    let w = Weighed::new(hits);
    let cost = |i: usize, j: usize| w.spread(0, i) + w.spread(i, j) + w.spread(j, n);
    let mut best = (f64::INFINITY, least, 2 * least);
    for i in least..=n - 2 * least {
        for j in i + least..=n - least {
            let c = cost(i, j);
            if c < best.0 {
                best = (c, i, j);
            }
        }
    }
    let (new_cost, mut i, mut j) = best;
    if let Some(kept) = kept {
        // the grouping in force, its borders where the things are now
        let (a, b) = (w.before(kept.0), w.before(kept.1));
        if a >= least && b >= a + least && n >= b + least && new_cost > cost(a, b) * KEEP {
            (i, j) = (a, b);
        }
    }
    // (a hair under the factor: what stands exactly that far out counts)
    let apart = |a: f32, b: f32| b - a >= MIN_EDGE_SPACING.ln() - 0.001;
    let (near, mid, far) = (w.middle(0, i), w.middle(i, j), w.middle(j, n));
    let (inner, outer) = match (apart(near, mid), apart(mid, far)) {
        (true, true) => (w.border(i), w.border(j)),
        // two groups: Mid starts before the one that stands apart
        (false, true) => (w.border(j), rule.1),
        (true, false) => (w.border(i), rule.1),
        (false, false) => return None,
    };
    Some(within_sliders(inner, outer))
}

/// Where Far starts among what lies behind a subject `subject` metres away:
/// between its two groups; None where there is too little behind it.
fn far_behind(readings: &[Reading], subject: f32, draw_distance: f32, kept: Option<f32>) -> Option<f32> {
    let past = (subject * BEHIND).ln();
    let mut hits: Vec<f32> = readings
        .iter()
        .filter(|r| **r != Reading::Sky)
        .map(|r| log_metres(r, draw_distance))
        .filter(|v| *v > past)
        .collect();
    hits.sort_by(f32::total_cmp);
    let n = hits.len();
    if n < 2 || hits[n - 1] - hits[0] < MIN_EDGE_SPACING.ln() {
        return None;
    }
    let w = Weighed::new(hits);
    let cost = |i: usize| w.spread(0, i) + w.spread(i, n);
    let best = (1..n).min_by(|a, b| cost(*a).total_cmp(&cost(*b)))?;
    if let Some(kept) = kept {
        let old = w.before(kept);
        if old > 0 && old < n && cost(best) > cost(old) * KEEP {
            return Some(w.border(old));
        }
    }
    Some(w.border(best))
}

/// What stands at the middle of the picture, metres away: the middle one of
/// what the centre's own points see, sky and water left out. The same whatever
/// the grid's size.
pub fn middle_of_picture(grid: &DepthGrid, water_height: Option<f32>) -> Option<f32> {
    let points = (0..aurora_render::CENTRE_POINTS).map(|k| reading_at(grid.camera, grid.centre_point(k), grid.centre_ray(k), water_height));
    median_solid(points)
}

fn median_solid(readings: impl Iterator<Item = Reading>) -> Option<f32> {
    let mut seen: Vec<f32> = readings
        .filter_map(|r| match r {
            Reading::Solid(d) => Some(d),
            _ => None,
        })
        .collect();
    seen.sort_by(f32::total_cmp);
    seen.get(seen.len() / 2).copied()
}

/// Where the subject's distance came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Who {
    /// The point in focus.
    Focus,
    /// Our avatar, in the picture.
    Avatar,
    /// What stands at the middle of the picture.
    Middle,
}

/// The distances for a subject `subject` metres away (`far` already found
/// behind it), giving way to the scene's `scene` past `LANDSCAPE`.
fn around_subject(subject: f32, far: Option<f32>, scene: (f32, f32), rule: (f32, f32)) -> (f32, f32) {
    let inner = ((subject - LEAD) / SOFT).max(*INNER_RANGE.start());
    // Far's soft change starts behind the subject
    let outer = far.unwrap_or(rule.1).max(SOFT * (subject + LEAD)).max(inner * MIN_EDGE_SPACING);
    let near = within_sliders(inner, outer);
    let share = ((subject - LANDSCAPE) / (LANDSCAPE * (HANDOVER - 1.0))).clamp(0.0, 1.0);
    let blend = |a: f32, b: f32| (a.ln() + (b.ln() - a.ln()) * share).exp();
    within_sliders(blend(near.0, scene.0), blend(near.1, scene.1))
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

/// What one reading asks for: the two distances, whether the scene gave them,
/// whether Mid is a known subject's, and the groupings they come from.
#[derive(Debug, Clone, Copy)]
struct Proposal {
    edges: (f32, f32),
    from_scene: bool,
    follow: bool,
    scene: Option<(f32, f32)>,
    far: Option<f32>,
}

/// `kept_scene` and `kept_far` are the groupings in force, which stay where a
/// new one is hardly better; without them it is what the readings ask for by
/// themselves, whatever was read before.
fn propose(
    readings: &[Reading],
    subject: Option<(Who, f32)>,
    draw_distance: f32,
    rule: (f32, f32),
    kept_scene: Option<(f32, f32)>,
    kept_far: Option<f32>,
) -> Proposal {
    let scene = split(readings, draw_distance, rule, kept_scene);
    match subject {
        Some((who, subject)) if subject <= LANDSCAPE * HANDOVER => {
            let far = far_behind(readings, subject, draw_distance, kept_far);
            let edges = around_subject(subject, far, scene.unwrap_or(within_sliders(rule.0, rule.1)), rule);
            let follow = who != Who::Middle && subject <= LANDSCAPE;
            Proposal {
                edges,
                from_scene: true,
                follow,
                scene,
                far,
            }
        }
        subject => {
            // the draw distance's Mid never lies behind the subject
            let inner = subject.map_or(rule.0, |(_, d)| rule.0.min((d - LEAD) / SOFT));
            let edges = scene.unwrap_or(within_sliders(inner, rule.1));
            Proposal {
                edges,
                from_scene: scene.is_some(),
                follow: false,
                scene,
                far: None,
            }
        }
    }
}

/// The middle of what the last readings ask for by themselves, once there are
/// enough of them and they lie together: the scene stands still.
fn standing(recent: &VecDeque<Proposal>) -> Option<(f32, f32)> {
    if recent.len() < SETTLE {
        return None;
    }
    let from_scene = recent.front()?.from_scene;
    let middle_of = |edge: fn(&Proposal) -> f32| {
        let mut values: Vec<f32> = recent.iter().map(edge).collect();
        values.sort_by(f32::total_cmp);
        (values[values.len() - 1] / values[0] <= STEADY).then(|| values[values.len() / 2])
    };
    let inner = middle_of(|p| p.edges.0)?;
    let outer = middle_of(|p| p.edges.1)?;
    recent
        .iter()
        .all(|p| p.from_scene == from_scene)
        .then(|| within_sliders(inner, outer))
}

/// The viewer's running state: what was read, and the distances in force.
/// Nothing of it is saved.
#[derive(Debug, Default)]
pub struct Finder {
    /// The last readings of each point, the newest last.
    history: Vec<VecDeque<Reading>>,
    /// The last values of `middle_of_picture`, the newest last.
    middle: VecDeque<Option<f32>>,
    /// The distances to go to, and whether the scene gave them.
    target: Option<((f32, f32), bool)>,
    /// The distances in force, on their way to those.
    shown: Option<(f32, f32)>,
    /// The last reading asked to move; the next one decides.
    pending: bool,
    /// Readings in a row that are of the other kind than the target.
    other_kind: u8,
    camera: Option<Vec3>,
    /// Seconds until the next reading is asked for.
    wait: f32,
    snap: bool,
    /// The scene's split in force, and Far's behind the subject.
    kept_scene: Option<(f32, f32)>,
    kept_far: Option<f32>,
    subject: Option<(Who, f32)>,
    /// What the last readings ask for by themselves, the newest last.
    recent: VecDeque<Proposal>,
    /// The scene has stood still since the start or the jump; `read` counts
    /// the readings until then.
    arrived: bool,
    read: u16,
    /// Which of the two distances move slowly towards their targets.
    creep: [bool; 2],
}

impl Finder {
    /// Where Mid and Far start now; None before the first reading.
    pub fn edges(&self) -> Option<(f32, f32)> {
        self.shown
    }

    /// Drops what was read before: the readings and what they leave standing.
    fn clear(&mut self) {
        self.history.clear();
        self.middle.clear();
        (self.kept_scene, self.kept_far) = (None, None);
        self.recent.clear();
        (self.arrived, self.read) = (false, 0);
        self.snap = true;
        self.wait = 0.0;
    }

    /// Once a frame: eases the distances, and says how many points a side to
    /// read this frame (0: none). `held` (a photo, a film, the loading screen)
    /// leaves everything where it is.
    pub fn step(&mut self, camera: Vec3, dt: f32, points: u32, held: bool) -> u32 {
        if self.camera.replace(camera).is_some_and(|c| c.distance(camera) > JUMP) {
            self.clear();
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
        let towards = |from: f32, to: f32, creep: bool| {
            let (share, most) = if creep { (1.0, CREEP * dt) } else { (share, EASE_FASTEST * dt) };
            from * ((to / from).ln() * share).clamp(-most, most).exp()
        };
        let [near, far] = self.creep;
        self.shown = Some(within_sliders(towards(shown.0, target.0, near), towards(shown.1, target.1, far)));
    }

    /// Takes a reading made from `from`; one from before a jump of the camera
    /// is left. `known` is the subject the viewer knows of (the point in
    /// focus or our avatar, in the picture) and its distance.
    pub fn take(
        &mut self,
        readings: Vec<Reading>,
        middle: Option<f32>,
        known: Option<(Who, f32)>,
        from: Vec3,
        draw_distance: f32,
        rule: (f32, f32),
    ) {
        if self.camera.is_some_and(|c| c.distance(from) > JUMP) {
            return;
        }
        if readings.len() != self.history.len() {
            self.history = vec![VecDeque::new(); readings.len()];
            self.recent.clear();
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
        self.middle.push_back(middle);
        if self.middle.len() > HISTORY {
            self.middle.pop_front();
        }
        let mut seen: Vec<Option<f32>> = self.middle.iter().copied().collect();
        seen.sort_by(|a, b| a.unwrap_or(f32::INFINITY).total_cmp(&b.unwrap_or(f32::INFINITY)));
        let middle = seen[seen.len() / 2];
        self.subject = known.or_else(|| middle.map(|d| (Who::Middle, d)));
        let own = propose(&middles, self.subject, draw_distance, rule, None, None);
        self.recent.push_back(own);
        if self.recent.len() > SETTLE {
            self.recent.pop_front();
        }
        let still = standing(&self.recent);
        if !self.arrived {
            self.read += 1;
            self.arrived = still.is_some() || self.read >= ARRIVING;
            self.take_as_read(own);
            return;
        }
        match still {
            Some(still) if self.free_to_creep() => self.creep_to(still, own),
            _ => {
                let held = propose(&middles, self.subject, draw_distance, rule, self.kept_scene, self.kept_far);
                (self.kept_scene, self.kept_far) = (held.scene, held.far);
                self.accept(held);
            }
        }
    }

    /// What is read is where to go, at the usual speed: the first reading
    /// after a start or a jump at once.
    fn take_as_read(&mut self, own: Proposal) {
        self.target = Some((own.edges, own.from_scene));
        (self.kept_scene, self.kept_far) = (own.scene, own.far);
        if std::mem::take(&mut self.snap) || self.shown.is_none() {
            self.shown = Some(own.edges);
        }
        (self.pending, self.other_kind) = (false, 0);
        self.creep = [false; 2];
    }

    /// Whether neither distance is on a fast way: each has arrived or creeps.
    fn free_to_creep(&self) -> bool {
        let (Some(shown), Some((target, _))) = (self.shown, self.target) else {
            return false;
        };
        let there = |a: f32, b: f32| (a / b).ln().abs() <= STEADY.ln();
        (self.creep[0] || there(shown.0, target.0)) && (self.creep[1] || there(shown.1, target.1))
    }

    /// The scene stands still: what it asks for by itself is where to go,
    /// slowly, and its own groupings are the ones in force from here. So the
    /// same view ends at the same distances whatever was read before.
    fn creep_to(&mut self, still: (f32, f32), own: Proposal) {
        self.target = Some((still, own.from_scene));
        (self.kept_scene, self.kept_far) = (own.scene, own.far);
        (self.pending, self.other_kind) = (false, 0);
        self.creep = [true; 2];
    }

    /// A change of the scene: a target within `DEAD_ZONE` stays, beyond it two
    /// readings in a row move it. A Mid that is a known subject's is taken as
    /// it comes.
    fn accept(&mut self, proposal: Proposal) {
        let Some((target, target_from_scene)) = self.target else {
            self.take_as_read(proposal);
            return;
        };
        let Proposal {
            edges, from_scene, follow, ..
        } = proposal;
        if from_scene != target_from_scene {
            self.pending = false;
            self.other_kind += 1;
            if self.other_kind >= KIND_AGREE {
                self.target = Some((edges, from_scene));
                self.creep = [false; 2];
                self.other_kind = 0;
            }
            return;
        }
        self.other_kind = 0;
        let mut target = target;
        if follow && (edges.0 / target.0).ln().abs() > FOLLOW.ln() {
            target.0 = edges.0;
            self.target = Some((target, from_scene));
            self.creep[0] = false;
        }
        if !differs(edges, target) {
            self.pending = false;
        } else if self.pending {
            self.target = Some((edges, from_scene));
            self.creep = [false; 2];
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
    /// A subject far enough that the scene alone decides.
    const AFAR: Option<(Who, f32)> = Some((Who::Avatar, 100.0));

    fn solid(groups: &[(usize, f32)]) -> Vec<Reading> {
        groups
            .iter()
            .flat_map(|&(n, d)| std::iter::repeat_n(Reading::Solid(d), n))
            .collect()
    }

    #[test]
    fn three_depths_are_parted_between_them() {
        for count in [3, 12, 85] {
            let (inner, outer) = split(&solid(&[(count, 2.0), (count, 10.0), (count, 60.0)]), 256.0, RULE, None).expect("found");
            assert!((inner - (2.0f32 * 10.0).sqrt()).abs() < 0.05, "{inner}");
            assert!((outer - (10.0f32 * 60.0).sqrt()).abs() < 0.3, "{outer}");
        }
    }

    #[test]
    fn the_sky_is_no_group_of_its_own() {
        let two = solid(&[(8, 2.0), (8, 8.0)]);
        let mut with_sky = two.clone();
        with_sky.extend(std::iter::repeat_n(Reading::Sky, 9));
        assert_eq!(split(&with_sky, 256.0, RULE, None), split(&two, 256.0, RULE, None));
    }

    #[test]
    fn two_depths_give_mid_between_them_and_far_by_the_rule() {
        let (inner, outer) = split(&solid(&[(12, 2.0), (13, 9.0)]), 256.0, RULE, None).expect("found");
        assert!(inner > 2.0 && inner < 9.0, "{inner}");
        assert!((outer - RULE.1).abs() < 0.01, "{outer}");
    }

    #[test]
    fn a_wall_the_sky_and_open_sea_leave_the_rule() {
        assert_eq!(split(&solid(&[(25, 3.0)]), 256.0, RULE, None), None);
        assert_eq!(split(&[Reading::Sky; 25], 256.0, RULE, None), None);
        let sea: Vec<Reading> = (1..=25).map(|i| Reading::Water(i as f32 * 4.0)).collect();
        assert_eq!(split(&sea, 256.0, RULE, None), None);
        let mut few = solid(&[(2, 3.0), (2, 30.0)]);
        few.resize(25, Reading::Sky);
        assert_eq!(split(&few, 256.0, RULE, None), None);
    }

    #[test]
    fn one_stray_point_does_not_move_the_distances() {
        let base = solid(&[(8, 2.0), (8, 10.0), (9, 60.0)]);
        let before = split(&base, 256.0, RULE, None).expect("found");
        let mut stray = base.clone();
        stray[0] = Reading::Solid(200.0);
        let after = split(&stray, 256.0, RULE, None).expect("found");
        assert!(!differs(before, after), "{before:?} {after:?}");
    }

    #[test]
    fn what_was_read_stays_within_the_sliders() {
        let (inner, outer) = split(&solid(&[(9, 0.01), (8, 300.0), (8, 4000.0)]), 4096.0, RULE, None).expect("found");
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
            finder.take(readings.to_vec(), None, AFAR, Vec3::ZERO, 256.0, RULE);
            for _ in 0..6 {
                finder.step(Vec3::ZERO, 1.0 / 30.0, 25, false);
            }
        }
    }

    #[test]
    fn a_change_waits_for_a_second_reading_then_eases() {
        let mut f = Finder::default();
        fed(&mut f, &solid(&[(8, 2.0), (8, 10.0), (9, 60.0)]), SETTLE);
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

    /// The three groups of the tests, all `by` times as far.
    fn groups(by: f32) -> Vec<Reading> {
        solid(&[(8, 2.0 * by), (8, 10.0 * by), (9, 60.0 * by)])
    }

    /// What a finder that has read nothing else says of `readings`.
    fn by_itself(readings: &[Reading]) -> (f32, f32) {
        let mut f = Finder::default();
        fed(&mut f, readings, SETTLE);
        f.edges().expect("read")
    }

    fn same(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 / b.0).ln().abs() < 0.001 && (a.1 / b.1).ln().abs() < 0.001
    }

    #[test]
    fn a_small_change_is_followed_too_slowly_to_be_seen() {
        let mut f = Finder::default();
        fed(&mut f, &groups(1.0), SETTLE);
        let start = f.edges().expect("read");
        let near = groups(1.05);
        // until the scene has stood still again, nothing moves
        fed(&mut f, &near, SETTLE - 1);
        assert_eq!(f.edges(), Some(start));
        let mut last = start;
        for _ in 0..200 {
            f.take(near.clone(), None, AFAR, Vec3::ZERO, 256.0, RULE);
            for _ in 0..6 {
                f.step(Vec3::ZERO, 1.0 / 30.0, 25, false);
                let now = f.edges().expect("read");
                for (now, before) in [(now.0, last.0), (now.1, last.1)] {
                    assert!((now / before).ln().abs() <= CREEP / 30.0 * 1.01, "{before} {now}");
                }
                last = now;
            }
        }
        assert!(same(last, by_itself(&near)), "{last:?}");
        // (a photo, a film, the loading screen: nothing moves)
        fed(&mut f, &groups(1.1), SETTLE + 5);
        let moving = f.edges();
        for _ in 0..60 {
            assert_eq!(f.step(Vec3::ZERO, 1.0 / 30.0, 25, true), 0);
        }
        assert_eq!(f.edges(), moving);
    }

    #[test]
    fn a_passing_figure_moves_nothing_fast() {
        let mut f = Finder::default();
        fed(&mut f, &groups(1.0), SETTLE);
        let start = f.edges().expect("read");
        let mut passing = groups(1.0);
        passing[..4].fill(Reading::Solid(0.5));
        fed(&mut f, &passing, 10);
        fed(&mut f, &groups(1.0), 5);
        assert_eq!(f.edges(), Some(start));
    }

    #[test]
    fn the_same_view_ends_at_the_same_distances_from_above_and_from_below() {
        let there = groups(1.0);
        let fresh = by_itself(&there);
        for by in [0.93, 1.07] {
            let mut f = Finder::default();
            fed(&mut f, &groups(by), SETTLE);
            fed(&mut f, &there, 300);
            let end = f.edges().expect("read");
            assert!(same(end, fresh), "from {by}: {end:?} {fresh:?}");
        }
    }

    #[test]
    fn a_grouping_read_before_gives_way_once_the_view_stands_still() {
        // four things, which part into three groups in two ways nearly as good
        let four = |a: f32, b: f32, c: f32, d: f32| solid(&[(6, a), (6, b), (6, c), (6, d)]);
        let there = four(2.0, 5.1, 12.5, 32.0);
        let fresh = by_itself(&there);
        for before in [four(2.0, 5.1, 12.5, 14.0), four(4.5, 5.1, 12.5, 32.0)] {
            let mut f = Finder::default();
            fed(&mut f, &before, SETTLE);
            fed(&mut f, &there, 1200);
            let end = f.edges().expect("read");
            assert!(same(end, fresh), "{end:?} {fresh:?}");
        }
    }

    #[test]
    fn the_far_behind_a_subject_does_not_remember_either() {
        let behind = |far: f32| solid(&[(7, 2.0), (6, 5.0), (6, 12.5), (6, far)]);
        let near = Some((Who::Avatar, 2.0));
        let read = |f: &mut Finder, readings: &[Reading], times: usize| {
            for _ in 0..times {
                f.take(readings.to_vec(), None, near, Vec3::ZERO, 256.0, RULE);
                for _ in 0..6 {
                    f.step(Vec3::ZERO, 1.0 / 30.0, 25, false);
                }
            }
        };
        let mut fresh = Finder::default();
        read(&mut fresh, &behind(32.0), SETTLE);
        let fresh = fresh.edges().expect("read");
        let mut f = Finder::default();
        read(&mut f, &behind(14.0), SETTLE);
        read(&mut f, &behind(32.0), 1200);
        let end = f.edges().expect("read");
        assert!(same(end, fresh), "{end:?} {fresh:?}");
    }

    #[test]
    fn another_number_of_points_ends_where_a_start_with_it_does() {
        let few = groups(1.07);
        let many = solid(&[(21, 2.0), (21, 10.0), (22, 60.0)]);
        let fresh = by_itself(&many);
        let mut f = Finder::default();
        fed(&mut f, &few, SETTLE);
        fed(&mut f, &many, 300);
        let end = f.edges().expect("read");
        assert!(same(end, fresh), "{end:?} {fresh:?}");
    }

    #[test]
    fn a_start_does_not_hold_what_it_read_while_things_arrived() {
        let mut f = Finder::default();
        fed(&mut f, &groups(1.1), 3);
        fed(&mut f, &groups(1.0), SETTLE + 10);
        let end = f.edges().expect("read");
        assert!(same(end, by_itself(&groups(1.0))), "{end:?}");
    }

    #[test]
    fn a_jump_is_taken_at_once_and_an_old_reading_is_left() {
        let mut f = Finder::default();
        fed(&mut f, &solid(&[(8, 2.0), (8, 10.0), (9, 60.0)]), 3);
        let start = f.edges();
        let there = Vec3::new(100.0, 0.0, 0.0);
        assert_eq!(f.step(there, 0.03, 25, false), 5);
        let other = solid(&[(8, 4.0), (8, 20.0), (9, 120.0)]);
        f.take(other.clone(), None, AFAR, Vec3::ZERO, 256.0, RULE);
        assert_eq!(f.edges(), start);
        f.take(other, None, AFAR, there, 256.0, RULE);
        assert!((f.edges().expect("read").0 - 80.0f32.sqrt()).abs() < 0.2);
    }

    #[test]
    fn held_asks_nothing_and_readings_come_five_a_second() {
        let mut f = Finder::default();
        let asked = (0..60).filter(|_| f.step(Vec3::ZERO, 1.0 / 30.0, 256, false) == 16).count();
        assert!((9..=11).contains(&asked), "{asked}");
        assert!((0..60).all(|_| f.step(Vec3::ZERO, 1.0 / 30.0, 9, true) == 0));
    }

    /// The soft change of Mid is over before the subject, and Far's starts
    /// behind it.
    fn holds_the_subject(edges: (f32, f32), subject: f32) -> bool {
        edges.0 * SOFT <= subject && edges.1 / SOFT >= subject
    }

    #[test]
    fn mid_begins_at_the_subject_and_far_behind_it() {
        let mut f = Finder::default();
        let scene = solid(&[(8, 1.6), (8, 12.0), (9, 60.0)]);
        for _ in 0..3 {
            f.take(scene.clone(), None, Some((Who::Avatar, 4.0)), Vec3::ZERO, 256.0, RULE);
        }
        let edges = f.edges().expect("read");
        assert!(((edges.0 * SOFT) - 3.5).abs() < 0.01, "{edges:?}");
        assert!((edges.1 - (12.0f32 * 60.0).sqrt()).abs() < 0.3, "{edges:?}");
    }

    #[test]
    fn the_middle_of_the_picture_is_the_subject_without_a_known_one() {
        let centre = [
            Reading::Water(3.0),
            Reading::Solid(6.0),
            Reading::Sky,
            Reading::Solid(9.0),
            Reading::Solid(5.0),
        ];
        assert_eq!(median_solid(centre.into_iter()), Some(6.0));
        assert_eq!(median_solid([Reading::Sky; 9].into_iter()), None);
        // what the grid sees has no say in it
        let mut f = Finder::default();
        let scene = vec![Reading::Solid(30.0); 9];
        f.take(scene, Some(6.0), None, Vec3::ZERO, 256.0, RULE);
        assert_eq!(f.subject, Some((Who::Middle, 6.0)));
    }

    #[test]
    fn a_walk_past_the_landscape_limit_does_not_jump() {
        let mut f = Finder::default();
        let scene = solid(&[(8, 30.0), (8, 90.0), (9, 200.0)]);
        for _ in 0..SETTLE {
            f.take(scene.clone(), None, Some((Who::Avatar, 15.0)), Vec3::ZERO, 256.0, RULE);
        }
        let mut last: Option<(f32, f32)> = None;
        // 15 to 25 m at 1 m/s, five readings a second, thirty frames
        for step in 0..=60 {
            let subject = (15.0 + 0.2 * step as f32).min(25.0);
            f.take(scene.clone(), None, Some((Who::Avatar, subject)), Vec3::ZERO, 256.0, RULE);
            for _ in 0..6 {
                f.step(Vec3::ZERO, 1.0 / 30.0, 25, false);
            }
            let now = f.edges().expect("read");
            if subject <= LANDSCAPE {
                assert!(holds_the_subject(now, subject), "{subject} {now:?}");
            }
            if let Some(before) = last {
                assert!((now.0 / before.0).max(before.0 / now.0) <= 1.16, "{subject} {before:?} {now:?}");
            }
            last = Some(now);
        }
    }

    #[test]
    fn a_nearing_subject_takes_mid_with_it_at_once() {
        let mut f = Finder::default();
        let scene = solid(&[(8, 2.0), (8, 20.0), (9, 60.0)]);
        for (subject, readings) in [(10.0, SETTLE), (9.0, 15)] {
            for _ in 0..readings {
                f.take(scene.clone(), None, Some((Who::Focus, subject)), Vec3::ZERO, 256.0, RULE);
                for _ in 0..6 {
                    f.step(Vec3::ZERO, 1.0 / 30.0, 25, false);
                }
            }
        }
        let now = f.edges().expect("read");
        assert!(holds_the_subject(now, 8.7), "{now:?}");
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
