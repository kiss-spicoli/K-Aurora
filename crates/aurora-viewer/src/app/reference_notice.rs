//! The Calibration Reference and the user's sky (`looks`): while it is on, a
//! change of sky, water or time of day is refused, and a notice says so,
//! with one press that switches the Reference off.

use std::time::{Duration, Instant};

use super::*;
use crate::looks::SkyAndWater;
use crate::settings::Settings;
use crate::world::eep_env::EnvSelector;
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
        sky_before(&self.settings)
    }

    /// Put back what a window of the pass changed of them under the
    /// Reference, and say why.
    pub(super) fn put_sky_back(&mut self, before: Option<SkyAndWater>) {
        put_sky_back(&mut self.settings, &mut self.world.eep, before);
    }
}

fn sky_before(settings: &Settings) -> Option<SkyAndWater> {
    crate::looks::reference_on(settings).then(|| SkyAndWater::of(settings))
}

fn put_sky_back(settings: &mut Settings, eep: &mut EnvSelector, before: Option<SkyAndWater>) {
    if let Some(before) = before
        && crate::looks::reference_on(settings)
        && before.keep(settings)
    {
        eep.user_refused();
    }
}

/// The windows of one UI pass, under the Reference with the sky and water kept
/// as they were. `state` gives the settings, the environment and the time of
/// day the panels show; `replaced` says that the pass put other settings in
/// the place of all of them (a backup, a reset, its undo), which is kept whole.
///
/// The settings' time of day follows the panels' before anything is kept: a
/// sky of the user's that replaced a preset since the last pass (a script's,
/// one picked earlier that has only now loaded) is no window's change.
pub(super) fn windows_pass<C, R>(
    context: &mut C,
    state: fn(&mut C) -> (&mut Settings, &mut EnvSelector, u8),
    windows: impl FnOnce(&mut C) -> R,
    replaced: fn(&R) -> bool,
) -> R {
    let (settings, eep, shown) = state(context);
    settings.time_of_day = eep.session_time_of_day(shown);
    let before = sky_before(settings);
    let out = windows(context);
    let (settings, eep, _) = state(context);
    if !replaced(&out) {
        put_sky_back(settings, eep, before);
    }
    out
}

/// Preferences changed the time of day of the settings (`before`: as it was).
/// The panels hold it and write it back later in the frame, so it goes to them
/// first (#742). `replaced`: all the settings were put in place at once, and
/// their time of day with them, whether the Reference is on or not.
pub(super) fn preferences_time(settings: &mut Settings, eep: &mut EnvSelector, panel: &mut u8, before: u8, replaced: bool) {
    if settings.time_of_day == before {
        return;
    }
    if replaced {
        // taken now, before the environment hears of a Reference that came
        // back with these settings
        eep.reference_held = false;
        eep.set_time_of_day(settings.time_of_day);
    } else if crate::looks::reference_on(settings) && eep.user_refused() {
        // refused here, not at the next frame: a save between would write it
        settings.time_of_day = before;
        return;
    }
    *panel = settings.time_of_day;
}

/// The Reference ends with the session; `changed` tells the renderer and what
/// else holds settings.
pub(super) fn end_reference(settings: &mut Settings, changed: &mut bool) {
    if crate::looks::reference_on(settings) {
        crate::looks::set_reference(settings, false);
        *changed = true;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Duration, GESTURE, Instant, again, end_reference, preferences_time, windows_pass};
    use crate::looks::{reference_on, set_reference};
    use crate::settings::Settings;
    use crate::world::eep::SkyFrame;
    use crate::world::eep_env::EnvSelector;

    /// What a frame of the app works on.
    #[derive(Default)]
    struct Viewer {
        settings: Settings,
        eep: EnvSelector,
        panels: u8,
    }

    impl Viewer {
        /// One frame as app.rs runs it: the panels' time of day follows the
        /// selector's, then the windows, which end by writing it to the
        /// settings (`draw_windows`).
        fn frame(&mut self, window: impl FnOnce(&mut Viewer)) {
            self.eep.reference_held = reference_on(&self.settings);
            self.eep.sync_time_of_day(&mut self.panels);
            windows_pass(
                self,
                |v| (&mut v.settings, &mut v.eep, v.panels),
                |v| {
                    window(v);
                    v.settings.time_of_day = v.eep.session_time_of_day(v.panels);
                    false
                },
                |replaced| *replaced,
            );
        }

        /// A time of day preset chosen and its library sky there.
        fn at(preset: u8) -> Viewer {
            let mut v = Viewer {
                panels: preset,
                ..Viewer::default()
            };
            v.settings.time_of_day = preset;
            v.frame(|_| {});
            let id = crate::world::env::time_of_day_sky(preset).expect("a preset");
            let sky = SkyFrame::with_sun(crate::world::env::time_of_day_sun(preset));
            v.eep.on_settings(id, Some(Arc::new(crate::world::eep::Settings::Sky(sky))));
            v.frame(|_| {});
            v
        }

        /// Preferences replace all the settings, as a pass of the windows.
        fn replace(&mut self, new: Settings) {
            self.eep.reference_held = reference_on(&self.settings);
            windows_pass(
                self,
                |v| (&mut v.settings, &mut v.eep, v.panels),
                |v| {
                    let before = v.settings.time_of_day;
                    v.settings = new;
                    preferences_time(&mut v.settings, &mut v.eep, &mut v.panels, before, true);
                    v.settings.time_of_day = v.eep.session_time_of_day(v.panels);
                    true
                },
                |replaced| *replaced,
            );
            self.frame(|_| {});
        }
    }

    #[test]
    fn a_sky_that_replaces_the_time_of_day_under_the_reference_is_not_undone() {
        let mut v = Viewer::at(2);
        set_reference(&mut v.settings, true);
        v.frame(|_| {});
        // a script without a lock, as a pick that loads late
        v.eep.rlva_local_sky(SkyFrame {
            gamma: 1.9,
            ..SkyFrame::default()
        });
        v.frame(|_| {});
        v.frame(|_| {});
        assert_eq!(v.settings.time_of_day, 0);
        assert!(!v.eep.take_reference_refused(), "no window changed anything");
        set_reference(&mut v.settings, false);
        assert_eq!(v.settings.to_saved().time_of_day, 0, "the sky of one's own at the next start");
    }

    #[test]
    fn a_window_still_cannot_change_the_time_of_day_under_the_reference() {
        let mut v = Viewer::at(2);
        set_reference(&mut v.settings, true);
        v.frame(|v| v.panels = 4);
        assert_eq!(v.settings.time_of_day, 2);
        assert!(v.eep.take_reference_refused());
        v.frame(|_| {});
        assert_eq!((v.panels, v.settings.time_of_day), (2, 2));
    }

    #[test]
    fn the_end_of_the_session_tells_the_renderer() {
        let mut settings = Settings::default();
        let mut changed = false;
        end_reference(&mut settings, &mut changed);
        assert!(!changed, "nothing to tell with the Reference off");
        set_reference(&mut settings, true);
        end_reference(&mut settings, &mut changed);
        assert!(changed && !reference_on(&settings));
    }

    #[test]
    fn a_restore_or_reset_under_the_reference_brings_its_time_of_day() {
        let mut v = Viewer::at(2);
        set_reference(&mut v.settings, true);
        v.frame(|_| {});
        let mut backup = Settings::default();
        backup.time_of_day = 4;
        v.replace(backup);
        assert_eq!((v.panels, v.settings.time_of_day), (4, 4));
    }

    #[test]
    fn the_undo_of_a_reset_brings_the_reference_and_the_time_of_day_back() {
        let mut v = Viewer::at(2);
        set_reference(&mut v.settings, true);
        v.frame(|_| {});
        let before_reset = v.settings.clone();
        let mut reset = Settings::default();
        reset.time_of_day = 4;
        v.replace(reset);
        v.replace(before_reset);
        assert!(reference_on(&v.settings));
        assert_eq!((v.panels, v.settings.time_of_day), (2, 2));
    }

    #[test]
    fn a_backup_made_under_the_reference_is_restored_whole_under_it() {
        let mut v = Viewer::at(2);
        set_reference(&mut v.settings, true);
        v.frame(|_| {});
        let mut backup = v.settings.clone();
        backup.time_of_day = 4;
        backup.weather.amount = 0.3;
        v.replace(backup);
        assert!(reference_on(&v.settings));
        assert_eq!((v.settings.time_of_day, v.settings.weather.amount), (4, 0.3));
        assert!(!v.eep.take_reference_refused());
    }

    #[test]
    fn a_graphics_level_is_no_change_of_the_sky() {
        let mut v = Viewer::at(2);
        set_reference(&mut v.settings, true);
        v.frame(|v| crate::graphics_presets::Preset::Low.apply(&mut v.settings));
        assert_eq!(v.settings.weather.quality, crate::weather::WeatherQuality::Low);
        assert!(!v.eep.take_reference_refused());
    }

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
