//! "Keep now" on the batch runner: the marked outfits are worn one after
//! another, each one's pieces are kept for stand-ins instead of a photo, and
//! what we wore is put back. Aurora's own.

use super::*;
use crate::world::rlva::WearLocks;
use crate::world::standins::keep_now::Start;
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
}

/// What ends a run by itself.
fn stop_reason(locked: bool, teleporting: bool, adopted: bool) -> Option<window::Stopped> {
    if teleporting {
        Some(window::Stopped::Teleport)
    } else if adopted {
        Some(window::Stopped::Adopted)
    } else if locked {
        Some(window::Stopped::Lock)
    } else {
        None
    }
}

impl App {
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
        self.outfit_batch = Some(Batch {
            keep: Some(Run::default()),
            entries,
            phase: Phase::Setup,
            settings: PortraitSettings::opening(&self.settings.outfit_portrait),
            folder: None,
            start,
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
        });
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
        let Some(b) = &mut self.outfit_batch else {
            return;
        };
        if let Some(run) = &mut b.keep {
            run.locks = locks;
            run.stopped = None;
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

    /// True when the run has just ended by itself.
    pub(super) fn outfit_keep_stops(&mut self) -> bool {
        let Some(run) = self.outfit_batch.as_ref().and_then(|b| b.keep.as_ref()) else {
            return false;
        };
        let locked = self.world.rlva_wear_locks().tighter_than(&run.locks);
        let reason = stop_reason(locked, self.world.teleporting, self.world.adopted_standin().is_some());
        if let Some(reason) = reason {
            self.outfit_keep_stop(reason);
        }
        reason.is_some()
    }

    /// The outfit is on: its pieces written, then counted in the store.
    pub(super) fn outfit_keep_write(&mut self, outfit: Uuid, since: Instant, asked: bool, missing: usize, now: Instant) -> Option<State> {
        let done = |app: &mut Self| State::Done {
            missing: app.standin_keep_now_missing(outfit).unwrap_or(missing),
        };
        let failed = if asked {
            match self.standin_keep_now_answer()? {
                Ok(()) => return Some(done(self)),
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
                Ok(false) => return (now.saturating_duration_since(since) >= LOAD_LIMIT).then(|| done(self)),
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
        assert_eq!(stop_reason(false, false, false), None);
        assert_eq!(stop_reason(true, true, true), Some(window::Stopped::Teleport));
        assert_eq!(stop_reason(true, false, true), Some(window::Stopped::Adopted));
        assert_eq!(stop_reason(true, false, false), Some(window::Stopped::Lock));
    }

    #[test]
    fn only_a_lock_that_was_not_there_ends_a_run() {
        let id = Uuid::from_u128;
        let free = WearLocks::default();
        let one = WearLocks::keeping_on([id(1)]);
        let two = WearLocks::keeping_on([id(1), id(2)]);
        assert!(!free.tighter_than(&free));
        assert!(one.tighter_than(&free));
        assert!(!one.tighter_than(&one));
        assert!(two.tighter_than(&one));
        assert!(!one.tighter_than(&two));
        assert!(!free.tighter_than(&one));
    }
}
