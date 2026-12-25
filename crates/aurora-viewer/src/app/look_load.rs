//! Saving and loading looks in the app: what `looks` does to the settings,
//! plus the sky, which needs the world (and the one-deep undo of both).

use super::App;
use crate::looks::NotLoaded;
use crate::world::env_select::SettingsKind;

impl App {
    /// Keep the look shown as `name`, with its sky and water when the rights
    /// allow it.
    pub(super) fn save_look(&mut self, name: &str) {
        let (mut sky, mut water) = (None, None);
        // the Reference's own sky is the look's `reference_sky`
        if !self.settings.reference_sky && !self.environment_held() {
            let flags = self.source_flags(self.world.eep.current_rights(SettingsKind::Sky));
            sky = crate::looks::sky_to_keep(&self.world.eep.current().0, flags);
            let flags = self.source_flags(self.world.eep.current_rights(SettingsKind::Water));
            water = crate::looks::water_to_keep(&self.world.eep.current().1, flags);
        }
        crate::looks::save(&self.settings, &mut self.looks_store, name, sky, water);
        self.panels.looks_state.not_kept = crate::looks::not_kept(&self.settings, &self.looks_store, name.trim());
        self.panels.looks_state.notice = None;
    }

    /// RLVa holds the environment.
    fn environment_held(&self) -> bool {
        self.world.rlva.has("setenv") || self.world.rlva.has("setsphere")
    }

    /// Forget the saved look `name`.
    pub(super) fn delete_look(&mut self, name: &str) {
        crate::looks::delete(&mut self.settings, &mut self.looks_store, name);
        self.panels.looks_state.notice = None;
    }

    /// What a saved look changes, on one line (the `look differences` verb).
    /// An error says why there is no list.
    pub(super) fn list_differences(&self, name: &str, other: Option<&str>) -> Result<String, String> {
        use crate::ui::looks_window::shown;
        let found = crate::looks::compare(&self.settings, &self.looks_store, name, other).map_err(|e| match e {
            NotLoaded::Unknown => {
                let known = crate::looks::names(&self.settings, &self.looks_store);
                let missing = other.filter(|_| known.iter().any(|look| look == name)).unwrap_or(name);
                format!("{missing}: no such look")
            }
            NotLoaded::Base(version) => {
                let newer = |look: &&str| self.looks_store.get(look).is_some_and(|l| l.base == version);
                let look = [Some(name), other].into_iter().flatten().find(newer).unwrap_or(name);
                format!("{look}: Reference version {version} is not in this build")
            }
        })?;
        let mut parts: Vec<String> = found
            .rows
            .iter()
            .map(|row| format!("{}: {} / {}", row.path, shown(&row.left), shown(&row.right)))
            .collect();
        if found.skies_differ {
            parts.push("sky: differs".to_owned());
        }
        if found.waters_differ {
            parts.push("water: differs".to_owned());
        }
        if found.not_kept.0 {
            parts.push("sky: not kept".to_owned());
        }
        if found.not_kept.1 {
            parts.push("water: not kept".to_owned());
        }
        Ok(format!("differences {name}: {}", parts.join("; ")))
    }

    /// Take in how the looks' files were written.
    pub(super) fn poll_looks(&mut self) {
        let (failed, changed) = crate::looks::written(&mut self.settings, &mut self.looks_store);
        self.folders.settings_changed |= changed;
        for done in failed {
            let Err(e) = done.result else { continue };
            log::warn!(
                "look file of {} not {}: {e}",
                done.name,
                if done.saved { "written" } else { "deleted" }
            );
            let error = e.to_string();
            self.panels.looks_state.notice = Some(if done.saved {
                aurora_i18n::tr!("looks-not-saved", error = error)
            } else {
                aurora_i18n::tr!("looks-not-deleted", error = error)
            });
        }
    }

    /// Load the saved look `name`. False: not loaded.
    pub(super) fn apply_look(&mut self, name: &str) -> bool {
        let before = self.world.eep.aside();
        let (sky, water) = crate::looks::kept(&self.settings, &self.looks_store, name);
        let skipped = match crate::looks::apply(&mut self.settings, &self.looks_store, name) {
            Ok(skipped) => skipped,
            Err(NotLoaded::Unknown) => return false,
            Err(NotLoaded::Base(version)) => {
                self.panels.looks_state.notice = Some(aurora_i18n::tr!("looks-unknown-reference", version = version.to_string()));
                return false;
            }
        };
        self.panels.looks_state.notice = (!skipped.is_empty()).then(|| aurora_i18n::tr!("looks-left-out", settings = skipped.join(", ")));
        if !self.environment_held() {
            // water alone: the look's time of day preset is taken first, as
            // a later change to none would clear the water with it
            if sky.is_none() && water.is_some() {
                self.panels.time_of_day = self.settings.time_of_day;
                self.world.eep.set_time_of_day(self.settings.time_of_day);
            }
            if let Some(sky) = sky
                && self.world.eep.apply_look_sky(sky)
            {
                // the stored sky replaces the time of day preset
                self.settings.time_of_day = 0;
                self.panels.time_of_day = 0;
            }
            if let Some(water) = water {
                self.world.eep.apply_look_water(water);
            }
        }
        self.panels.looks_state.not_kept = crate::looks::not_kept(&self.settings, &self.looks_store, name);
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
