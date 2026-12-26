//! Saving and loading looks in the app: what `looks` does to the settings,
//! plus the sky, which needs the world (and the one-deep undo of both).

use super::{App, Screen};
use crate::looks::NotLoaded;
use crate::looks::share::{self, NotImported};
use crate::world::eep_env::SourceRights;
use crate::world::env_select::SettingsKind;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// What a file dialog of the looks ended with; None: nothing was chosen.
pub(super) enum LookFileDone {
    /// The write, and the settings the file leaves out.
    Saved(Option<std::io::Result<()>>, Vec<String>),
    /// The bytes of the file chosen.
    Picked(Option<std::io::Result<Vec<u8>>>),
}

fn not_loaded(e: NotLoaded) -> String {
    match e {
        NotLoaded::Unknown => aurora_i18n::tr!("looks-gone").to_string(),
        NotLoaded::Base(version) => aurora_i18n::tr!("looks-unknown-reference", version = version.to_string()).to_string(),
    }
}

fn not_imported(e: NotImported) -> String {
    match e {
        NotImported::NotALook => aurora_i18n::tr!("looks-not-a-look").to_string(),
        NotImported::Base(version) => aurora_i18n::tr!("looks-unknown-reference", version = version.to_string()).to_string(),
    }
}

/// `said`, and the settings left out.
fn with_left_out(said: String, left_out: &[String]) -> String {
    if left_out.is_empty() {
        return said;
    }
    let rest = aurora_i18n::tr!("looks-file-left-out", settings = left_out.join(", "));
    format!("{said} {rest}")
}

impl App {
    /// Keep the look shown as `name`, with its sky and water when the rights
    /// allow it.
    pub(super) fn save_look(&mut self, name: &str) {
        let (mut sky, mut water) = (None, None);
        if let Some(shown_sky) = self.sky_a_save_reads() {
            let flags = self.source_flags(self.shown_rights(SettingsKind::Sky));
            sky = crate::looks::sky_to_keep(&shown_sky, flags);
        }
        // the Reference's own water is the look's `reference_sky` too
        if !self.settings.reference_sky && !self.environment_held() {
            let shown_water = self.world.eep.current().1;
            let is_local = |id: uuid::Uuid| !id.is_nil() && self.world.local_assets.contains_key(&id);
            if crate::world::env_apply::local_texture(&shown_water.settings_llsd(), true, &is_local).is_none() {
                let flags = self.source_flags(self.shown_rights(SettingsKind::Water));
                water = crate::looks::water_to_keep(&shown_water, flags);
            }
        }
        crate::looks::save(&self.settings, &mut self.looks_store, name, sky, water);
        // the lights' switch is part of a look (the lights themselves are not)
        if let Some(mut look) = self.looks_store.get(name.trim()).cloned() {
            look.my_lights_on = Some(self.world.my_lights.lights.master_on());
            self.looks_store.put(look);
        }
        self.panels.looks_state.not_kept = crate::looks::not_kept(&self.settings, &self.looks_store, name.trim());
        self.panels.looks_state.notice = None;
    }

    /// Each frame, and after the Reference is switched: the sky, water and
    /// time of day controls act on the Reference's own side while it is on,
    /// and `reference_sky` says whether they still hold its sky and water.
    /// True: the two sides were swapped now, and the panels already show the
    /// live side's time of day.
    pub(super) fn sync_reference_environment(&mut self) -> bool {
        let swapped = self.sync_reference_side(true);
        let on = crate::looks::reference_on(&self.settings);
        if self.world.eep.reference_live() {
            self.settings.reference_sky = self.world.eep.local_is_reference();
        } else if !on
            && self.settings.reference_sky
            && (matches!(self.screen, Screen::World) || self.world.eep.has_local())
            && self.world.eep.reference_replaced()
        {
            // a look's Reference sky, since replaced
            self.settings.reference_sky = false;
        }
        swapped
    }

    /// The swap between the person's environment and the Reference's.
    /// `restore_preset`: the settings hold the person's own time of day when
    /// the Reference was switched off (not after a look, which states its).
    fn sync_reference_side(&mut self, restore_preset: bool) -> bool {
        let on = crate::looks::reference_on(&self.settings);
        // My Lights start off under the Reference, whoever holds the sky
        let lights = &mut self.world.my_lights.lights;
        lights.reference_master = on.then(|| lights.reference_master.unwrap_or(false));
        // under @setenv the environment is the script's choice
        let live = on && !self.rlva_environment_windows_locked();
        if live == self.world.eep.reference_live() {
            if !on {
                // switched off while locked: nothing of it is kept
                self.world.eep.release_reference(false, None);
            }
            return false;
        }
        if live {
            // no preset: the Reference's own sky is none of the time buttons'
            self.world.eep.take_reference(0);
        } else {
            let preset = (restore_preset && !on).then_some(self.settings.time_of_day);
            self.world.eep.release_reference(on, preset);
        }
        self.panels.time_of_day = self.world.eep.local_preset();
        true
    }

    /// The Reference's sky and water as the person's own environment: a look
    /// loaded with them, or a session that ended with them.
    pub(super) fn show_reference_sky(&mut self) {
        let (sky, water) = crate::looks::reference_environment();
        if self.world.eep.apply_look_sky(sky) {
            self.world.eep.apply_look_water(water);
            self.settings.reference_sky = true;
            self.settings.time_of_day = 0;
            self.panels.time_of_day = 0;
        }
    }

    /// RLVa holds the environment.
    pub(super) fn environment_held(&self) -> bool {
        self.world.rlva.has("setenv") || self.world.rlva.has("setsphere")
    }

    /// Ask where to save the look `name`, and save it there.
    pub(super) fn export_look_dialog(&mut self, name: &str) {
        if self.look_dialog.is_some() {
            return;
        }
        self.panels.looks_state.notice = None;
        let (bytes, left_out) = match share::export(&self.settings, &self.looks_store, name) {
            Ok(made) => made,
            Err(e) => {
                let error = not_loaded(e);
                self.panels.looks_state.notice = Some(aurora_i18n::tr!("looks-export-failed", error = error).to_string());
                return;
            }
        };
        let slug: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).take(40).collect();
        let (tx, rx) = channel();
        self.look_dialog = Some(rx);
        std::thread::spawn(move || {
            let written = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .set_file_name(format!("look-{slug}.json"))
                .save_file()
                .map(|path| crate::atomic_file::write(&path, &bytes));
            let _ = tx.send(LookFileDone::Saved(written, left_out));
        });
    }

    /// Ask for a look file, to load it into the saved looks.
    pub(super) fn import_look_dialog(&mut self) {
        if self.look_dialog.is_some() {
            return;
        }
        self.panels.looks_state.notice = None;
        let (tx, rx) = channel();
        self.look_dialog = Some(rx);
        std::thread::spawn(move || {
            let read = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .pick_file()
                .map(|path| share::read_file(&path));
            let _ = tx.send(LookFileDone::Picked(read));
        });
    }

    /// Save the look `name` to `path` (the `look export` verb).
    pub(super) fn export_look(&self, name: &str, path: &Path) -> Result<String, String> {
        let (bytes, left_out) = share::export(&self.settings, &self.looks_store, name).map_err(|e| match e {
            // the control answers in English
            NotLoaded::Unknown => "no such look".to_owned(),
            e => not_loaded(e),
        })?;
        crate::atomic_file::write(path, &bytes).map_err(|e| e.to_string())?;
        Ok(format!("export {name}; left out: {}", left_out.join(", ")))
    }

    /// Load the look file `path` into the saved looks (`look import`).
    pub(super) fn import_look(&mut self, path: &Path) -> Result<String, String> {
        let bytes = share::read_file(path).map_err(|e| e.to_string())?;
        let (name, left_out) = share::import(&bytes, &self.settings, &mut self.looks_store).map_err(not_imported)?;
        Ok(format!("import {name}; left out: {}", left_out.join(", ")))
    }

    /// Take in what a file dialog of the looks ended with.
    fn poll_look_dialog(&mut self) {
        let done = match self.look_dialog.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(done) => done.ok(),
        };
        self.look_dialog = None;
        let notice = match done {
            None | Some(LookFileDone::Saved(None, _) | LookFileDone::Picked(None)) => return,
            Some(LookFileDone::Saved(Some(Ok(())), left_out)) => with_left_out(aurora_i18n::tr!("looks-exported").to_string(), &left_out),
            Some(LookFileDone::Saved(Some(Err(e)), _)) => aurora_i18n::tr!("looks-export-failed", error = e.to_string()).to_string(),
            Some(LookFileDone::Picked(Some(Err(e)))) => aurora_i18n::tr!("looks-import-failed", error = e.to_string()).to_string(),
            Some(LookFileDone::Picked(Some(Ok(bytes)))) => match share::import(&bytes, &self.settings, &mut self.looks_store) {
                Ok((name, left_out)) => {
                    self.panels.looks_state.not_kept = crate::looks::not_kept(&self.settings, &self.looks_store, &name);
                    with_left_out(aurora_i18n::tr!("looks-imported", name = name).to_string(), &left_out)
                }
                Err(e) => aurora_i18n::tr!("looks-import-failed", error = not_imported(e)).to_string(),
            },
        };
        self.panels.looks_state.notice = Some(notice);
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
        if found.not_kept.0 {
            parts.push("sky: not kept".to_owned());
        }
        if found.not_kept.1 {
            parts.push("water: not kept".to_owned());
        }
        Ok(format!("differences {name}: {}", parts.join("; ")))
    }

    /// The rights of the sky or water shown: the preview of an open editor's
    /// own document has the editor's. Anything else of unknown rights (the
    /// day editor, a failed load) stays unknown.
    fn shown_rights(&self, kind: SettingsKind) -> SourceRights {
        let rights = self.world.eep.current_rights(kind);
        if rights != SourceRights::Unknown || !self.env_editor.open {
            return rights;
        }
        let Some(doc) = &self.env_editor.doc else {
            return rights;
        };
        let (sky, water) = self.world.eep.current();
        let own = match (kind, crate::ui::env_editor::frames(doc)) {
            (SettingsKind::Sky, (Some(s), _)) => s == sky,
            (SettingsKind::Water, (_, Some(w))) => w == water,
            _ => false,
        };
        if own { self.env_editor_source_rights() } else { rights }
    }

    /// Has the person changed a sky, a water that a look cannot keep? The
    /// third: a sky it keeps but does not light the same (no probe ambiance).
    pub(super) fn unkept_changes(&mut self, question: bool) -> (bool, bool, bool) {
        let (changed_sky, changed_water) = self.world.eep.changed_frames();
        let mut unkept = |rights: Option<SourceRights>, slot: usize| {
            let Some(rights) = rights else {
                return false;
            };
            // an inventory sky's rights take a walk through the inventory:
            // once for each
            let key = (rights, self.world.inventory.generation);
            if let Some((held, answer)) = self.unkept_known[slot]
                && held == key
            {
                return answer;
            }
            let answer = !crate::looks::full_rights(self.source_flags(rights));
            self.unkept_known[slot] = Some((key, answer));
            answer
        };
        let mut sky = unkept(changed_sky.map(|s| s.0), 0);
        let mut water = unkept(changed_water.map(|w| w.0), 1);
        let is_local = |id: uuid::Uuid| !id.is_nil() && self.world.local_assets.contains_key(&id);
        let local = |map: &aurora_llsd::Llsd, water| crate::world::env_apply::local_texture(map, water, &is_local).is_some();
        sky |= changed_sky.is_some_and(|s| local(&s.1.settings_llsd(), false));
        water |= changed_water.is_some_and(|w| local(&w.1.settings_llsd(), true));
        // two saves: the Looks window's stores the sky shown; the Reference's
        // question keeps a photo's pick first (`question`)
        let photo = question && self.question_keeps_classic_sky();
        let classic = photo || self.keeps_classic_sky();
        (sky, water, classic)
    }

    /// The sky a save would store now, its rights aside: none under the
    /// Reference's own sky (the look's `reference_sky`), a restriction, or
    /// with a picture from this computer, whose id means nothing later.
    fn sky_a_save_reads(&self) -> Option<crate::world::eep::SkyFrame> {
        if self.settings.reference_sky || self.environment_held() {
            return None;
        }
        let sky = self.world.eep.current().0;
        let is_local = |id: uuid::Uuid| !id.is_nil() && self.world.local_assets.contains_key(&id);
        crate::world::env_apply::local_texture(&sky.settings_llsd(), false, &is_local)
            .is_none()
            .then_some(sky)
    }

    /// Would a save now keep the sky shown, and is it classic (one that
    /// loads lit differently)? One picked and never edited counts.
    fn keeps_classic_sky(&mut self) -> bool {
        if !self.world.eep.current().0.can_auto_adjust || self.sky_a_save_reads().is_none() {
            return false;
        }
        let key = (self.shown_rights(SettingsKind::Sky), self.world.inventory.generation);
        if let Some((held, answer)) = self.unkept_known[2]
            && held == key
        {
            return answer;
        }
        let answer = crate::looks::full_rights(self.source_flags(key.0));
        self.unkept_known[2] = Some((key, answer));
        answer
    }

    /// The same for a photo's sky the Reference's question would keep.
    fn question_keeps_classic_sky(&mut self) -> bool {
        if !crate::looks::reference_on(&self.settings) || self.environment_held() {
            return false;
        }
        let Some((rights, sky)) = self.world.eep.photo_sky_to_keep() else {
            return false;
        };
        let is_local = |id: uuid::Uuid| !id.is_nil() && self.world.local_assets.contains_key(&id);
        if !sky.can_auto_adjust || crate::world::env_apply::local_texture(&sky.settings_llsd(), false, &is_local).is_some() {
            return false;
        }
        let key = (rights, self.world.inventory.generation);
        if let Some((held, answer)) = self.unkept_known[3]
            && held == key
        {
            return answer;
        }
        let answer = crate::looks::full_rights(self.source_flags(rights));
        self.unkept_known[3] = Some((key, answer));
        answer
    }

    /// Take in how the looks' files were written.
    pub(super) fn poll_looks(&mut self) {
        self.poll_look_dialog();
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
        let reference_sky = self.settings.reference_sky;
        let swapped = self.sync_reference_side(false);
        if !self.environment_held() {
            // the other side came with its own preset on the panels, so a
            // look stating the one shown before would be no change to them
            if swapped && sky.is_none() && water.is_none() && !reference_sky {
                self.world.eep.set_time_of_day(self.settings.time_of_day);
                self.panels.time_of_day = self.settings.time_of_day;
            }
            // water alone: the look's time of day preset is taken first, as
            // a later change to none would clear the water with it
            if sky.is_none() && water.is_some() {
                self.panels.time_of_day = self.settings.time_of_day;
                if self.settings.time_of_day == 0 {
                    // the shared sky, also in place of an earlier look's
                    self.world.eep.clear_local();
                } else {
                    self.world.eep.set_time_of_day(self.settings.time_of_day);
                }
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
            if reference_sky && sky.is_none() && water.is_none() {
                self.show_reference_sky();
            }
        }
        self.panels.looks_state.not_kept = crate::looks::not_kept(&self.settings, &self.looks_store, name);
        self.look_env = Some(Box::new(before));
        let stated = self.looks_store.get(name).and_then(|look| look.my_lights_on);
        self.look_lights = stated.map(|on| {
            let master = &mut self.world.my_lights.lights.master;
            std::mem::replace(master, on)
        });
        self.world.my_lights.save_changes();
        true
    }

    /// Load the shared environment over the Reference.
    pub(super) fn load_shared_look(&mut self) {
        let before = self.world.eep.aside();
        self.look_lights = None;
        crate::looks::load_shared(&mut self.settings);
        // the Reference starts afresh, then what the Shared action does to
        // the world
        self.world.eep.release_reference(false, None);
        self.sync_reference_side(false);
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
            self.panels.time_of_day = self.world.eep.local_preset();
        }
        if let Some(master) = &mut self.look_lights {
            std::mem::swap(master, &mut self.world.my_lights.lights.master);
            self.world.my_lights.save_changes();
        }
        true
    }
}
