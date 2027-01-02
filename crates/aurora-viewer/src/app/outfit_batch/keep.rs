//! "Keep now" on the batch runner: the marked outfits are worn one after
//! another, each one's pieces are kept for stand-ins instead of a photo, and
//! what we wore is put back. Aurora's own.

use super::*;
use crate::theme::Palette;
use crate::ui::widgets;
use crate::world::inventory::Inventory;
use crate::world::rlva::WearLocks;
use crate::world::standins::keep_now::{Note, Start};
use std::collections::HashMap;
use std::sync::Arc;

/// What a run has beside the batch.
#[derive(Default)]
pub(super) struct Run {
    /// The wear locks as the run began.
    locks: Arc<WearLocks>,
    /// Why Start is not offered, as last looked.
    pub(super) blocked: Option<window::Blocked>,
    /// Why the run ended before its last outfit; none after Stop.
    pub(super) stopped: Option<window::Stopped>,
    /// What we wore as the run began.
    worn: HashSet<Uuid>,
    /// Outfits kept in part: their names and those of the things not kept.
    pub(super) missing: Vec<(String, Vec<String>)>,
    /// Names of what the run put on and cannot take off again.
    pub(super) left: Vec<String>,
}

/// Why `outfit` cannot be put on again yet, as the wear itself would say it:
/// none once it can.
fn put_back_refused(inv: &Inventory, outfit: Uuid, worn: &HashMap<Uuid, u8>) -> Option<String> {
    model::plan(inv, model::Action::Wear(outfit, false), worn).err()
}

/// Whether the outfit just kept is done with and another is still to wear.
pub(super) fn between(entries: &[Entry]) -> bool {
    next(entries).is_some_and(|i| matches!(entries[i].state, State::Waiting))
}

/// Of what is `worn`: what is `locked` on and is not of what we began with.
fn left_on(worn: &HashSet<Uuid>, locked: impl Fn(Uuid) -> bool, began: &HashSet<Uuid>) -> Vec<Uuid> {
    let mut left: Vec<Uuid> = worn.iter().copied().filter(|item| locked(*item) && !began.contains(item)).collect();
    left.sort_unstable();
    left
}

/// What ends a run by itself. `stuck`: something cannot come off that the
/// last outfit brought or a lock from before took hold of; looked at between
/// two outfits, so that the one worn is kept first and a new run goes past it.
fn stop_reason(locked: bool, teleporting: bool, adopted: bool, stuck: bool) -> Option<window::Stopped> {
    if teleporting {
        Some(window::Stopped::Teleport)
    } else if adopted {
        Some(window::Stopped::Adopted)
    } else if locked {
        Some(window::Stopped::Lock)
    } else if stuck {
        Some(window::Stopped::Stuck)
    } else {
        None
    }
}

/// A batch of the run's kind, before its start.
fn keep_batch(entries: Vec<Entry>, settings: &PortraitSettings) -> Batch {
    Batch {
        keep: Some(Run::default()),
        entries,
        phase: Phase::Setup,
        settings: PortraitSettings::opening(settings),
        folder: None,
        start: None,
        start_parts: Vec::new(),
        last_wear: None,
        old_style_worn: None,
        wear: OwnWear::default(),
        rewore: None,
        before: HashSet::new(),
        framed: HashSet::new(),
        checked: None,
        open: true,
        hd_confirm: None,
        hd: None,
    }
}

/// What is said about the note a run left behind.
#[derive(Debug, PartialEq, Eq)]
enum Offer<'a> {
    Nothing,
    /// What we wore is on: the note has done its work.
    Done,
    Ask(&'a Start),
    /// The note does not open: it can only be pressed away.
    Shut,
}

/// `busy`: a run is under way, whose note is rightly there, or we are on the
/// way or adopted and could send nothing.
fn offer<'a>(note: &'a Note, busy: bool, worn: impl FnOnce(&Start) -> bool) -> Offer<'a> {
    match note {
        _ if busy => Offer::Nothing,
        Note::None => Offer::Nothing,
        Note::Shut => Offer::Shut,
        Note::Open(start) if worn(start) => Offer::Done,
        Note::Open(start) => Offer::Ask(start),
    }
}

impl App {
    /// After a run that did not put our outfit back: what we wore, offered.
    /// Nothing is put on without the press.
    pub(crate) fn outfit_keep_back_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let inv = &self.world.inventory;
        // (what we wear is not known before the Current Outfit is read)
        if !model::cof(inv)
            .and_then(|cof| inv.folders.get(&cof))
            .is_some_and(|f| f.state == FetchState::Fetched)
        {
            return;
        }
        let Some(note) = self.standin_keep_now_note() else {
            return;
        };
        let running = self
            .outfit_batch
            .as_ref()
            .is_some_and(|b| matches!(b.phase, Phase::Running { .. } | Phase::Restoring { .. }));
        let busy = running || self.world.teleporting || self.world.adopted_standin().is_some();
        let inv = &self.world.inventory;
        let worn = |start: &Start| model::base(inv) == Some(start.outfit) && (start.parts.is_empty() || body_parts(inv) == start.parts);
        let (text, start) = match offer(&note, busy, worn) {
            Offer::Nothing => return,
            Offer::Done => {
                self.standin_keep_now_back();
                return;
            }
            Offer::Ask(start) => match inv.folders.get(&start.outfit) {
                Some(folder) => {
                    let outfit = folder.info.name.as_str();
                    (
                        aurora_i18n::tr!("standin-keep-now-back-ask", outfit = outfit).to_string(),
                        Some(start.clone()),
                    )
                }
                None => (aurora_i18n::tr!("standin-keep-now-back-gone").to_string(), None),
            },
            Offer::Shut => (aurora_i18n::tr!("standin-keep-now-back-shut").to_string(), None),
        };
        // (a wear of an outfit not all read is refused: asked for, and the
        // button gray with the reason until it is there)
        let refused = start
            .as_ref()
            .and_then(|start| put_back_refused(&self.world.inventory, start.outfit, &self.world.outfit_attachment_points()));
        let reading = refused.is_some();
        if reading {
            self.outfit_keep_read(ctx);
        }
        let (mut put, mut leave) = (false, false);
        egui::Area::new(egui::Id::unique("standin_keep_back"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 80.0))
            .show(ctx, |ui| {
                widgets::overlay(ui, p, egui::Margin::same(14), |ui| {
                    ui.set_width(360.0);
                    ui.label(aurora_i18n::tr!("standin-keep-now-back-title"));
                    ui.label(text.as_str());
                    if let Some(why) = &refused {
                        ui.label(why.as_str());
                        ui.label(aurora_i18n::tr!("standin-keep-now-back-reading"));
                    }
                    ui.horizontal(|ui| {
                        if start.is_some() {
                            ui.add_enabled_ui(!reading, |ui| {
                                put = widgets::flat_button(ui, p, aurora_i18n::tr!("standin-keep-now-back-put")).clicked();
                            });
                        }
                        leave = widgets::flat_button(ui, p, aurora_i18n::tr!("standin-keep-now-back-leave")).clicked();
                    });
                });
            });
        if leave {
            self.standin_keep_now_back();
        } else if put && let Some(start) = start {
            self.outfit_keep_put_back(start);
        }
    }

    /// Ask for what the outfit to be put back holds, at once and then every
    /// few seconds.
    fn outfit_keep_read(&mut self, ctx: &egui::Context) {
        const EVERY: f64 = 5.0;
        let id = egui::Id::unique("standin_keep_back_asked");
        let now = ctx.input(|i| i.time);
        if ctx.data(|d| d.get_temp::<f64>(id)).is_some_and(|at| now - at < EVERY) {
            return;
        }
        ctx.data_mut(|d| d.insert_temp(id, now));
        self.reload_outfit();
        if let Some(Note::Open(start)) = self.standin_keep_now_note() {
            self.world.inventory.retry(start.outfit);
        }
    }

    /// The runner's last step alone: what the note names is put on.
    fn outfit_keep_put_back(&mut self, start: Start) {
        self.outfit_batch = Some(Batch {
            start: Some(start.outfit),
            start_parts: start.parts,
            phase: Phase::Restoring {
                since: Instant::now(),
                step: Restore::Outfit,
            },
            open: false,
            ..keep_batch(Vec::new(), &self.settings.outfit_portrait)
        });
        log::info!("keep now: putting back what we wore");
    }

    /// The run's window over the outfits marked.
    pub(crate) fn outfit_keep_open(&mut self, outfits: Vec<Uuid>) {
        if let Some(b) = &mut self.outfit_batch
            && matches!(b.phase, Phase::Running { .. } | Phase::Restoring { .. })
        {
            b.open = true;
            crate::ui::widgets::open_floater(&self.egui_ctx, window::WINDOW, &mut true);
            return;
        }
        let start = model::base(&self.world.inventory);
        let kept = self.standin_keep_now_kept(&outfits);
        let locks = self.world.rlva_wear_locks();
        let entries: Vec<Entry> = order(&outfits, start)
            .into_iter()
            .filter(|id| self.world.inventory.folders.contains_key(id))
            .map(|outfit| {
                let locked = !locks.folder_allows(outfit, true);
                let empty = self.world.standin_outfit_objects(outfit).is_some_and(|objects| objects.is_empty());
                Entry {
                    outfit,
                    chosen: !locked && !empty,
                    had_picture: kept.contains(&outfit),
                    locked,
                    empty,
                    state: State::Waiting,
                    picture: None,
                }
            })
            .collect();
        log::info!("keep now: opened over {} outfits", entries.len());
        self.outfit_batch = Some(keep_batch(entries, &self.settings.outfit_portrait));
        if let Some(b) = &mut self.outfit_batch {
            b.start = start;
        }
        self.outfit_keep_look();
        crate::ui::widgets::open_floater(&self.egui_ctx, window::WINDOW, &mut true);
    }

    /// Before the start, every frame: whether it can be begun.
    pub(super) fn outfit_keep_look(&mut self) {
        if !self
            .outfit_batch
            .as_ref()
            .is_some_and(|b| b.keep.is_some() && b.phase == Phase::Setup)
        {
            return;
        }
        let blocked = self.outfit_batch_blocked().or_else(|| self.standin_keep_now_blocked());
        if let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) {
            run.blocked = blocked;
        }
    }

    pub(super) fn outfit_keep_start(&mut self) {
        if self.outfit_batch_blocked().is_some() || self.standin_keep_now_blocked().is_some() {
            return;
        }
        if self.outfit_batch.as_ref().is_none_or(|b| next(&b.entries).is_none()) {
            return;
        }
        let Some(outfit) = model::base(&self.world.inventory) else {
            return;
        };
        let start = Start {
            outfit,
            parts: body_parts(&self.world.inventory),
        };
        if let Err(e) = self.standin_keep_now_begin(&start) {
            log::warn!("keep now: not begun, what we wear could not be noted: {e}");
            self.standin_say(aurora_i18n::tr!("standin-keep-now-not-begun"));
            return;
        }
        let locks = self.world.rlva_wear_locks();
        let worn = worn_shown(&self.world);
        let Some(b) = &mut self.outfit_batch else {
            return;
        };
        if let Some(run) = &mut b.keep {
            *run = Run {
                locks,
                worn,
                ..Run::default()
            };
        }
        b.start = Some(start.outfit);
        b.start_parts = start.parts;
        b.rewore = None;
        b.phase = Phase::Running { paused: false };
        log::info!("keep now: started on {} outfits", b.entries.iter().filter(|e| e.chosen).count());
    }

    /// End the run for `reason`: nothing more is worn but what we wore.
    fn outfit_keep_stop(&mut self, reason: window::Stopped) {
        let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) else {
            return;
        };
        run.stopped = Some(reason);
        log::info!("keep now: stopped, {reason:?}");
        self.outfit_batch_stop();
    }

    /// True when the run has just ended by itself. `between`: no outfit is
    /// being worn or kept.
    pub(super) fn outfit_keep_stops(&mut self, between: bool) -> bool {
        let Some(run) = self.outfit_batch.as_ref().and_then(|b| b.keep.as_ref()) else {
            return false;
        };
        let locks = self.world.rlva_wear_locks();
        let locked = locks.tighter_than(&run.locks);
        let stuck = between && !locks.stuck_since(&run.locks).is_empty();
        let reason = stop_reason(locked, self.world.teleporting, self.world.adopted_standin().is_some(), stuck);
        if let Some(reason) = reason {
            self.outfit_keep_stop(reason);
        }
        reason.is_some()
    }

    /// The outfit is kept as far as it could be: how many of its
    /// attachments are not, their names noted for the end.
    fn outfit_keep_done(&mut self, outfit: Uuid, missing: usize) -> Option<State> {
        if !self.outfit_keep_noted(outfit) {
            return None;
        }
        let names = self.standin_keep_now_missing_names(outfit);
        let missing = names.as_ref().map_or(missing, Vec::len);
        if let Some(names) = names.filter(|names| !names.is_empty()) {
            let folder = self.world.inventory.folders.get(&outfit);
            let name = folder.map(|f| f.info.name.clone()).unwrap_or_default();
            if let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) {
                run.missing.push((name, names));
            }
        }
        Some(State::Done { missing })
    }

    /// The names of inventory items, in a fixed order.
    fn outfit_keep_names(&self, items: &[Uuid]) -> Vec<String> {
        let mut names: Vec<String> = items
            .iter()
            .filter_map(|id| self.world.inventory.items.get(id))
            .map(|item| item.name.clone())
            .collect();
        names.sort();
        names
    }

    /// Our outfit is on again: what cannot come off and was not of it is said
    /// by name.
    pub(super) fn outfit_keep_left_on(&mut self) {
        let Some(b) = self.outfit_batch.as_ref() else {
            return;
        };
        let Some(run) = &b.keep else {
            return;
        };
        let mut began = run.worn.clone();
        began.extend(b.start_parts.iter().copied());
        if let Some(start) = b.start {
            began.extend(wearables(&self.world.inventory, start));
        }
        let locks = self.world.rlva_wear_locks();
        let left = left_on(&worn_shown(&self.world), |item| !locks.can_remove(item), &began);
        let names = self.outfit_keep_names(&left);
        if names.is_empty() {
            return;
        }
        log::info!("keep now: {} locked things stay on", names.len());
        let list = names.join(", ");
        self.standin_say(aurora_i18n::tr!("standin-keep-now-left", names = list.as_str()));
        if let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) {
            run.left = names;
        }
    }

    /// The outfit's layers noted; false when that failed, which ends the
    /// run.
    pub(super) fn outfit_keep_noted(&mut self, outfit: Uuid) -> bool {
        let noted = self.standin_note_layers(outfit);
        if let Err(e) = &noted {
            log::warn!("keep now: layers not noted: {e}");
            self.outfit_keep_stop(window::Stopped::NotWritten);
        }
        noted.is_ok()
    }

    /// The outfit is on: its pieces written, then counted in the store.
    pub(super) fn outfit_keep_write(&mut self, outfit: Uuid, since: Instant, asked: bool, missing: usize, now: Instant) -> Option<State> {
        let done = |app: &mut Self| app.outfit_keep_done(outfit, missing);
        let failed = if asked {
            match self.standin_keep_now_answer()? {
                Ok(unwritable) => {
                    let names = self.outfit_keep_names(&unwritable);
                    if !names.is_empty() {
                        let list = names.join(", ");
                        self.standin_say(aurora_i18n::tr!("standin-keep-now-unwritable", names = list.as_str()));
                    }
                    return done(self);
                }
                Err(e) => e,
            }
        } else {
            match self.standin_keep_now_write() {
                Ok(true) => {
                    return Some(State::Keeping {
                        since,
                        asked: true,
                        missing,
                    });
                }
                // (never all here: what an earlier look kept is what there is)
                Ok(false) if now.saturating_duration_since(since) >= LOAD_LIMIT => return done(self),
                Ok(false) => return None,
                Err(e) => e,
            }
        };
        log::warn!("keep now: pieces not kept: {failed}");
        self.outfit_keep_stop(window::Stopped::NotWritten);
        None
    }

    /// Nothing is sent to put the outfit back while we are on the way or
    /// adopted to a stand-in, and its time limit begins after that.
    pub(super) fn outfit_keep_waits_to_restore(&mut self, now: Instant, step: Restore) -> bool {
        let away = self.world.teleporting || self.world.adopted_standin().is_some();
        match &mut self.outfit_batch {
            Some(b) if b.keep.is_some() && away => {
                b.phase = Phase::Restoring { since: now, step };
                true
            }
            _ => false,
        }
    }

    /// "Forget kept pieces": the run, if one is on, wears nothing more.
    pub(crate) fn outfit_keep_forgotten(&mut self) {
        let Some(b) = self.outfit_batch.as_ref().filter(|b| b.keep.is_some()) else {
            return;
        };
        match b.phase {
            Phase::Running { .. } => self.outfit_keep_stop(window::Stopped::Forgotten),
            // (what it says is kept is not any more)
            Phase::Setup => self.outfit_batch = None,
            Phase::Restoring { .. } | Phase::Finished { .. } => {}
        }
    }

    /// A logout, a quit or a lost link: the run is dropped. Its note stays,
    /// so that the next login can offer to put the outfit back.
    pub(crate) fn outfit_keep_left(&mut self) {
        if self.outfit_batch.as_ref().is_some_and(|b| b.keep.is_some()) {
            self.outfit_batch = None;
            self.standin_keep_now_end();
        }
    }

    /// For the demo: whether a run is wearing or putting back, and how many
    /// of the chosen outfits are done.
    pub(crate) fn outfit_keep_seen(&self) -> Option<(bool, usize, usize)> {
        let b = self.outfit_batch.as_ref().filter(|b| b.keep.is_some())?;
        let on = matches!(b.phase, Phase::Running { .. } | Phase::Restoring { .. });
        let chosen = b.entries.iter().filter(|e| e.chosen);
        let done = chosen.clone().filter(|e| matches!(e.state, State::Done { .. })).count();
        Some((on, done, chosen.count()))
    }

    /// Whether the batch under way takes pictures.
    pub(crate) fn outfit_portraits_on(&self) -> bool {
        self.outfit_batch.as_ref().is_some_and(|b| b.keep.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_ends_by_itself_at_a_teleport_an_adoption_or_a_new_lock() {
        assert_eq!(stop_reason(false, false, false, false), None);
        assert_eq!(stop_reason(true, true, true, true), Some(window::Stopped::Teleport));
        assert_eq!(stop_reason(true, false, true, true), Some(window::Stopped::Adopted));
        assert_eq!(stop_reason(true, false, false, true), Some(window::Stopped::Lock));
        assert_eq!(stop_reason(false, false, false, true), Some(window::Stopped::Stuck));
    }

    #[test]
    fn put_back_is_not_offered_before_the_outfit_can_be_worn() {
        use crate::world::inventory::FetchState;
        let mut inv = Inventory::default();
        model::seed_demo(&mut inv, Uuid::from_u128(1));
        let outfit = Uuid::from_u128(702);
        let worn = HashMap::new();
        assert_eq!(put_back_refused(&inv, outfit, &worn), None);
        inv.folders.get_mut(&outfit).expect("outfit").state = FetchState::Unknown;
        assert!(put_back_refused(&inv, outfit, &worn).is_some(), "not read yet");
    }

    #[test]
    fn a_stuck_thing_ends_a_run_only_before_another_outfit() {
        let entry = |state| Entry {
            outfit: Uuid::from_u128(1),
            chosen: true,
            had_picture: false,
            locked: false,
            empty: false,
            state,
            picture: None,
        };
        let done = || State::Done { missing: 0 };
        assert!(between(&[entry(done()), entry(State::Waiting)]));
        assert!(!between(&[entry(done())]), "all kept: nothing was stopped");
        assert!(!between(&[entry(State::Keeping {
            since: Instant::now(),
            asked: true,
            missing: 0
        })]));
    }

    #[test]
    fn what_stays_locked_on_and_was_not_there_before_is_counted() {
        let id = Uuid::from_u128;
        let worn = HashSet::from([id(1), id(2), id(3)]);
        let locked = |item| item != id(3);
        assert_eq!(left_on(&worn, locked, &HashSet::from([id(1)])), vec![id(2)]);
        assert_eq!(left_on(&worn, |_| false, &HashSet::new()), Vec::<Uuid>::new());
    }

    #[test]
    fn the_note_of_a_run_is_offered_and_never_acted_on_by_itself() {
        let start = Start {
            outfit: Uuid::from_u128(1),
            parts: Vec::new(),
        };
        let open = Note::Open(start.clone());
        assert_eq!(offer(&open, false, |_| false), Offer::Ask(&start));
        assert_eq!(offer(&open, false, |_| true), Offer::Done);
        // (a run under way has its note on disk by right)
        assert_eq!(offer(&open, true, |_| false), Offer::Nothing);
        assert_eq!(offer(&open, true, |_| true), Offer::Nothing);
        assert_eq!(offer(&Note::Shut, false, |_| true), Offer::Shut);
        assert_eq!(offer(&Note::Shut, true, |_| true), Offer::Nothing);
        assert_eq!(offer(&Note::None, false, |_| false), Offer::Nothing);
    }

    #[test]
    fn what_only_cannot_come_off_is_not_a_new_lock() {
        let id = Uuid::from_u128;
        let free = WearLocks::default();
        let one = WearLocks::keeping_on([id(1)]);
        let two = WearLocks::keeping_on([id(1), id(2)]);
        // (a worn thing that locks itself is not a new lock, and is named)
        assert!(!one.tighter_than(&free));
        assert!(!two.tighter_than(&one));
        assert_eq!(one.stuck_since(&free), vec![id(1)]);
        assert_eq!(two.stuck_since(&one), vec![id(2)]);
        assert!(one.stuck_since(&two).is_empty());
        assert!(free.stuck_since(&one).is_empty());
    }
}
