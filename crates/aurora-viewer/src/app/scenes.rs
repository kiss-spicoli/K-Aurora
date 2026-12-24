//! Scenes in the app (`crate::scenes`, K-Aurora#14): what a Scene takes from
//! the view when it is saved, when saving is refused, and the window's
//! actions. Aurora's own.

use super::App;
use crate::scenes::{
    self, AvatarLocation, CameraLocation, CameraSpecification, FORMAT, Invalid, LocalOnlyContent, Refused, Request, Scene,
};
use crate::theme::Palette;
use crate::ui::scenes::Action;
use crate::world::notifications::{Data, Kind};
use aurora_i18n::tr;
use glam::Vec3;

impl App {
    pub(super) fn scenes_window(&mut self, ctx: &egui::Context, p: &Palette, size: (u32, u32)) {
        self.scenes_demo(size);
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
        let action = self
            .scenes_ui
            .show(ctx, p, &mut open, self.scene_store.entries(), &|sim| world.rlva_hides_region(sim));
        if self.in_world() {
            self.panels.scenes = open;
        }
        if let Some(action) = action {
            self.scenes_action(action, size);
        }
    }

    fn scenes_action(&mut self, action: Action, size: (u32, u32)) {
        if matches!(action, Action::Save { .. }) {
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
            Action::Rename { file, name } => Request::Rename { file, name },
            Action::Delete { file } => Request::Delete { file },
        };
        if let Err(e) = self.scene_store.ask(request) {
            self.scene_message(tr!("scenes-failed", error = e.to_string()));
        }
    }

    fn scenes_replies(&mut self) {
        while let Some(reply) = self.scene_store.poll() {
            match (reply.request, reply.refused) {
                (Request::Save { scene, .. }, None) => {
                    self.scenes_ui.name.clear();
                    self.scene_message(tr!("scenes-saved", name = scene.name.as_str()));
                }
                (Request::Save { scene, .. }, Some(Refused::NameTaken(_))) => self.scenes_ui.replace = Some(scene),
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
                frustum_draw_distance: f64::from(self.settings.draw_distance),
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
            self.world.notifications.push(Kind::Info, tr!("scenes-title"), text, Data::None);
        }
    }

    /// AURORA_DEMO_SCENES=1: the Scenes window opens and saves the view,
    /// with the avatar's place, then a second Scene; the second is renamed
    /// and deleted, a save in mouselook is refused, and the window is left
    /// showing the first, then the viewer quits. The log gives each Scene as
    /// the folder holds it.
    fn scenes_demo(&mut self, size: (u32, u32)) {
        if !self.demo || std::env::var("AURORA_DEMO_SCENES").as_deref() != Ok("1") {
            return;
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

    fn log_demo_scenes(&self, when: &str) {
        let entries = self.scene_store.entries();
        log::info!("demo scenes: {} saved {when}", entries.len());
        for e in entries {
            log::info!("demo scenes: {} {}", e.file, serde_json::to_string(&e.scene).unwrap_or_default());
        }
    }
}
