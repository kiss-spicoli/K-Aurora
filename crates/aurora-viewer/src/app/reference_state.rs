//! The Calibration Reference's three states, and the question asked before a
//! changed Reference is left: save it as a look, or skip.

use super::App;
use crate::looks::ReferenceState;
use crate::theme::Palette;
use crate::ui::{exit, widgets};

/// The person's act that would leave a changed Reference.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Leave {
    /// The switch.
    Off,
    /// A saved look is loaded.
    Look(String),
    /// Quit or log out.
    /// The exit that was asked, whether a restart follows it, and whether
    /// one into VR does.
    Exit(exit::Action, bool, bool),
}

/// The question while it is open.
#[derive(Debug)]
pub(super) struct Question {
    by: Leave,
    name: String,
    /// The name already taken that a second press replaces.
    replace: Option<String>,
    error: Option<String>,
    focus: bool,
    /// The name saved under, while its file is written.
    saving: Option<String>,
    /// Cancel was refused while that save was under way: its end is still
    /// reported, and it no longer leaves the Reference.
    stay: bool,
    /// What that save left out: a sky or a water a look may not store.
    not_kept: (bool, bool),
    /// A restriction held the environment at that save: why it left them out.
    held: bool,
    /// The photo light the save kept, as it was before.
    photo: Option<KeptPhoto>,
}

/// The environment before the photo's light was kept for a save.
#[derive(Debug)]
struct KeptPhoto {
    aside: crate::world::eep_env::LocalAside,
    light: crate::world::eep_photo::PhotoChoice,
    time_of_day: u8,
}

/// An answer to the question.
pub(super) enum Answer {
    Save(String),
    Skip,
    Cancel,
}

impl App {
    /// Derived every time: nothing of it is stored.
    pub(super) fn reference_state(&self) -> ReferenceState {
        if !crate::looks::reference_on(&self.settings) {
            ReferenceState::Prior
        } else if self.changed_to_lose() || self.photo_light_differs() {
            ReferenceState::Based
        } else {
            ReferenceState::Reference
        }
    }

    /// Something was changed under the Reference that switching it off drops.
    pub(super) fn changed_to_lose(&self) -> bool {
        let eep = &self.world.eep;
        crate::looks::reference_on(&self.settings)
            && (self.world.my_lights.lights.master_on()
                || eep.photo_chosen()
                || (eep.reference_live() && !eep.local_is_reference())
                || crate::looks::changed_from_reference(&self.settings))
    }

    /// The photo's Light section draws something else than the settings.
    fn photo_light_differs(&self) -> bool {
        let s = &self.settings;
        let light = &self.snapshots.ui.light;
        let differs = |a: f32, b: f32| (a - b).abs() > 1e-4;
        let (softness, intensity) = self.photo_shadows();
        !light.attached_lights
            || differs(self.photo_exposure(), s.exposure)
            || differs(softness, s.shadow_softness)
            || differs(intensity, s.shadow_intensity)
            || (self.photo_shadow_quality(), self.photo_ambient_occlusion()) != (s.shadow_quality, s.ssao)
    }

    /// Leave the Reference, asking first when it was changed.
    pub(super) fn leave_reference(&mut self, by: Leave) {
        if self.changed_to_lose() {
            // the question takes the input, releases included
            self.release_held_input();
            // asked again while open: only what follows the answer changes,
            // the name typed and a save under way stay
            if let Some(q) = self.reference_question.as_mut() {
                q.by = by;
                // asked anew: the save under way leaves again
                q.stay = false;
                return;
            }
            self.reference_question = Some(Question {
                by,
                name: String::new(),
                replace: None,
                error: None,
                focus: true,
                saving: None,
                stay: false,
                not_kept: (false, false),
                held: false,
                photo: None,
            });
        } else {
            self.reference_question = None;
            self.do_leave(by);
        }
    }

    fn do_leave(&mut self, by: Leave) {
        match by {
            Leave::Off => self.reference_off(),
            Leave::Look(name) => {
                self.take_look(&name);
            }
            Leave::Exit(action, restart, vr) => {
                // off first: the restart keeps the settings, not the sky
                self.reference_off();
                self.exit_prompt.request();
                self.restart_after_exit = restart;
                self.restart_into_vr = vr;
                self.confirm_exit(action);
                self.restart_after_exit = restart && self.exit_prompt.quitting();
            }
        }
    }

    fn reference_off(&mut self) {
        crate::looks::set_reference(&mut self.settings, false);
        self.sync_reference_environment();
        self.folders.settings_changed = true;
    }

    /// Load a saved look; the panels follow its time of day.
    pub(super) fn take_look(&mut self, name: &str) -> bool {
        let time_of_day = self.settings.time_of_day;
        if !self.apply_look(name) {
            return false;
        }
        self.folders.settings_changed = true;
        // a look's time of day goes to the panels, which are written back to
        // the settings later in the frame (as for Preferences, #742). Not for
        // a look's Reference sky: loading that preset would replace it
        if !self.sync_reference_environment()
            && self.settings.time_of_day != time_of_day
            && (!self.settings.reference_sky || self.world.eep.reference_live())
        {
            self.panels.time_of_day = self.settings.time_of_day;
        }
        true
    }

    fn look_name_taken(&self, name: &str) -> bool {
        self.settings.looks.contains_key(name) || self.looks_store.get(name).is_some()
    }

    /// Answer the question; false: none is open.
    pub(super) fn answer_reference_question(&mut self, answer: Answer) -> bool {
        let Some(mut q) = self.reference_question.take() else {
            return false;
        };
        match answer {
            // a kept photo light cannot be taken back while @setenv holds
            // the environment: the question stays
            Answer::Cancel if q.photo.is_some() && self.world.eep.rlva_locked => {
                q.error = Some(aurora_i18n::tr!("looks-question-held").to_string());
                // the save under way no longer leaves the Reference
                q.stay |= q.saving.is_some();
                self.reference_question = Some(q);
            }
            Answer::Cancel => self.unkeep_photo(q.photo.take()),
            Answer::Skip => self.do_leave(q.by),
            // one save at a time
            Answer::Save(_) if q.saving.is_some() => self.reference_question = Some(q),
            Answer::Save(name) => {
                let name = name.trim().to_owned();
                q.error = None;
                if name.is_empty() {
                    self.reference_question = Some(q);
                    return true;
                }
                if self.look_name_taken(&name) && q.replace.as_ref() != Some(&name) {
                    q.error = Some(aurora_i18n::tr!("looks-question-taken", name = name.clone()).to_string());
                    q.replace = Some(name);
                    self.reference_question = Some(q);
                    return true;
                }
                if self.world.eep.local_loading() || self.world.eep.photo_loading() {
                    q.error = Some(aurora_i18n::tr!("looks-question-loading").to_string());
                    self.reference_question = Some(q);
                    return true;
                }
                if self.looks_store.read_only() {
                    q.error = Some(aurora_i18n::tr!("looks-question-not-written").to_string());
                    self.reference_question = Some(q);
                    return true;
                }
                q.photo = self.keep_photo_for_save();
                self.save_look(&name);
                q.not_kept = self.panels.looks_state.not_kept;
                q.held = self.environment_held();
                q.saving = Some(name);
                q.stay = false;
                self.reference_question = Some(q);
            }
        }
        true
    }

    /// The question's save, once its file is written or could not be.
    fn finish_reference_save(&mut self) {
        let Some(name) = self.reference_question.as_ref().and_then(|q| q.saving.clone()) else {
            return;
        };
        self.poll_looks();
        let Some(written) = self.looks_store.outcome(&name) else {
            return;
        };
        let Some(mut q) = self.reference_question.take() else {
            return;
        };
        let (sky, water) = q.not_kept;
        // a kept photo light to take back cannot be while @setenv holds the
        // environment: waited for
        if (!written || sky || water || q.stay) && q.photo.is_some() && self.world.eep.rlva_locked {
            // said with it: a save that failed or left something out
            let held = aurora_i18n::tr!("looks-question-held");
            q.error = Some(match (written, sky || water) {
                (false, _) => format!("{}\n{held}", aurora_i18n::tr!("looks-question-not-written")),
                // left out because the restriction holds it, not for
                // its permissions
                (true, true) if q.held => aurora_i18n::tr!("looks-question-held-missing").to_string(),
                (true, true) => format!("{}\n{held}", aurora_i18n::tr!("looks-question-missing")),
                (true, false) => held.to_string(),
            });
            self.reference_question = Some(q);
            return;
        }
        q.saving = None;
        if written && !sky && !water {
            if !q.stay {
                self.do_leave(q.by);
                return;
            }
            // saved, as asked before the Cancel: the question stays
            q.error = Some(aurora_i18n::tr!("looks-question-saved", name = name.clone()).to_string());
            q.replace = Some(name);
            self.unkeep_photo(q.photo.take());
            self.reference_question = Some(q);
            return;
        }
        // not left: Skip it still leaves the Reference
        q.error = Some(if written && q.held {
            aurora_i18n::tr!("looks-question-held-missing").to_string()
        } else if written {
            aurora_i18n::tr!("looks-question-missing").to_string()
        } else {
            aurora_i18n::tr!("looks-question-not-written").to_string()
        });
        q.replace = Some(name);
        self.unkeep_photo(q.photo.take());
        self.reference_question = Some(q);
    }

    /// A sky, water or day picked in the photo tools is what is shown: made
    /// the local one, so that a save holds it. What to give back, if it was.
    fn keep_photo_for_save(&mut self) -> Option<KeptPhoto> {
        // the Director's sun and the outfit portrait's studio light are
        // momentary, not a pick of the photo window's
        if !self.world.eep.photo_chosen() || self.world.eep.photo_choice() != self.snapshots.ui.light.env {
            return None;
        }
        let kept = KeptPhoto {
            aside: self.world.eep.aside(),
            light: self.snapshots.ui.light.env,
            time_of_day: self.settings.time_of_day,
        };
        self.keep_photo_light();
        // a time of day picked there is the look's too
        if let Some(preset) = self.world.eep.take_preset_change() {
            self.panels.time_of_day = preset;
            self.settings.time_of_day = self.world.eep.session_time_of_day(preset);
        }
        self.sync_reference_environment();
        Some(kept)
    }

    /// The Looks window's Save and `look save`. What the photo window has
    /// picked is not in it (the window says so). False: a sky is still on its
    /// way, and the look would hold the one before it.
    pub(super) fn save_look_from_window(&mut self, name: &str) -> bool {
        if self.world.eep.local_loading() {
            self.panels.looks_state.notice = Some(aurora_i18n::tr!("looks-question-loading").to_string());
            self.panels.looks_state.name = name.to_owned();
            return false;
        }
        self.save_look(name);
        true
    }

    fn unkeep_photo(&mut self, kept: Option<KeptPhoto>) {
        let Some(kept) = kept else {
            return;
        };
        self.world.eep.unkeep_photo(kept.aside);
        self.snapshots.ui.light.env = kept.light;
        self.settings.time_of_day = kept.time_of_day;
        self.panels.time_of_day = self.world.eep.local_preset();
        self.sync_reference_environment();
    }

    /// The question or the exit's dialog holds the keyboard and the pointer.
    pub(super) fn modal_open(&self) -> bool {
        self.exit_prompt.open || self.reference_question.is_some()
    }

    /// The question, drawn wherever the exit's dialog is.
    pub(super) fn show_reference_question(&mut self, ctx: &egui::Context, p: &Palette) {
        self.finish_reference_save();
        let taken = self
            .reference_question
            .as_ref()
            .is_some_and(|q| self.look_name_taken(q.name.trim()));
        let Some(q) = self.reference_question.as_mut() else {
            return;
        };
        let mut answer = None;
        let response = widgets::Modal::new(egui::Id::unique("reference_save_question")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(
                egui::RichText::new(aurora_i18n::tr!("looks-question-title"))
                    .size(17.0)
                    .strong()
                    .color(p.ink),
            );
            ui.add_space(6.0);
            ui.add(egui::Label::new(aurora_i18n::tr!("looks-question-body")).wrap());
            ui.add_space(6.0);
            ui.label(aurora_i18n::tr!("looks-question-name"));
            let field = widgets::text_field(ui, true, &mut q.name, |b, _| {
                egui::TextEdit::singleline(b)
                    .hint_text(aurora_i18n::tr!("looks-name-hint"))
                    .desired_width(360.0)
            });
            if std::mem::take(&mut q.focus) {
                field.request_focus();
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if let Some(error) = &q.error {
                ui.add(egui::Label::new(egui::RichText::new(error).color(p.danger)).wrap());
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let name = q.name.trim();
                let save = if taken {
                    aurora_i18n::tr!("looks-replace")
                } else {
                    aurora_i18n::tr!("looks-save")
                };
                if ui.add_enabled(!name.is_empty(), egui::Button::new(save)).clicked() || enter && !name.is_empty() {
                    answer = Some(Answer::Save(q.name.clone()));
                }
                if ui.button(aurora_i18n::tr!("looks-question-skip")).clicked() {
                    answer = Some(Answer::Skip);
                }
                if ui.button(aurora_i18n::tr!("common-cancel")).clicked() {
                    answer = Some(Answer::Cancel);
                }
            });
        });
        // Escape keeps the Reference on, also out of the name field
        if answer.is_none() && (response.should_close() || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))) {
            answer = Some(Answer::Cancel);
        }
        if let Some(answer) = answer {
            self.answer_reference_question(answer);
        }
    }
}
