//! Saving and loading looks in the app: what `looks` does to the settings,
//! plus the sky, which needs the world (and the one-deep undo of both).

use super::App;
use crate::looks::Loaded;
use crate::world::env_select::SettingsKind;
use crate::world::notifications::{Data, Kind};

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
        let locked = self.world.rlva.has("setenv") || self.world.rlva.has("setsphere");
        match crate::looks::load(&mut self.settings, &mut self.world.eep, name, locked) {
            Loaded::Missing => return false,
            // the notice of the Reference's refusal
            Loaded::Refused => {
                self.follow_reference();
                self.world.eep.user_refused();
            }
            Loaded::Done {
                before,
                sky_applied,
                reference_off,
            } => {
                if sky_applied {
                    self.panels.time_of_day = 0;
                }
                self.look_env = Some(before);
                if reference_off {
                    self.world.notifications.push(
                        Kind::Info,
                        aurora_i18n::tr!("looks-reference"),
                        // a look saved under the Reference shows its sky on
                        if self.settings.reference_sky {
                            aurora_i18n::tr!("reference-off-by-look-sky", name = name)
                        } else {
                            aurora_i18n::tr!("reference-off-by-look", name = name)
                        },
                        Data::None,
                    );
                }
            }
        }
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
