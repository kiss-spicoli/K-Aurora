//! Scenes in the app (`crate::scenes`, K-Aurora#14): what a Scene takes from
//! the view when it is saved, how a saved one is restored, when either is
//! refused, and the window's actions. Aurora's own.

use super::App;
use crate::camera::free::HeldLens;
use crate::keybinds::Input;
use crate::scenes::{
    self, AvatarLocation, CameraLocation, CameraSpecification, FORMAT, Invalid, LocalOnlyContent, Refused, Request, Scene,
};
use crate::theme::Palette;
use crate::ui::scenes::{Action, FileDone};
use aurora_i18n::tr;
use glam::Vec3;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

impl App {
    pub(super) fn scenes_window(&mut self, ctx: &egui::Context, p: &Palette, size: (u32, u32)) {
        self.scenes_demo(size);
        self.scene_file_poll();
        self.scenes_replies();
        if self.panels.scenes && self.in_world() {
            let dir = crate::settings::account_dir(&self.world.agent_id).join(scenes::FOLDER);
            if let Err(e) = self.scene_store.follow(dir) {
                self.panels.scenes = false;
                self.scene_message(tr!("scenes-failed", error = e.to_string()));
                return;
            }
        }
        let mut open = self.panels.scenes && self.in_world();
        let world = &self.world;
        let held = self.camera.held().is_some();
        let action = self.scenes_ui.show(ctx, p, &mut open, self.scene_store.entries(), held, &|sim| {
            world.rlva_hides_region(sim)
        });
        if self.in_world() {
            self.panels.scenes = open;
        }
        if let Some(action) = action {
            self.scenes_action(action, size);
        }
    }

    fn scenes_action(&mut self, action: Action, size: (u32, u32)) {
        if matches!(
            action,
            Action::Save { .. } | Action::Restore { .. } | Action::Export { .. } | Action::Import
        ) {
            self.scenes_ui.refusal = None;
        }
        let request = match action {
            Action::Save { name } => match self.capture_scene(name, self.scenes_ui.with_avatar, size) {
                Ok(scene) => Request::Save {
                    scene: Box::new(scene),
                    replace: false,
                },
                Err(why) => {
                    log::info!("scenes: not saved: {why}");
                    // kept in the window too: mouselook starts no toast
                    self.scenes_ui.refusal = Some(why.clone());
                    self.scene_message(why);
                    return;
                }
            },
            Action::Replace(scene) => Request::Save { scene, replace: true },
            Action::Restore { file } => {
                if let Err(why) = self.restore_scene(&file) {
                    log::info!("scenes: not restored: {why}");
                    self.scenes_ui.refusal = Some(why.clone());
                    self.scene_message(why);
                }
                return;
            }
            Action::Leave => {
                self.leave_scene();
                return;
            }
            Action::Rename { file, name } => Request::Rename { file, name },
            Action::Delete { file } => Request::Delete { file },
            Action::Export { file, with_avatar } => {
                match self.scene_file_bytes(&file, with_avatar) {
                    Ok((name, bytes)) => self.scene_save_dialog(&name, bytes),
                    Err(why) => {
                        self.scenes_ui.refusal = Some(why.clone());
                        self.scene_message(why);
                    }
                }
                return;
            }
            Action::Import => {
                self.scene_open_dialog();
                return;
            }
        };
        if let Err(e) = self.scene_store.ask(request) {
            self.scene_message(tr!("scenes-failed", error = e.to_string()));
        }
    }

    /// The camera, lens and draw distance of a saved Scene, held by the free
    /// camera. Only where the Scene's region is connected: nothing travels
    /// yet. Err: the notice that says why not.
    fn restore_scene(&mut self, file: &str) -> Result<(), String> {
        let scene = self
            .scene_store
            .entries()
            .iter()
            .find(|e| e.file == file)
            .map(|e| e.scene.clone())
            .ok_or_else(|| tr!("scenes-gone").to_owned())?;
        if self.world.rlva.camera_view_held() {
            return Err(tr!("scenes-restore-held").to_owned());
        }
        let spec = &scene.camera_specification;
        let at = &spec.camera_location;
        // the connected regions of that name, each with its grid if known
        let named: Vec<_> = self
            .world
            .regions
            .values()
            .filter(|r| r.name.to_lowercase() == at.sim.to_lowercase())
            .map(|r| {
                let grid = self.world.grid_of(r.handle);
                let grid = scenes::grid_id(&self.settings.grid, &self.settings.custom_login_uri, grid.as_deref());
                (r.handle, r.name.clone(), grid)
            })
            .collect();
        // before anything that would name the region
        if named.iter().any(|(_, name, _)| self.world.rlva_hides_region(name)) {
            return Err(tr!("scenes-restore-hidden").to_owned());
        }
        let here = named.iter().find(|(_, _, grid)| grid.as_ref() == Some(&at.grid));
        let Some(offset) = here.and_then(|(handle, ..)| self.world.region_offset(*handle)) else {
            if named.iter().any(|(_, _, grid)| grid.is_none()) {
                return Err(tr!("scenes-refused-grid").to_owned());
            }
            return Err(tr!("scenes-restore-elsewhere", region = at.sim.as_str()));
        };
        let o = spec.camera_orientation;
        let mouselook = self.camera.mouselook();
        self.camera.hold_view(
            &mut self.world.agent,
            &self.settings.camera,
            offset + Vec3::new(at.x as f32, at.y as f32, at.z as f32),
            ((o.yaw as f32).to_radians(), (o.pitch as f32).to_radians()),
            HeldLens {
                roll: (o.roll as f32).to_radians(),
                fov: (spec.camera_field_of_view as f32).to_radians(),
                draw_distance: spec.frustum_draw_distance as f32,
            },
        );
        self.scene_flight_started();
        if mouselook {
            self.set_mouselook_grab(false);
        }
        log::info!("scenes: restored {file}");
        Ok(())
    }

    /// The saved Scene in `file` as a file to hand on, and its name. Err: the
    /// notice that says why not.
    fn scene_file_bytes(&self, file: &str, with_avatar: bool) -> Result<(String, Vec<u8>), String> {
        let scene = self
            .scene_store
            .entries()
            .iter()
            .find(|e| e.file == file)
            .map(|e| &e.scene)
            .ok_or_else(|| tr!("scenes-gone").to_owned())?;
        // the file would tell what is hidden
        let avatar = scene.local_only_content.me_avatar.as_ref().filter(|_| with_avatar);
        if self.world.rlva_hides_region(&scene.camera_specification.camera_location.sim)
            || avatar.is_some_and(|me| self.world.rlva_hides_region(&me.sim))
        {
            return Err(tr!("scenes-export-hidden").to_owned());
        }
        let bytes = scenes::to_file(scene, with_avatar).map_err(|why| {
            log::warn!("scenes: {file} cannot be written as a file: {why:?}");
            match why {
                Invalid::Name => tr!("scenes-refused-name").to_owned(),
                _ => tr!("scenes-refused-view").to_owned(),
            }
        })?;
        Ok((scene.name.clone(), bytes))
    }

    /// Ask where to save the file, and save it there. The system's window
    /// asks before it replaces one.
    fn scene_save_dialog(&mut self, name: &str, bytes: Vec<u8>) {
        let suggested = format!("scene-{}.json", scenes::file_stem(name));
        self.scene_dialog(move || {
            FileDone::Saved(
                rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .set_file_name(suggested)
                    .save_file()
                    .map(|path| crate::atomic_file::write(&path, &bytes)),
            )
        });
    }

    fn scene_open_dialog(&mut self) {
        self.scene_dialog(|| {
            FileDone::Picked(
                rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
                    .map(|path| scenes::from_file(&path).map(Box::new)),
            )
        });
    }

    /// A file dialog blocks its thread: not the frame's. One at a time.
    fn scene_dialog(&mut self, ask: impl FnOnce() -> FileDone + Send + 'static) {
        if self.scenes_ui.dialog.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.scenes_ui.dialog = Some(rx);
        self.scenes_ui.dialog_account = self.world.agent_id;
        std::thread::spawn(move || {
            let _ = tx.send(ask());
        });
    }

    fn scene_file_poll(&mut self) {
        let done = match self.scenes_ui.dialog.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(done) => done.ok(),
        };
        self.scenes_ui.dialog = None;
        match done {
            None | Some(FileDone::Saved(None) | FileDone::Picked(None)) => {}
            Some(FileDone::Saved(Some(Ok(())))) => self.scene_message(tr!("scenes-exported").to_owned()),
            Some(FileDone::Saved(Some(Err(e)))) => self.scene_message(tr!("scenes-failed", error = e.to_string())),
            // the list is per account: not into the one logged out of
            Some(FileDone::Picked(Some(_))) if self.scenes_ui.dialog_account != self.world.agent_id => {
                log::info!("scenes: a file was chosen for another account; not loaded");
            }
            Some(FileDone::Picked(Some(read))) => self.scene_take_in(read),
        }
    }

    /// Keep what a file held; nothing moves.
    fn scene_take_in(&mut self, read: Result<Box<Scene>, String>) {
        match read {
            Ok(scene) if self.in_world() => {
                // the window may have been closed since a change of account
                let dir = crate::settings::account_dir(&self.world.agent_id).join(scenes::FOLDER);
                if let Err(e) = self.scene_store.follow(dir) {
                    self.scene_message(tr!("scenes-failed", error = e.to_string()));
                    return;
                }
                if let Err(e) = self.scene_store.ask(Request::Add { scene }) {
                    self.scene_message(tr!("scenes-failed", error = e.to_string()));
                }
            }
            Ok(_) => log::info!("scenes: a file was chosen after logging out; not loaded"),
            Err(why) => {
                log::warn!("scenes: the file is not loaded: {why}");
                let why = tr!("scenes-not-a-scene").to_owned();
                self.scenes_ui.refusal = Some(why.clone());
                self.scene_message(why);
            }
        }
    }

    /// The view angle that the lens controls act on: a restored Scene's own
    /// while it is held, else the setting.
    pub(super) fn lens_fov(&self) -> f32 {
        self.camera.held().map_or(self.settings.camera.fov, |held| held.fov)
    }

    pub(super) fn set_lens_fov(&mut self, fov: f32) {
        match self.camera.held_mut() {
            Some(held) => held.fov = fov,
            None => self.settings.camera.fov = fov,
        }
    }

    /// The tilt shown, likewise.
    pub(super) fn lens_roll(&self) -> f32 {
        self.camera.held().map_or(self.camera.roll, |held| held.roll)
    }

    /// Ends a restored view: the free camera goes with it, whoever's switch
    /// was on, so that what comes next acts on the avatar's camera. Nothing
    /// without a restored view.
    pub(super) fn leave_scene(&mut self) {
        if self.camera.held().is_none() {
            return;
        }
        self.snapshots.ui.free.on = false;
        self.director.free = false;
        self.camera.release_hold();
        self.photo_free_camera();
    }

    fn scenes_replies(&mut self) {
        while let Some(reply) = self.scene_store.poll() {
            match (reply.request, reply.refused) {
                (Request::Save { scene, .. }, None) => {
                    self.scenes_ui.name.clear();
                    self.scene_message(tr!("scenes-saved", name = scene.name.as_str()));
                }
                (Request::Save { scene, .. }, Some(Refused::NameTaken(_))) => self.scenes_ui.replace = Some(scene),
                (Request::Add { scene }, None) => self.scene_message(tr!("scenes-imported", name = scene.name.as_str())),
                (_, Some(why)) => {
                    log::warn!("scenes: {why:?}");
                    let text = match why {
                        Refused::NameTaken(name) => tr!("scenes-name-taken", name = name),
                        Refused::Invalid(_) => tr!("scenes-refused-view").to_owned(),
                        Refused::Gone => tr!("scenes-gone").to_owned(),
                        Refused::Io(error) => tr!("scenes-failed", error = error),
                    };
                    self.scene_message(text);
                }
                _ => {}
            }
        }
    }

    /// The view as a Scene. Err: the notice that says why it cannot be saved.
    fn capture_scene(&self, name: String, with_avatar: bool, (width, height): (u32, u32)) -> Result<Scene, String> {
        if self.camera.mouselook() {
            return Err(tr!("scenes-refused-mouselook").to_owned());
        }
        // the view as rendered: every camera mode, roll and shake included
        let view = self.camera.view().inverse();
        let eye = view.transform_point3(Vec3::ZERO);
        let (sim, at, handle) = self
            .scene_region_at(eye)
            .ok_or_else(|| tr!("scenes-refused-no-region").to_owned())?;
        if self.world.rlva_hides_region(&sim) {
            return Err(tr!("scenes-refused-hidden").to_owned());
        }
        let me_avatar = if with_avatar {
            let (sim, at, _) = self
                .scene_region_at(self.world.agent.position)
                .ok_or_else(|| tr!("scenes-refused-no-region").to_owned())?;
            if self.world.rlva_hides_region(&sim) {
                return Err(tr!("scenes-refused-hidden").to_owned());
            }
            Some(AvatarLocation {
                sim,
                x: at.x.into(),
                y: at.y.into(),
                z: at.z.into(),
            })
        } else {
            None
        };
        let region_grid = self.world.grid_of(handle);
        let grid = scenes::grid_id(&self.settings.grid, &self.settings.custom_login_uri, region_grid.as_deref())
            .ok_or_else(|| tr!("scenes-refused-grid").to_owned())?;
        let scene = Scene {
            format: FORMAT,
            name,
            camera_specification: CameraSpecification {
                camera_location: CameraLocation {
                    grid,
                    sim,
                    x: at.x.into(),
                    y: at.y.into(),
                    z: at.z.into(),
                },
                camera_orientation: scenes::orientation(view.transform_vector3(Vec3::NEG_Z), view.transform_vector3(Vec3::Y)),
                camera_field_of_view: f64::from(self.camera.fov_y.to_degrees()),
                frustum_aspect_ratio: scenes::aspect(width, height),
                frustum_draw_distance: f64::from(
                    // (the user's own value, not one that stepping or
                    // Autotune has lowered for the moment)
                    self.camera
                        .held_draw_distance(match (self.settings.draw_stepping, &self.settings.autotune_hold) {
                            (Some(stepping), _) => stepping.user,
                            (None, Some(hold)) => hold.user(&self.settings).draw_distance,
                            (None, None) => self.settings.draw_distance,
                        }),
                ),
            },
            local_only_content: LocalOnlyContent { me_avatar },
        };
        match scene.check() {
            Ok(()) => Ok(scene),
            Err(Invalid::Name) => Err(tr!("scenes-refused-name").to_owned()),
            Err(why) => {
                log::warn!("scenes: the view cannot be recorded: {why:?}");
                Err(tr!("scenes-refused-view").to_owned())
            }
        }
    }

    /// The named region under a render-space position, and the position in it.
    fn scene_region_at(&self, p: Vec3) -> Option<(String, Vec3, aurora_net::RegionHandle)> {
        self.world.regions.values().find_map(|r| {
            let local = p - self.world.region_offset(r.handle)?;
            let inside = local.x >= 0.0 && local.y >= 0.0 && local.x < r.heightmap.size_x as f32 && local.y < r.heightmap.size_y as f32;
            (inside && !r.name.is_empty()).then(|| (r.name.clone(), local, r.handle))
        })
    }

    fn scene_message(&mut self, text: String) {
        if self.viewfinder_on() {
            let now = self.egui_ctx.input(|i| i.time);
            self.snapshots.vf.say(text, true, now);
        } else {
            self.world.notify_to_history(tr!("scenes-title").to_string(), text);
        }
    }

    /// AURORA_DEMO_SCENES=1: the Scenes window opens and saves the view,
    /// with the avatar's place, then a second Scene; the second is renamed
    /// and deleted, a save in mouselook is refused, and the window is left
    /// showing the first, then the viewer quits. The log gives each Scene as
    /// the folder holds it.
    fn scenes_demo(&mut self, size: (u32, u32)) {
        if !self.demo {
            return;
        }
        match std::env::var("AURORA_DEMO_SCENES").as_deref() {
            Ok("1") => {}
            Ok("restore") => return self.scenes_restore_demo(size),
            Ok("files") => return self.scenes_files_demo(size),
            _ => return,
        }
        const KEPT: &str = "Demo view";
        const PASSING: &str = "Second view";
        const RENAMED: &str = "Renamed view";
        let file_of = |app: &App, name: &str| {
            app.scene_store
                .entries()
                .iter()
                .find(|e| e.scene.name == name)
                .map(|e| e.file.clone())
        };
        let save = |app: &mut App, name: &str| {
            app.scenes_ui.name = name.to_owned();
            app.scenes_action(Action::Save { name: name.to_owned() }, size);
        };
        match self.frame_count {
            600 => {
                crate::ui::widgets::place_floater(
                    &self.egui_ctx,
                    crate::ui::scenes::WINDOW,
                    egui::pos2(340.0, 120.0),
                    egui::vec2(crate::ui::scenes::WIDTH, 200.0),
                );
                self.panels.scenes = true;
            }
            // what an earlier run left in the demo's own folder
            620 => {
                for file in [KEPT, PASSING, RENAMED]
                    .iter()
                    .filter_map(|name| file_of(self, name))
                    .collect::<Vec<_>>()
                {
                    self.scenes_action(Action::Delete { file }, size);
                }
            }
            // a lens and a tilt that are not the defaults, so that the log
            // and the file can be compared
            640 => {
                self.settings.camera.fov = 0.7;
                self.camera.roll = 10f32.to_radians();
            }
            660 => {
                self.scenes_ui.with_avatar = true;
                log::info!(
                    "demo scenes: view eye {:?} fov {:.3} roll {:.3} window {size:?} draw distance {}",
                    self.camera.view().inverse().transform_point3(Vec3::ZERO),
                    self.camera.fov_y.to_degrees(),
                    self.camera.roll.to_degrees(),
                    self.settings.draw_distance
                );
                save(self, KEPT);
            }
            700 => save(self, PASSING),
            740 => match file_of(self, PASSING) {
                Some(file) => self.scenes_action(
                    Action::Rename {
                        file,
                        name: RENAMED.to_owned(),
                    },
                    size,
                ),
                None => log::warn!("demo scenes: {PASSING} is missing"),
            },
            780 => {
                self.log_demo_scenes("after rename");
                match file_of(self, RENAMED) {
                    Some(file) => self.scenes_action(Action::Delete { file }, size),
                    None => log::warn!("demo scenes: {RENAMED} is missing"),
                }
            }
            820 => self.toggle_mouselook(),
            850 => save(self, "Refused view"),
            860 => self.toggle_mouselook(),
            // the same name again: the window asks before replacing
            900 => save(self, KEPT),
            940 => self.log_demo_scenes("at the end"),
            // after the last still: the lens as it was, and a clean quit
            990 => {
                self.settings.camera.fov = crate::camera::DEFAULT_FOV;
                self.camera.roll = 0.0;
            }
            1000 => {
                log::info!("demo scenes: quitting");
                self.confirm_exit(crate::ui::exit::Action::Quit);
            }
            _ => {}
        }
    }

    /// AURORA_DEMO_SCENES=restore, a launch after =1: "Demo view" is read
    /// from its file and restored under another draw distance setting and
    /// from the front of the avatar, then left three ways: Escape with the
    /// window open, Escape with it closed, and the window's button.
    fn scenes_restore_demo(&mut self, size: (u32, u32)) {
        // a setting that differs from the Scene's, in memory only
        const OWN: f32 = 128.0;
        let restore = |app: &mut App| {
            let found = app.scene_store.entries().iter().find(|e| e.scene.name == "Demo view");
            match found.map(|e| (e.file.clone(), serde_json::to_string(&e.scene).unwrap_or_default())) {
                Some((file, json)) => {
                    log::info!("demo scenes: file {file} {json}");
                    app.scenes_action(Action::Restore { file }, size);
                }
                None => log::warn!("demo scenes: Demo view is missing"),
            }
        };
        // the key as the keyboard gives it, bindings and all
        let escape = |app: &mut App| {
            let key = Input::key(winit::keyboard::KeyCode::Escape);
            app.on_input(key.clone(), true);
            app.on_input(key, false);
        };
        match self.frame_count {
            600 => {
                crate::ui::widgets::place_floater(
                    &self.egui_ctx,
                    crate::ui::scenes::WINDOW,
                    egui::pos2(340.0, 120.0),
                    egui::vec2(crate::ui::scenes::WIDTH, 200.0),
                );
                self.panels.scenes = true;
            }
            640 => {
                self.demo_own_draw_distance = Some(self.settings.draw_distance);
                self.settings.draw_distance = OWN;
                // so that restoring moves and turns the camera, not only
                // its lens
                self.switch_camera_view(crate::camera::CameraPreset::Front);
            }
            700 => {
                self.log_demo_view("before", size);
                restore(self);
            }
            800 => self.log_demo_view("restored", size),
            840 => escape(self),
            900 => {
                self.log_demo_view("escaped", size);
                restore(self);
            }
            920 => self.panels.scenes = false,
            960 => {
                self.log_demo_view("restored again", size);
                escape(self);
            }
            1020 => {
                self.log_demo_view("escaped, window closed", size);
                self.panels.scenes = true;
                restore(self);
            }
            1060 => {
                self.log_demo_view("restored for the button", size);
                self.scenes_action(Action::Leave, size);
            }
            1120 => self.log_demo_view("left", size),
            1140 => {
                self.switch_camera_view(crate::camera::CameraPreset::Rear);
                if let Some(own) = self.demo_own_draw_distance.take() {
                    self.settings.draw_distance = own;
                }
            }
            1150 => {
                log::info!("demo scenes: quitting");
                self.confirm_exit(crate::ui::exit::Action::Quit);
            }
            _ => {}
        }
    }

    /// AURORA_DEMO_SCENES=files, a launch after =1: "Demo view" is saved to a
    /// file without the avatar's place, deleted, loaded back twice (the
    /// second load gets a number) and restored. The dialogs themselves are
    /// not opened: the file is one in the demo's own folder.
    fn scenes_files_demo(&mut self, size: (u32, u32)) {
        const KEPT: &str = "Demo view";
        const TAKEN: &str = "Demo view (2)";
        let path = crate::settings::account_dir(&self.world.agent_id).join("scene-demo-export.json");
        let file_of = |app: &App, name: &str| {
            app.scene_store
                .entries()
                .iter()
                .find(|e| e.scene.name == name)
                .map(|e| e.file.clone())
        };
        match self.frame_count {
            600 => {
                crate::ui::widgets::place_floater(
                    &self.egui_ctx,
                    crate::ui::scenes::WINDOW,
                    egui::pos2(340.0, 60.0),
                    egui::vec2(crate::ui::scenes::WIDTH, 200.0),
                );
                self.panels.scenes = true;
            }
            620 => {
                if let Some(file) = file_of(self, TAKEN) {
                    self.scenes_action(Action::Delete { file }, size);
                }
            }
            // the panel that says what the file holds, left for a still
            660 => self.scenes_ui.exporting = file_of(self, KEPT).map(|file| (file, false)),
            760 => match file_of(self, KEPT) {
                Some(file) => {
                    self.scenes_ui.exporting = None;
                    match self.scene_file_bytes(&file, false) {
                        Ok((_, bytes)) => {
                            log::info!("demo scenes: exported {}", String::from_utf8_lossy(&bytes));
                            if let Err(e) = crate::atomic_file::write(&path, &bytes) {
                                log::warn!("demo scenes: not written: {e}");
                            }
                        }
                        Err(why) => log::warn!("demo scenes: not exported: {why}"),
                    }
                    self.scenes_action(Action::Delete { file }, size);
                }
                None => log::warn!("demo scenes: {KEPT} is missing"),
            },
            800 => self.log_demo_scenes("after delete"),
            820 | 860 => self.scene_take_in(scenes::from_file(&path).map(Box::new)),
            900 => self.log_demo_scenes("after two loads"),
            920 => {
                self.demo_own_draw_distance = Some(self.settings.draw_distance);
                self.switch_camera_view(crate::camera::CameraPreset::Front);
            }
            960 => match file_of(self, KEPT) {
                Some(file) => self.scenes_action(Action::Restore { file }, size),
                None => log::warn!("demo scenes: {KEPT} did not come back"),
            },
            1040 => self.log_demo_view("restored from the file", size),
            1100 => {
                self.scenes_action(Action::Leave, size);
                self.switch_camera_view(crate::camera::CameraPreset::Rear);
                // the demo's folder as the =1 launch left it
                if let Some(file) = file_of(self, TAKEN) {
                    self.scenes_action(Action::Delete { file }, size);
                }
                let _ = std::fs::remove_file(&path);
            }
            1150 => {
                log::info!("demo scenes: quitting");
                self.confirm_exit(crate::ui::exit::Action::Quit);
            }
            _ => {}
        }
    }

    fn log_demo_view(&self, when: &str, size: (u32, u32)) {
        let view = self.camera.view().inverse();
        let eye = view.transform_point3(Vec3::ZERO);
        let o = scenes::orientation(view.transform_vector3(Vec3::NEG_Z), view.transform_vector3(Vec3::Y));
        log::info!(
            "demo scenes: {when}: eye {eye:?} yaw {:.3} pitch {:.3} roll {:.3} fov {:.3} window {size:?} drawn {} setting {} free {} held {}",
            o.yaw,
            o.pitch,
            o.roll,
            self.camera.fov_y.to_degrees(),
            self.scene.draw_distance,
            self.settings.draw_distance,
            self.camera.free().is_some(),
            self.camera.held().is_some()
        );
    }

    fn log_demo_scenes(&self, when: &str) {
        let entries = self.scene_store.entries();
        log::info!("demo scenes: {} saved {when}", entries.len());
        for e in entries {
            log::info!("demo scenes: {} {}", e.file, serde_json::to_string(&e.scene).unwrap_or_default());
        }
    }
}
