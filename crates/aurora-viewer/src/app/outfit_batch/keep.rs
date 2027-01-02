//! "Keep now" on the batch runner: the marked outfits are worn one after
//! another, each one's pieces are kept for stand-ins instead of a photo, and
//! what we wore is put back. Aurora's own.

use super::*;
use crate::theme::Palette;
use crate::ui::widgets;
use crate::world::World;
use crate::world::appearance::complete_for_wear;
use crate::world::rlva::{RulesThen, WearLocks};
use crate::world::standins::keep_now::{Note, Start};
use crate::world::standins::pieces::PieceStore;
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
    /// Names of what brought a lock of its own, which ended the run.
    pub(super) locking: Vec<String>,
    /// The RLVa rules as the run began.
    rules: RulesThen,
    /// Pieces that could not be written in this run.
    unwritable: HashSet<Uuid>,
    /// How long the run has been going, its pauses left out.
    going: Duration,
    ticked: Option<Instant>,
    /// Outfits that were worn and are done with.
    pub(super) worn_done: usize,
}

impl Run {
    fn tick(&mut self, now: Instant, paused: bool) {
        if let Some(before) = self.ticked.replace(now)
            && !paused
        {
            self.going += now.saturating_duration_since(before);
        }
    }

    /// How long `to_wear` outfits take at the pace so far: none before the
    /// first three.
    pub(super) fn time_left(&self, to_wear: usize) -> Option<Duration> {
        const FIRST: usize = 3;
        (self.worn_done >= FIRST && to_wear > 0).then(|| self.going.mul_f64(to_wear as f64 / self.worn_done as f64))
    }
}

/// Whether the outfit we wore can be put on again.
#[derive(Debug, PartialEq, Eq)]
enum PutBack {
    Ready,
    /// The inventory it needs is still being read.
    Reading,
    /// The wear itself would be refused, and this is why.
    Refused(String),
}

/// As the wear itself would have it, with the account's own attachment limit.
fn put_back_state(world: &World, outfit: Uuid) -> PutBack {
    let inv = &world.inventory;
    let wear = model::Action::Wear(outfit, false);
    match model::plan_limited(inv, wear, &world.outfit_attachment_points(), world.attachment_limit()) {
        Ok(_) => PutBack::Ready,
        Err(why) => {
            let read = model::cof(inv).is_some_and(|cof| complete_for_wear(inv, cof)) && complete_for_wear(inv, outfit);
            if read { PutBack::Refused(why) } else { PutBack::Reading }
        }
    }
}

/// The offer after a run that did not put our outfit back. Returned: whether
/// "Put back" and "Leave it" were pressed.
fn put_back_window(ctx: &egui::Context, p: &Palette, text: &str, put_back: Option<&PutBack>) -> (bool, bool) {
    let (mut put, mut leave) = (false, false);
    egui::Area::new(egui::Id::unique("standin_keep_back"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 80.0))
        .show(ctx, |ui| {
            widgets::overlay(ui, p, egui::Margin::same(14), |ui| {
                ui.set_width(360.0);
                ui.label(aurora_i18n::tr!("standin-keep-now-back-title"));
                ui.label(text);
                match put_back {
                    Some(PutBack::Reading) => {
                        ui.label(aurora_i18n::tr!("standin-keep-now-back-reading"));
                    }
                    Some(PutBack::Refused(why)) => {
                        ui.label(why.as_str());
                    }
                    Some(PutBack::Ready) | None => {}
                }
                ui.horizontal(|ui| {
                    if let Some(state) = put_back {
                        ui.add_enabled_ui(*state == PutBack::Ready, |ui| {
                            put = widgets::flat_button(ui, p, aurora_i18n::tr!("standin-keep-now-back-put")).clicked();
                        });
                    }
                    leave = widgets::flat_button(ui, p, aurora_i18n::tr!("standin-keep-now-back-leave")).clicked();
                });
            });
        });
    (put, leave)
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

/// Whether the run ends before going on, and what brought a lock of its own:
/// such a lock ends the run only between two outfits, as a stuck thing does.
fn stop_for(world: &World, run: &Run, between: bool) -> (Option<window::Stopped>, Vec<Uuid>) {
    let locks = world.rlva_wear_locks();
    let tighter = locks.tighter_than(&run.locks);
    let own = if tighter {
        world.rlva_locks_brought(&run.rules, &run.worn)
    } else {
        None
    };
    let locked = tighter && own.is_none();
    let own = own.unwrap_or_default();
    let stuck = between && (!own.is_empty() || !locks.stuck_since(&run.locks).is_empty());
    let reason = stop_reason(locked, world.teleporting, world.adopted_standin().is_some(), stuck);
    (reason, own)
}

/// How an outfit of `total` attachments ends when `missing` of them are not
/// kept.
fn kept_state(total: usize, missing: usize) -> State {
    if total > 0 && missing >= total {
        let reason = aurora_i18n::tr!("standin-keep-now-nothing");
        State::Failed(reason.to_string())
    } else {
        State::Done { missing }
    }
}

/// What a write fault that is not one piece's does to the run: none when the
/// run can go on.
fn note_fault(store: &PieceStore, e: &std::io::Error) -> Option<window::Stopped> {
    if e.kind() == std::io::ErrorKind::StorageFull {
        return Some(window::Stopped::DiskFull);
    }
    match store.takes_files(0) {
        Ok(()) => None,
        Err(none) => Some(written(&none)),
    }
}

/// Why a run that could not write ends.
fn written(e: &std::io::Error) -> window::Stopped {
    if e.kind() == std::io::ErrorKind::StorageFull {
        window::Stopped::DiskFull
    } else {
        window::Stopped::NotWritten
    }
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
        let put_back = start.as_ref().map(|start| put_back_state(&self.world, start.outfit));
        if put_back == Some(PutBack::Reading) {
            self.outfit_keep_read(ctx);
        }
        let (put, leave) = put_back_window(ctx, p, &text, put_back.as_ref());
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
        let rules = self.world.rlva_rules_now();
        let worn = worn_shown(&self.world);
        let Some(b) = &mut self.outfit_batch else {
            return;
        };
        if let Some(run) = &mut b.keep {
            *run = Run {
                locks,
                rules,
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
        let (reason, own) = stop_for(&self.world, run, between);
        if let Some(reason) = reason {
            // (named now: it may come off again with the outfit we put back)
            if reason == window::Stopped::Stuck && !own.is_empty() {
                let names = self.outfit_keep_names(self.outfit_batch.as_ref().and_then(|b| b.start), &own);
                let list = names.join(", ");
                self.standin_say(aurora_i18n::tr!("standin-keep-now-lock-from", names = list.as_str()));
                if let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) {
                    run.locking = names;
                }
            }
            self.outfit_keep_stop(reason);
        }
        reason.is_some()
    }

    /// One more frame of a run.
    pub(super) fn outfit_keep_tick(&mut self, now: Instant, paused: bool) {
        if let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) {
            run.tick(now, paused);
        }
    }

    fn outfit_keep_unwritable(&self) -> HashSet<Uuid> {
        let run = self.outfit_batch.as_ref().and_then(|b| b.keep.as_ref());
        run.map(|run| run.unwritable.clone()).unwrap_or_default()
    }

    /// Whether everything of `outfit` is kept, so that it need not be worn.
    pub(super) fn outfit_keep_has(&mut self, outfit: Uuid) -> bool {
        let unwritable = self.outfit_keep_unwritable();
        self.standin_keep_now_not_kept(outfit, &unwritable)
            .is_some_and(|(_, left)| left.is_empty())
    }

    /// The outfit is kept as far as it could be: how many of its
    /// attachments are not, their names noted for the end.
    fn outfit_keep_done(&mut self, outfit: Uuid, missing: usize) -> Option<State> {
        if !self.outfit_keep_noted(outfit) {
            return None;
        }
        let unwritable = self.outfit_keep_unwritable();
        let Some((total, left)) = self.standin_keep_now_not_kept(outfit, &unwritable) else {
            return Some(State::Done { missing });
        };
        if !left.is_empty() {
            let names = self.outfit_keep_names(Some(outfit), &left);
            self.outfit_keep_note_missing(outfit, names);
        }
        Some(kept_state(total, left.len()))
    }

    /// For the end of the run: what of `outfit` is not kept.
    fn outfit_keep_note_missing(&mut self, outfit: Uuid, names: Vec<String>) {
        let folder = self.world.inventory.folders.get(&outfit);
        let name = folder.map(|f| f.info.name.clone()).unwrap_or_default();
        if let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) {
            match run.missing.iter_mut().find(|(outfit, _)| *outfit == name) {
                Some((_, there)) => there.extend(names),
                None => run.missing.push((name, names)),
            }
        }
    }

    /// The names of things of the outfit `folder`, one each, in a fixed
    /// order.
    fn outfit_keep_names(&self, folder: Option<Uuid>, items: &[Uuid]) -> Vec<String> {
        let folder = folder.unwrap_or_default();
        let mut names: Vec<String> = items.iter().map(|item| self.world.standin_piece_label(folder, *item)).collect();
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
        if left.is_empty() {
            return;
        }
        let names = self.outfit_keep_names(b.start, &left);
        log::info!("keep now: {} locked things stay on", names.len());
        let list = names.join(", ");
        self.standin_say(aurora_i18n::tr!("standin-keep-now-left", names = list.as_str()));
        if let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) {
            run.left = names;
        }
    }

    /// The outfit's layers noted. False when that ended the run; a note
    /// that alone cannot be written is named, and the run goes on.
    pub(super) fn outfit_keep_noted(&mut self, outfit: Uuid) -> bool {
        let Err(e) = self.standin_note_layers(outfit) else {
            return true;
        };
        log::warn!("keep now: layers not noted: {e}");
        if let Some(reason) = note_fault(&self.standin_piece_store(), &e) {
            self.outfit_keep_stop(reason);
            return false;
        }
        let layers = aurora_i18n::tr!("standin-keep-now-layers").to_string();
        self.outfit_keep_note_missing(outfit, vec![layers]);
        true
    }

    /// The outfit is on: its pieces written, then counted in the store.
    pub(super) fn outfit_keep_write(&mut self, outfit: Uuid, since: Instant, asked: bool, missing: usize, now: Instant) -> Option<State> {
        let done = |app: &mut Self| app.outfit_keep_done(outfit, missing);
        let failed = if asked {
            match self.standin_keep_now_answer()? {
                Ok(unwritable) => {
                    if let Some(run) = self.outfit_batch.as_mut().and_then(|b| b.keep.as_mut()) {
                        run.unwritable.extend(unwritable.iter().copied());
                    }
                    let names = self.outfit_keep_names(Some(outfit), &unwritable);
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
        self.outfit_keep_stop(written(&failed));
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

    /// A world whose saved outfit holds `attachments` things, and whose
    /// account may wear 64.
    fn world_with_outfit_of(attachments: u128) -> (World, Uuid) {
        use aurora_net::inventory::InvItem;
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for event in crate::demo::events() {
            world.apply(event);
        }
        world.second_life = true;
        use aurora_llsd::{Llsd, Map};
        let benefits = Map::from([("attachment_limit".to_owned(), Llsd::Integer(64))]);
        let raw = Map::from([("account_level_benefits".to_owned(), Llsd::Map(benefits))]);
        Arc::make_mut(world.login.as_mut().expect("demo login")).raw = Llsd::Map(raw);
        let agent = world.agent_id;
        model::seed_demo(&mut world.inventory, agent);
        let outfit = Uuid::from_u128(702);
        let items: Vec<InvItem> = (0..attachments)
            .map(|n| InvItem {
                id: Uuid::from_u128(0x5000 + n),
                parent: world.inventory.root,
                name: format!("Piece {n}"),
                asset_type: 6,
                inv_type: 6,
                ..Default::default()
            })
            .collect();
        let links: Vec<_> = items
            .iter()
            .map(|item| aurora_net::outfits::OutfitLink {
                target: item.id,
                name: item.name.clone(),
                desc: String::new(),
                folder: false,
                inv_type: 6,
            })
            .collect();
        world.inventory.add_items(items);
        model::demo_replace(&mut world.inventory, agent, outfit, &links);
        (world, outfit)
    }

    #[test]
    fn put_back_asks_with_the_accounts_own_limit_and_says_why_it_waits() {
        use crate::world::inventory::FetchState;
        let (mut world, outfit) = world_with_outfit_of(40);
        assert_eq!(put_back_state(&world, outfit), PutBack::Ready, "40 of 64");
        Arc::make_mut(world.login.as_mut().expect("login")).raw = Default::default();
        assert!(
            matches!(put_back_state(&world, outfit), PutBack::Refused(_)),
            "40 of 38 is not reading"
        );
        world.inventory.folders.get_mut(&outfit).expect("outfit").state = FetchState::Unknown;
        assert_eq!(put_back_state(&world, outfit), PutBack::Reading);
    }

    #[test]
    fn put_back_says_it_is_reading_only_while_it_is() {
        use crate::ui::widgets::elide_tests::Frames;
        let theme = crate::theme::Theme::default();
        let p = theme.palette();
        let reading = aurora_i18n::tr!("standin-keep-now-back-reading");
        let shown = |state: PutBack| {
            let mut frames = Frames::new();
            let mut texts = Vec::new();
            for _ in 0..3 {
                texts = frames.run(Vec::new(), &mut |ui: &mut egui::Ui| {
                    put_back_window(ui.ctx(), &p, "text", Some(&state));
                });
            }
            texts.into_iter().map(|t| t.source).collect::<Vec<_>>()
        };
        assert!(shown(PutBack::Reading).iter().any(|t| *t == reading));
        let refused = shown(PutBack::Refused("the reason".into()));
        assert!(refused.iter().any(|t| t == "the reason") && refused.iter().all(|t| *t != reading));
        assert!(shown(PutBack::Ready).iter().all(|t| *t != reading));
    }

    #[test]
    fn a_lock_the_worn_outfit_brought_ends_the_run_only_after_it_is_kept() {
        let mut demo = crate::world::rlva::link_lock_tests::linked();
        let say = |world: &mut World, source: Uuid, text: &str| {
            let chat = aurora_net::ChatMessage {
                from_name: "object".to_owned(),
                source_id: source,
                owner_id: Uuid::nil(),
                source_type: aurora_net::ChatSourceType::Object,
                chat_type: aurora_net::ChatType::OwnerSay,
                region: None,
                position: glam::Vec3::ZERO,
                message: text.to_owned(),
            };
            assert!(world.rlva.receive(&chat), "{text}");
        };
        let run = |world: &World, worn: HashSet<Uuid>| Run {
            locks: world.rlva_wear_locks(),
            rules: world.rlva_rules_now(),
            worn,
            ..Run::default()
        };
        // the collar came with this outfit
        let brought = run(&demo.world, HashSet::from([demo.body]));
        say(&mut demo.world, demo.issuer, "@addattach:chest=n");
        assert_eq!(stop_for(&demo.world, &brought, false), (None, vec![demo.collar]), "kept first");
        assert_eq!(
            stop_for(&demo.world, &brought, true),
            (Some(window::Stopped::Stuck), vec![demo.collar])
        );
        // it was on at the start: a new lock, at once
        let there = Run {
            locks: brought.locks.clone(),
            rules: brought.rules.clone(),
            worn: HashSet::from([demo.body, demo.collar]),
            ..Run::default()
        };
        assert_eq!(stop_for(&demo.world, &there, false).0, Some(window::Stopped::Lock));
        // and an object that is nothing we wear
        say(&mut demo.world, Uuid::from_u128(0xFEED), "@addoutfit:shirt=n");
        assert_eq!(stop_for(&demo.world, &brought, false).0, Some(window::Stopped::Lock));
    }

    #[test]
    fn a_thing_gone_from_the_inventory_is_still_said() {
        let (world, outfit) = world_with_outfit_of(1);
        let gone = world.standin_piece_label(outfit, Uuid::from_u128(0xDEAD));
        assert_eq!(gone, aurora_i18n::tr!("standin-keep-now-piece-gone").to_string());
        assert_eq!(world.standin_piece_label(outfit, Uuid::from_u128(0x5000)), "Piece 0");
    }

    #[test]
    fn an_outfit_with_nothing_kept_is_not_one_of_the_kept() {
        assert!(matches!(kept_state(3, 3), State::Failed(_)));
        assert!(matches!(kept_state(3, 2), State::Done { missing: 2 }));
        assert!(matches!(kept_state(0, 0), State::Done { missing: 0 }));
    }

    #[test]
    fn a_layer_note_that_alone_fails_does_not_end_the_run() {
        let account = std::env::temp_dir().join(format!("standin-note-{}", Uuid::new_v4()));
        std::fs::create_dir_all(account.join("pieces")).expect("folder");
        let store = PieceStore::new(account.join("pieces"), aurora_assets::sealed::Key::from_bytes([1; 32]), true);
        let shut = std::io::Error::other("this one");
        assert_eq!(note_fault(&store, &shut), None);
        assert_eq!(
            note_fault(&store, &std::io::ErrorKind::StorageFull.into()),
            Some(window::Stopped::DiskFull)
        );
        let none = PieceStore::new(
            account.join("gone").join("pieces"),
            aurora_assets::sealed::Key::from_bytes([1; 32]),
            true,
        );
        assert_eq!(note_fault(&none, &shut), Some(window::Stopped::NotWritten));
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn the_pace_is_told_after_the_first_outfits_without_the_pauses() {
        let start = Instant::now();
        let mut run = Run::default();
        run.tick(start, false);
        run.tick(start + Duration::from_secs(60), false);
        run.tick(start + Duration::from_secs(600), true);
        run.worn_done = 2;
        assert_eq!(run.time_left(10), None);
        run.worn_done = 3;
        assert_eq!(run.time_left(10), Some(Duration::from_secs(200)));
        assert_eq!(run.time_left(0), None);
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
