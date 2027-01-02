//! The steps of a test run over the saved Scenes (K-Aurora#39): each Scene is
//! pictured with the Calibration Reference off, on and off again. This holds
//! the order of the steps and their limits, and nothing of the viewer:
//! `Run::step` takes what is seen now and gives what to do next.

use std::time::{Duration, Instant};

/// Nothing may be loading for this long before a picture.
pub const QUIET: Duration = Duration::from_secs(10);
/// The longest wait for a Scene to load and the exposure to settle.
pub const SETTLE_LIMIT: Duration = Duration::from_secs(120);
/// The longest wait for a teleport to arrive.
pub const ARRIVAL_LIMIT: Duration = Duration::from_secs(120);
/// The longest wait for a picture that was asked for.
pub const PICTURE_LIMIT: Duration = Duration::from_secs(30);
/// Failed Scenes in a row that end the run.
const FAILED_IN_A_ROW: u32 = 2;
/// Exposure readings that must agree, and how closely.
const AGREEING: usize = 3;
const AGREEMENT: f32 = 0.005;

/// One Scene of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub file: String,
    pub region: String,
}

/// The three pictures of a Scene, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shot {
    Before,
    Reference,
    After,
}

impl Shot {
    pub fn reference_on(self) -> bool {
        self == Shot::Reference
    }

    fn next(self) -> Option<Shot> {
        match self {
            Shot::Before => Some(Shot::Reference),
            Shot::Reference => Some(Shot::After),
            Shot::After => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Teleport {
    None,
    Under,
    Failed,
}

/// What is seen at one frame.
#[derive(Debug, Clone)]
pub struct Seen<'a> {
    pub now: Instant,
    /// The region the avatar is in.
    pub region: &'a str,
    pub teleport: Teleport,
    /// Nothing is loading or compiling.
    pub quiet: bool,
    /// The 3D drawing is paused (the card is busy elsewhere): no wait runs.
    pub held: bool,
    /// The auto exposure last read back, and how many have been.
    pub exposure: Option<(u64, f32)>,
    /// The picture asked for has come and is saved.
    pub picture: Option<bool>,
}

/// Why a picture, or a whole Scene, is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    /// The viewer refused to go there or to restore the Scene; its notice.
    Refused(String),
    TeleportFailed,
    NotArrived,
    NotLoaded,
    ExposureNotSettled,
    NoPicture,
}

/// Why the run is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Done,
    /// Two Scenes in a row failed.
    Failing,
    Stopped,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Ask for the teleport to this Scene's region. A refusal is told back by
    /// `Run::refused`.
    Teleport {
        scene: usize,
    },
    /// Switch the Reference, then restore the Scene. A refusal is told back
    /// by `Run::refused`.
    Show {
        scene: usize,
        shot: Shot,
    },
    Take {
        scene: usize,
        shot: Shot,
        exposure: f32,
    },
    /// `shot` None: the whole Scene.
    Note {
        scene: usize,
        shot: Option<Shot>,
        why: Missing,
    },
    /// Give up the run's own teleport under way (the user's Stop).
    CancelTeleport,
    /// Give the Reference choice and the camera back. Said once.
    Finish(End),
}

#[derive(Debug, Clone)]
enum Step {
    Go,
    Arriving { since: Instant },
    Show { shot: Shot },
    Settling(Settling),
    Taking { shot: Shot, since: Instant },
    Over,
}

#[derive(Debug, Clone)]
struct Settling {
    shot: Shot,
    since: Instant,
    quiet_since: Option<Instant>,
    /// The reading current when the Scene was shown: it and those before it
    /// are of another view.
    before: u64,
    /// The latest readings since, newest last.
    readings: Vec<(u64, f32)>,
}

impl Settling {
    fn settled(&self) -> bool {
        let Some(&(_, last)) = self.readings.last() else {
            return false;
        };
        self.readings.len() >= AGREEING && self.readings.iter().all(|&(_, v)| (v - last).abs() <= AGREEMENT * last.abs())
    }
}

#[derive(Debug, Clone)]
pub struct Run {
    items: Vec<Item>,
    scene: usize,
    step: Step,
    /// A picture of the current Scene is missing.
    failed: bool,
    failed_in_a_row: u32,
}

/// How many teleports the run will make from `here`, if each arrives.
pub fn teleports(items: &[Item], here: &str) -> usize {
    let mut at = here;
    let mut count = 0;
    for item in items {
        // (as `app::scenes::whereabouts` compares them)
        if item.region.to_lowercase() != at.to_lowercase() {
            count += 1;
            at = &item.region;
        }
    }
    count
}

impl Run {
    pub fn new(items: Vec<Item>) -> Self {
        Run {
            items,
            scene: 0,
            step: Step::Go,
            failed: false,
            failed_in_a_row: 0,
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The Scene being worked on, counted from 0.
    pub fn scene(&self) -> usize {
        self.scene
    }

    #[cfg(test)]
    pub fn over(&self) -> bool {
        matches!(self.step, Step::Over)
    }

    /// The user's Stop: the run's own teleport under way is given up too.
    pub fn user_stop(&mut self) -> Vec<Do> {
        let arriving = matches!(self.step, Step::Arriving { .. });
        let mut out = self.stop();
        if arriving {
            out.insert(0, Do::CancelTeleport);
        }
        out
    }

    /// What counts as Stop: a teleport of the user's own, a lost connection.
    pub fn stop(&mut self) -> Vec<Do> {
        if matches!(self.step, Step::Over) {
            return Vec::new();
        }
        self.step = Step::Over;
        vec![Do::Finish(End::Stopped)]
    }

    /// The viewer did not do the `Do::Teleport` or `Do::Show` just given: the
    /// Scene is skipped.
    pub fn refused(&mut self, why: String) -> Vec<Do> {
        if matches!(self.step, Step::Over) {
            return Vec::new();
        }
        self.skip(Missing::Refused(why))
    }

    pub fn step(&mut self, seen: &Seen) -> Vec<Do> {
        let scene = self.scene;
        if seen.held {
            match &mut self.step {
                Step::Settling(s) => {
                    s.since = seen.now;
                    s.quiet_since = None;
                    s.readings.clear();
                    return Vec::new();
                }
                Step::Taking { since, .. } if seen.picture.is_none() => {
                    *since = seen.now;
                    return Vec::new();
                }
                _ => {}
            }
        }
        match &mut self.step {
            Step::Over => Vec::new(),
            Step::Go => {
                let Some(item) = self.items.get(scene) else {
                    self.step = Step::Over;
                    return vec![Do::Finish(End::Done)];
                };
                if item.region.eq_ignore_ascii_case(seen.region) {
                    self.step = Step::Show { shot: Shot::Before };
                    Vec::new()
                } else {
                    self.step = Step::Arriving { since: seen.now };
                    vec![Do::Teleport { scene }]
                }
            }
            Step::Arriving { since } => {
                let since = *since;
                let there = self.items[scene].region.eq_ignore_ascii_case(seen.region);
                match seen.teleport {
                    Teleport::Failed => self.skip(Missing::TeleportFailed),
                    Teleport::None if there => {
                        self.step = Step::Show { shot: Shot::Before };
                        Vec::new()
                    }
                    _ if seen.now.duration_since(since) >= ARRIVAL_LIMIT => self.skip(Missing::NotArrived),
                    _ => Vec::new(),
                }
            }
            Step::Show { shot } => {
                let shot = *shot;
                let before = seen.exposure.map_or(0, |(number, _)| number);
                self.step = Step::Settling(Settling {
                    shot,
                    since: seen.now,
                    quiet_since: None,
                    before,
                    readings: Vec::new(),
                });
                vec![Do::Show { scene, shot }]
            }
            Step::Settling(s) => {
                if seen.quiet {
                    s.quiet_since.get_or_insert(seen.now);
                } else {
                    s.quiet_since = None;
                }
                if let Some((number, value)) = seen.exposure
                    && number > s.before
                    && s.readings.last().is_none_or(|&(n, _)| number > n)
                {
                    s.readings.push((number, value));
                    if s.readings.len() > AGREEING {
                        s.readings.remove(0);
                    }
                }
                let loaded = s.quiet_since.is_some_and(|t| seen.now.duration_since(t) >= QUIET);
                let exposed = s.settled();
                let shot = s.shot;
                let exposure = s.readings.last().map_or(0.0, |&(_, v)| v);
                if loaded && exposed {
                    self.step = Step::Taking { shot, since: seen.now };
                    vec![Do::Take { scene, shot, exposure }]
                } else if seen.now.duration_since(s.since) >= SETTLE_LIMIT {
                    let why = if loaded { Missing::ExposureNotSettled } else { Missing::NotLoaded };
                    self.missed(shot, why)
                } else {
                    Vec::new()
                }
            }
            Step::Taking { shot, since } => {
                let (shot, since) = (*shot, *since);
                match seen.picture {
                    Some(true) => self.after(shot),
                    Some(false) => self.missed(shot, Missing::NoPicture),
                    None if seen.now.duration_since(since) >= PICTURE_LIMIT => self.missed(shot, Missing::NoPicture),
                    None => Vec::new(),
                }
            }
        }
    }

    fn missed(&mut self, shot: Shot, why: Missing) -> Vec<Do> {
        self.failed = true;
        let mut out = vec![Do::Note {
            scene: self.scene,
            shot: Some(shot),
            why,
        }];
        out.extend(self.after(shot));
        out
    }

    fn after(&mut self, shot: Shot) -> Vec<Do> {
        match shot.next() {
            Some(shot) => {
                self.step = Step::Show { shot };
                Vec::new()
            }
            None => self.next_scene(),
        }
    }

    fn skip(&mut self, why: Missing) -> Vec<Do> {
        self.failed = true;
        let mut out = vec![Do::Note {
            scene: self.scene,
            shot: None,
            why,
        }];
        out.extend(self.next_scene());
        out
    }

    fn next_scene(&mut self) -> Vec<Do> {
        self.failed_in_a_row = if std::mem::take(&mut self.failed) {
            self.failed_in_a_row + 1
        } else {
            0
        };
        self.scene += 1;
        if self.failed_in_a_row >= FAILED_IN_A_ROW && self.scene < self.items.len() {
            self.step = Step::Over;
            return vec![Do::Finish(End::Failing)];
        }
        self.step = Step::Go;
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(regions: &[&str]) -> Vec<Item> {
        regions
            .iter()
            .enumerate()
            .map(|(i, r)| Item {
                file: format!("{i}.json"),
                region: (*r).to_owned(),
            })
            .collect()
    }

    /// A viewer that does what it is told, one second a frame.
    struct World {
        now: Instant,
        region: String,
        teleport: Teleport,
        quiet: bool,
        held: bool,
        settles: bool,
        number: u64,
        picture: Option<bool>,
        refuse_teleport: bool,
        done: Vec<Do>,
    }

    impl World {
        fn new() -> Self {
            World {
                now: Instant::now(),
                region: "Home".to_owned(),
                teleport: Teleport::None,
                quiet: true,
                held: false,
                settles: true,
                number: 0,
                picture: None,
                refuse_teleport: false,
                done: Vec::new(),
            }
        }

        fn frame(&mut self, run: &mut Run) {
            self.now += Duration::from_secs(1);
            self.number += 1;
            let value = if self.settles { 1.0 } else { self.number as f32 };
            let out = run.step(&Seen {
                now: self.now,
                region: &self.region,
                teleport: self.teleport,
                quiet: self.quiet,
                held: self.held,
                exposure: Some((self.number, value)),
                picture: self.picture.take(),
            });
            self.obey(run, out);
        }

        fn obey(&mut self, run: &mut Run, out: Vec<Do>) {
            for act in out {
                self.done.push(act.clone());
                match act {
                    Do::Teleport { scene } if self.refuse_teleport => {
                        assert!(scene < run.items().len());
                        let more = run.refused("no".to_owned());
                        self.obey(run, more);
                    }
                    Do::Teleport { scene } => self.region = run.items()[scene].region.clone(),
                    Do::Take { .. } => self.picture = Some(true),
                    _ => {}
                }
            }
        }

        fn finish(&mut self, run: &mut Run) -> Instant {
            for _ in 0..5000 {
                if run.over() {
                    return self.now;
                }
                self.frame(run);
            }
            panic!("the run does not end");
        }

        fn takes(&self) -> Vec<(usize, Shot)> {
            self.done
                .iter()
                .filter_map(|d| match d {
                    Do::Take { scene, shot, .. } => Some((*scene, *shot)),
                    _ => None,
                })
                .collect()
        }

        fn teleports(&self) -> usize {
            self.done.iter().filter(|d| matches!(d, Do::Teleport { .. })).count()
        }
    }

    #[test]
    fn each_scene_gets_three_pictures_and_the_count_of_teleports_holds() {
        let list = items(&["Home", "Away", "away", "Home"]);
        assert_eq!(teleports(&list, "home"), 2);
        let mut run = Run::new(list);
        let mut world = World::new();
        let start = world.now;
        let end = world.finish(&mut run);
        assert_eq!(world.teleports(), 2);
        assert_eq!(world.takes().len(), 12);
        assert_eq!(world.takes()[..3], [(0, Shot::Before), (0, Shot::Reference), (0, Shot::After)]);
        assert_eq!(world.done.last(), Some(&Do::Finish(End::Done)));
        // nothing is taken before ten quiet seconds
        assert!(end.duration_since(start) >= QUIET * 12);
    }

    #[test]
    fn a_scene_that_never_loads_gets_no_picture_after_the_limit() {
        let mut run = Run::new(items(&["Home"]));
        let mut world = World::new();
        world.quiet = false;
        let start = world.now;
        let end = world.finish(&mut run);
        assert!(world.takes().is_empty());
        assert!(world.done.contains(&Do::Note {
            scene: 0,
            shot: Some(Shot::Reference),
            why: Missing::NotLoaded
        }));
        assert!(end.duration_since(start) >= SETTLE_LIMIT * 3);
    }

    #[test]
    fn a_paused_drawing_uses_none_of_a_scene_s_time() {
        let mut run = Run::new(items(&["Home"]));
        let mut world = World::new();
        world.held = true;
        for _ in 0..500 {
            world.frame(&mut run);
        }
        assert!(world.takes().is_empty());
        world.held = false;
        world.finish(&mut run);
        assert_eq!(world.takes().len(), 3);
        assert!(!world.done.iter().any(|d| matches!(d, Do::Note { .. })));
    }

    #[test]
    fn an_exposure_that_keeps_changing_is_said_to() {
        let mut run = Run::new(items(&["Home"]));
        let mut world = World::new();
        world.settles = false;
        world.finish(&mut run);
        assert!(world.takes().is_empty());
        assert!(world.done.contains(&Do::Note {
            scene: 0,
            shot: Some(Shot::Before),
            why: Missing::ExposureNotSettled
        }));
    }

    #[test]
    fn two_failed_scenes_in_a_row_end_the_run() {
        let mut run = Run::new(items(&["Away", "Far", "Home"]));
        let mut world = World::new();
        world.refuse_teleport = true;
        world.finish(&mut run);
        assert_eq!(world.done.last(), Some(&Do::Finish(End::Failing)));
        assert_eq!(world.teleports(), 2);
        // one failure between successes does not
        let mut run = Run::new(items(&["Away", "Home", "Far", "Home"]));
        let mut world = World::new();
        world.refuse_teleport = true;
        world.finish(&mut run);
        assert_eq!(world.done.last(), Some(&Do::Finish(End::Done)));
        assert_eq!(world.takes().len(), 6);
    }

    #[test]
    fn a_failed_or_lost_teleport_skips_its_scene() {
        for (teleport, why) in [(Teleport::Failed, Missing::TeleportFailed), (Teleport::Under, Missing::NotArrived)] {
            let mut run = Run::new(items(&["Away", "Home"]));
            let mut world = World::new();
            world.teleport = teleport;
            world.frame(&mut run);
            world.region = "Home".to_owned();
            world.frame(&mut run);
            while run.scene() == 0 {
                world.frame(&mut run);
            }
            assert!(world.done.contains(&Do::Note { scene: 0, shot: None, why }));
        }
    }

    #[test]
    fn stop_ends_the_run_at_any_step_and_once() {
        for frames in 0..45 {
            let mut run = Run::new(items(&["Away"]));
            let mut world = World::new();
            for _ in 0..frames {
                world.frame(&mut run);
            }
            let was_over = run.over();
            let expected = if was_over { Vec::new() } else { vec![Do::Finish(End::Stopped)] };
            assert_eq!(run.stop(), expected, "after {frames} frames");
            assert!(run.stop().is_empty());
            let before = world.done.len();
            world.frame(&mut run);
            assert_eq!(world.done.len(), before);
        }
    }

    #[test]
    fn the_users_stop_cancels_only_the_runs_own_teleport_under_way() {
        let going = || {
            let mut run = Run::new(items(&["Away"]));
            let mut world = World::new();
            world.teleport = Teleport::Under;
            world.frame(&mut run);
            (run, world)
        };
        let (mut run, _) = going();
        assert_eq!(run.user_stop(), vec![Do::CancelTeleport, Do::Finish(End::Stopped)]);
        assert!(run.user_stop().is_empty());
        // what only counts as Stop leaves the user's own teleport alone
        let (mut run, _) = going();
        assert_eq!(run.stop(), vec![Do::Finish(End::Stopped)]);
        // arrived: nothing to cancel
        let (mut run, mut world) = going();
        world.teleport = Teleport::None;
        world.frame(&mut run);
        assert_eq!(run.user_stop(), vec![Do::Finish(End::Stopped)]);
    }
}
