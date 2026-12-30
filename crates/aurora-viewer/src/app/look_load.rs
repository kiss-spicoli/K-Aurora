//! Saving and loading looks in the app: what `looks` does to the settings,
//! plus the sky, which needs the world (and the one-deep undo of both).

use super::App;
use crate::world::env_select::SettingsKind;

impl App {
    /// Keep the look shown as `name`, with its sky when the rights allow it.
    pub(super) fn save_look(&mut self, name: &str) {
        let mut sky = None;
        let mut left_out = false;
        // the Reference's own sky is the look's `reference_sky`
        if !self.settings.reference_sky {
            if !(self.world.rlva.has("setenv") || self.world.rlva.has("setsphere")) {
                let flags = self.source_flags(self.world.eep.current_rights(SettingsKind::Sky));
                sky = crate::looks::sky_to_keep(&self.world.eep.current().0, flags);
            }
            left_out = sky.is_none();
        }
        crate::looks::save(&mut self.settings, name, sky);
        self.panels.looks_state.sky_not_kept = left_out;
    }

    /// Load the saved look `name`. False: no such look.
    pub(super) fn apply_look(&mut self, name: &str) -> bool {
        if !self.settings.looks.contains_key(name) {
            return false;
        }
        // under the Calibration Reference a look that brings a sky or another
        // time of day is not loaded at all
        if crate::looks::reference_on(&self.settings) && crate::looks::changes_the_sky(&self.settings, name) {
            self.follow_reference();
            self.world.eep.user_refused();
            return true;
        }
        let before = self.world.eep.aside();
        let sky = crate::looks::kept_sky(&self.settings, name);
        crate::looks::apply(&mut self.settings, name);
        let held = self.world.rlva.has("setenv") || self.world.rlva.has("setsphere");
        if let Some(sky) = sky
            && !held
            && self.world.eep.apply_look_sky(sky)
        {
            // the stored sky replaces the time of day preset
            self.settings.time_of_day = 0;
            self.panels.time_of_day = 0;
        }
        self.look_env = Some(Box::new(before));
        true
    }

    /// Load the shared environment over the Reference.
    pub(super) fn load_shared_look(&mut self) {
        let before = self.world.eep.aside();
        crate::looks::load_shared(&mut self.settings);
        // then what the Shared action does to the world
        self.world.eep.clear_local();
        self.panels.time_of_day = 0;
        self.look_env = Some(Box::new(before));
    }

    /// Put back what the last load replaced (again: forward).
    pub(super) fn undo_look(&mut self) -> bool {
        if !crate::looks::undo_load(&mut self.settings) {
            return false;
        }
        if let Some(env) = self.look_env.take() {
            self.look_env = Some(Box::new(self.world.eep.put_back(*env)));
        }
        true
    }
}
