//! Saving and loading looks in the app: what `looks` does to the settings,
//! plus the sky, which needs the world (and the one-deep undo of both).

use super::App;
use crate::looks::NotLoaded;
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
        crate::looks::save(&self.settings, &mut self.looks_store, name, sky);
        self.panels.looks_state.sky_not_kept = left_out;
        self.panels.looks_state.notice = None;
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
            .map(|row| {
                if row.unreadable {
                    format!("{}: unreadable", row.path)
                } else {
                    format!("{}: {} / {}", row.path, shown(row.left.as_ref()), shown(row.right.as_ref()))
                }
            })
            .collect();
        if found.skies_differ {
            parts.push("sky: differs".to_owned());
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
        let sky = crate::looks::kept_sky(&self.settings, &self.looks_store, name);
        let skipped = match crate::looks::apply(&mut self.settings, &self.looks_store, name) {
            Ok(skipped) => skipped,
            Err(NotLoaded::Unknown) => return false,
            Err(NotLoaded::Base(version)) => {
                self.panels.looks_state.notice = Some(aurora_i18n::tr!("looks-unknown-reference", version = version.to_string()));
                return false;
            }
        };
        self.panels.looks_state.notice = (!skipped.is_empty()).then(|| aurora_i18n::tr!("looks-left-out", settings = skipped.join(", ")));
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
