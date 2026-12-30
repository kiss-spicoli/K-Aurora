//! The Calibration Reference and the user's sky (`looks`): while it is on, a
//! change of sky, water or time of day is refused, and a notice says so,
//! with one press that switches the Reference off.

use std::time::{Duration, Instant};

use super::*;
use crate::looks::SkyAndWater;
use crate::world::notifications::{Data, Kind, Response};

/// Refusals closer together than this are one gesture (a slider being
/// dragged), which raises one notice.
const GESTURE: Duration = Duration::from_secs(1);

/// Whether a refusal at `now` begins a new gesture.
fn again(last: &mut Option<Instant>, now: Instant) -> bool {
    last.replace(now).is_none_or(|before| now.duration_since(before) > GESTURE)
}

impl App {
    /// Tell the environment whether the Reference is on, and raise the notice
    /// for what it refused since. Every frame, and right after the Reference
    /// was switched.
    pub(super) fn follow_reference(&mut self) {
        let on = crate::looks::reference_on(&self.settings);
        self.world.eep.reference_held = on;
        let refused = self.world.eep.take_reference_refused();
        if !on {
            self.reference_refused_at = None;
            self.withdraw_reference_notice();
        } else if refused && again(&mut self.reference_refused_at, Instant::now()) {
            self.withdraw_reference_notice();
            self.world.notifications.push(
                Kind::Alert,
                aurora_i18n::tr!("looks-reference"),
                aurora_i18n::tr!("reference-holds-body"),
                Data::ReferenceHolds,
            );
            // the photo mode's full frame shows no notice (a camera preset's
            // light is refused there too): its own line says why
            if self.photo_full_frame() {
                let why = aurora_i18n::tr!("reference-holds-lighting");
                if self.viewfinder_on() {
                    let now = self.egui_ctx.input(|i| i.time);
                    self.snapshots.vf.say(why, false, now);
                } else {
                    self.snapshots.say(why.into(), false);
                }
            }
        }
    }

    fn withdraw_reference_notice(&mut self) {
        self.world.notifications.list.retain(|n| !matches!(n.data, Data::ReferenceHolds));
    }

    /// The press that switches the Reference off, on the notice and beside
    /// Personal lighting's grayed sky: the user's own settings are back, and
    /// the change is theirs to make again.
    pub(super) fn switch_reference_off(&mut self) {
        crate::looks::set_reference(&mut self.settings, false);
        self.follow_reference();
        self.folders.settings_changed = true;
    }

    /// The notice's buttons. The card itself goes with the usual answer.
    pub(super) fn reference_notice_answer(&mut self, id: u64, r: &Response) {
        let ours = self
            .world
            .notifications
            .list
            .iter()
            .any(|n| n.id == id && matches!(n.data, Data::ReferenceHolds));
        if ours && matches!(r, Response::Accept) {
            self.switch_reference_off();
        }
    }

    /// The sky and water settings before the windows of a UI pass, while the
    /// Reference is on.
    pub(super) fn sky_before_windows(&self) -> Option<SkyAndWater> {
        crate::looks::reference_on(&self.settings).then(|| SkyAndWater::of(&self.settings))
    }

    /// Put back what a window of the pass changed of them under the
    /// Reference, and say why.
    pub(super) fn put_sky_back(&mut self, before: Option<SkyAndWater>) {
        if let Some(before) = before
            && crate::looks::reference_on(&self.settings)
            && before.keep(&mut self.settings)
        {
            self.world.eep.user_refused();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, GESTURE, Instant, again};

    #[test]
    fn a_drag_raises_one_notice_and_a_later_press_another() {
        let start = Instant::now();
        let mut last = None;
        assert!(again(&mut last, start));
        // still dragging
        assert!(!again(&mut last, start + Duration::from_millis(16)));
        assert!(!again(&mut last, start + GESTURE));
        // the gesture lasts as long as refusals keep coming
        assert!(!again(&mut last, start + GESTURE + GESTURE / 2));
        // a press after a pause
        assert!(again(&mut last, start + GESTURE * 4));
    }
}
