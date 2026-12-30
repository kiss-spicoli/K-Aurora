//! A test run in the app (K-Aurora#39): on the user's press, each saved Scene
//! is gone to and pictured with the Calibration Reference off, on and off
//! again. The order of the steps is `crate::test_pictures`; here they are
//! carried out. Nothing is saved to the settings file from Start until the
//! settings are back.

use super::App;
use crate::looks::LookUndo;
use crate::scenes::{self, Scene};
use crate::settings::Settings;
use crate::test_pictures::{Do, End, Item, Missing, Run, Seen, Shot, Teleport};
use crate::theme::Palette;
use crate::ui::scenes::TestAsk;
use crate::world::World;
use crate::world::eep_env::OwnEnvironment;
use crate::world::teleport_cancel::Cancelled;
use aurora_i18n::tr;
use aurora_render::Renderer;
use glam::Vec3;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The folder of the pictures, in the account's.
const FOLDER: &str = "test-pictures";
/// The longest wait for the demo channel's start to find the list of Scenes.
const LIST_WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct State {
    /// The run going on.
    run: Option<Box<Active>>,
    /// The demo channel asked for a run whose list of Scenes is still read:
    /// since when, and the names (None: all).
    wanted: Option<(Instant, Option<Vec<String>>)>,
    /// The run is restoring a Scene: that restore saves nothing.
    pub(super) restoring: bool,
    /// The renderer was asked for a picture of a run's, which has not come.
    asked_for: bool,
}

/// The settings a run changes, as they were at Start.
struct Kept {
    look: LookUndo,
    fov: f32,
    director_fov: Option<f32>,
    photo_fov: Option<f32>,
    save_blocked: bool,
}

impl Kept {
    /// Keep them, and hold the settings file from here on.
    fn take(s: &mut Settings) -> Self {
        let kept = Kept {
            look: crate::looks::before_run(s),
            fov: s.camera.fov,
            director_fov: s.director_fov_before,
            photo_fov: s.photo_fov_before,
            save_blocked: s.save_blocked,
        };
        // what Autotune, draw distance stepping or the photo quality hold
        // over the user's own values ends here: all three pictures are of
        // the user's values
        crate::looks::after_run(s, crate::looks::before_run(s));
        s.save_blocked = true;
        kept
    }

    fn give_back(self, s: &mut Settings) {
        crate::looks::after_run(s, self.look);
        // the user's own view angle, whether the photo mode, which keeps it
        // aside, is open now or was at Start
        let own = self.photo_fov.unwrap_or(self.fov);
        if s.photo_fov_before.is_some() {
            s.photo_fov_before = Some(own);
            s.camera.fov = if self.photo_fov.is_some() { self.fov } else { own };
        } else {
            s.camera.fov = own;
        }
        s.director_fov_before = self.director_fov;
        s.save_blocked = self.save_blocked;
    }
}

struct Active {
    run: Run,
    scenes: Vec<Scene>,
    folder: PathBuf,
    /// The lines of run.txt.
    log: Vec<String>,
    account: uuid::Uuid,
    /// What is given back at the end.
    kept: Kept,
    camera: crate::camera::Camera,
    /// The angle and roll the Director's window was to give back.
    director_opened: Option<(f32, f32)>,
    /// The user's own never-draw list and large-surface protection.
    protections: serde_json::Map<String, serde_json::Value>,
    /// The user's own sky, water and time of day.
    environment: OwnEnvironment,
    /// The run has put another over it since it was last given back.
    environment_touched: bool,
    travels: Travels,
    /// How many teleports the plan counted at Start.
    teleports: usize,
    /// Pictures saved to the folder.
    written: usize,
    /// Why the last picture that could not be saved was not.
    write_error: Option<String>,
    /// The region the camera kept is placed in.
    region: Option<aurora_net::RegionHandle>,
    /// The Reference was on at Start.
    started_on: bool,
    /// What was still loading at the last frame, for run.txt.
    loading: String,
    picture: Option<Picture>,
    /// Where the current teleport was asked to land, until it has arrived.
    landing: Option<Vec3>,
    /// The demo's own region and its name: the offline teleport arrives in it,
    /// and it is renamed to the destination for the run.
    demo_home: Option<(aurora_net::RegionHandle, String)>,
}

/// What the run's teleports have come to.
#[derive(Default)]
struct Travels {
    /// One has arrived: the avatar is not where Start found it.
    arrived: bool,
    /// One given up on is still under way.
    abandoned: bool,
    /// The last one given up may still arrive.
    may_arrive: bool,
    /// Where that one was going, when that is not where the avatar was.
    to: Option<String>,
}

impl Travels {
    /// One was given up: `stays` is whether the avatar stays for sure, `to`
    /// the region it was going to, `here` the one the avatar is in.
    fn given_up(&mut self, stays: bool, to: &str, here: &str) {
        self.abandoned = !stays;
        if !stays {
            self.may_arrive = true;
            self.to = (!to.eq_ignore_ascii_case(here)).then(|| to.to_owned());
        }
    }

    /// The run's teleport has arrived: one given up before it cannot come any
    /// more.
    fn arrived(&mut self) {
        *self = Travels {
            arrived: true,
            ..Default::default()
        };
    }

    /// The avatar is at rest in `region`: in the one of the teleport given up,
    /// that teleport came after all.
    fn seen(&mut self, region: &str) {
        if self.to.as_deref().is_some_and(|to| to.eq_ignore_ascii_case(region)) {
            self.arrived();
        }
    }
}

/// A picture on its way.
struct Picture {
    path: PathBuf,
    /// A frame without interface and name tags has been drawn.
    staged: bool,
    asked: bool,
    saved: Option<bool>,
    /// run.txt's line, said once the file is there.
    line: String,
}

fn file_name(scene: usize, shot: Shot, name: &str) -> String {
    let shot = match shot {
        Shot::Before => "1-off",
        Shot::Reference => "2-on",
        Shot::After => "3-off",
    };
    format!("{:02}-{shot}-{}.png", scene + 1, scenes::file_stem(name))
}

impl App {
    /// Where a run would start from and write to.
    pub(super) fn test_run_ask(&self) -> TestAsk {
        let folder = crate::settings::account_dir(&self.world.agent_id).join(FOLDER);
        TestAsk::new(crate::cache_location::display(&folder))
    }

    pub(super) fn test_run_on(&self) -> bool {
        self.test_pictures.run.is_some()
    }

    /// A picture of the run is on its way: the world is drawn bare.
    pub(super) fn test_picture_pending(&self) -> bool {
        self.test_pictures.run.as_ref().is_some_and(|a| a.picture.is_some())
    }

    /// A run over the Scenes of these files, in the list's order.
    pub(super) fn test_run_start(&mut self, files: &[String]) {
        if let Err(why) = self.test_run_begin(files) {
            log::warn!("test run: not started: {why}");
            self.scene_message(tr!("scenes-test-not-started", error = why));
        }
    }

    fn test_run_begin(&mut self, wanted: &[String]) -> Result<(), String> {
        if self.test_run_on() || !self.in_world() {
            return Err(tr!("scenes-test-busy").to_owned());
        }
        let (files, scenes): (Vec<_>, Vec<_>) = self
            .scene_store
            .entries()
            .iter()
            .filter(|e| wanted.contains(&e.file))
            .map(|e| (e.file.clone(), e.scene.clone()))
            .unzip();
        if scenes.is_empty() {
            return Err(tr!("scenes-test-none").to_owned());
        }
        if let Some(why) = super::scenes::restore_refused(self.world.rlva.camera_view_held(), self.vr_mode) {
            return Err(why);
        }
        let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
        let folder = crate::settings::account_dir(&self.world.agent_id).join(FOLDER).join(&stamp);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let items: Vec<Item> = files.iter().zip(&scenes).map(|(file, scene)| item(file, scene)).collect();
        let teleports = crate::test_pictures::teleports(&items, &self.world.region_name());
        let demo_home = self
            .demo
            .then_some(self.world.main_region)
            .flatten()
            .map(|handle| (handle, self.world.region_name()));
        let protections = crate::looks::own_protections(&self.settings);
        let environment = self.world.eep.own_environment();
        self.world.hold_environment_saves();
        let active = Active {
            run: Run::new(items),
            scenes,
            folder,
            log: vec![format!("Test run {stamp}")],
            account: self.world.agent_id,
            started_on: crate::looks::reference_on(&self.settings),
            kept: Kept::take(&mut self.settings),
            camera: self.camera.clone(),
            region: self.world.main_region,
            director_opened: self.director.opened_view(),
            protections,
            environment,
            environment_touched: false,
            travels: Travels::default(),
            teleports,
            written: 0,
            write_error: None,
            loading: String::new(),
            picture: None,
            landing: None,
            demo_home,
        };
        self.test_pictures.run = Some(Box::new(active));
        log::info!("test run: started");
        Ok(())
    }

    /// What counts as Stop: a teleport of the user's own, a lost connection,
    /// the exit.
    pub(super) fn test_run_stop(&mut self) {
        self.test_pictures.wanted = None;
        let Some(mut active) = self.test_pictures.run.take() else {
            return;
        };
        let acts = active.run.stop();
        self.test_run_obey(active, acts);
    }

    /// The user's Stop: the run's teleport under way is given up with it.
    pub(super) fn test_run_user_stop(&mut self) {
        self.test_pictures.wanted = None;
        let Some(mut active) = self.test_pictures.run.take() else {
            return;
        };
        let acts = active.run.user_stop();
        self.test_run_obey(active, acts);
    }

    /// Give up the run's teleport: a name still looked up sends nothing, a
    /// request that left is cancelled. True when the avatar stays for sure.
    fn test_run_give_up_teleport(&mut self) -> bool {
        let looked_up = self.named_teleport.forget();
        let offline = self.demo_tp_start.is_some();
        match self.world.give_up_teleport() {
            Some(outcome) => {
                let outcome = if looked_up { Cancelled::Dropped } else { outcome };
                let dropped = outcome == Cancelled::Dropped;
                self.teleport_cancelled(outcome);
                offline || dropped
            }
            None => !self.world.teleporting,
        }
    }

    /// The demo channel's start: the Scenes are read first.
    pub(super) fn test_run_wanted(&mut self, names: Option<Vec<String>>) -> Result<(), String> {
        let dir = crate::settings::account_dir(&self.world.agent_id).join(scenes::FOLDER);
        self.scene_store.follow(dir).map_err(|e| e.to_string())?;
        // a list already read answers a wrong name at once
        if !self.scene_store.entries().is_empty() {
            self.test_run_files(names.as_deref())?;
        }
        self.test_pictures.wanted = Some((Instant::now(), names));
        Ok(())
    }

    /// The files of the named Scenes (None: all). Err on a name none has.
    fn test_run_files(&self, names: Option<&[String]>) -> Result<Vec<String>, String> {
        let entries = self.scene_store.entries();
        if let Some(name) = names.and_then(|names| names.iter().find(|n| !entries.iter().any(|e| e.scene.name == **n))) {
            return Err(format!("no Scene is named {name}"));
        }
        Ok(entries
            .iter()
            .filter(|e| names.is_none_or(|names| names.contains(&e.scene.name)))
            .map(|e| e.file.clone())
            .collect())
    }

    /// Every frame: one step of the run.
    pub(super) fn test_run_frame(&mut self, renderer: &mut Renderer) {
        // (its answers are taken in by the Scenes window's frame)
        let listed = !self.scene_store.entries().is_empty();
        if let Some((_, names)) = self
            .test_pictures
            .wanted
            .take_if(|(since, _)| listed || since.elapsed() >= LIST_WAIT)
        {
            match self.test_run_files(names.as_deref()) {
                Ok(files) => self.test_run_start(&files),
                Err(why) => log::warn!("test run: {why}"),
            }
        }
        let Some(mut active) = self.test_pictures.run.take() else {
            return;
        };
        // a teleport that is not the run's counts as Stop
        let elsewhere = self.world.teleporting && active.landing.is_none() && !active.travels.abandoned;
        if !self.in_world() || self.world.agent_id != active.account || elsewhere {
            let acts = active.run.stop();
            self.test_run_obey(active, acts);
            return;
        }
        // the offline teleport lands in the same region: named as the one asked
        if active.demo_home.is_some()
            && active.landing.is_some()
            && self.demo_tp_start.is_none()
            && !self.world.tp_failed
            && let Some(item) = active.run.items().get(active.run.scene())
            && let Some(region) = self.world.main_region.and_then(|h| self.world.regions.get_mut(&h))
        {
            region.name = item.region.clone();
        }
        let teleport = if self.world.tp_failed && active.landing.is_some() {
            Teleport::Failed
        } else if self.world.teleporting || self.demo_tp_start.is_some() {
            Teleport::Under
        } else {
            Teleport::None
        };
        let held = self.drawing_paused();
        let stats = &self.scene.stats;
        let quiet = !held
            && !self.world.teleporting
            && self.scene.textures.pending_in_view() == 0
            && stats.geom_pending == 0
            && stats.jobs == 0
            && stats.sync_backlog == 0
            && self.scene.loading_avatars().is_empty()
            && renderer.settings_applied()
            && !renderer.order_pending()
            && renderer.photo_ready();
        if !quiet {
            active.loading = format!(
                "textures {}, geometry {}, jobs {}, backlog {}, avatars {}, shaders applied {}, order pending {}, photo ready {}",
                self.scene.textures.pending_in_view(),
                stats.geom_pending,
                stats.jobs,
                stats.sync_backlog,
                self.scene.loading_avatars().len(),
                renderer.settings_applied(),
                renderer.order_pending(),
                renderer.photo_ready()
            );
        }
        let region = self.world.region_name();
        if !self.world.teleporting {
            active.travels.seen(&region);
        }
        if let Some(landing) = active.landing
            && teleport == Teleport::None
            && active
                .run
                .items()
                .get(active.run.scene())
                .is_some_and(|i| i.region.eq_ignore_ascii_case(&region))
        {
            let off = self.world.agent.position.distance(landing);
            active.log.push(format!("  arrived {off:.1} m from the point asked"));
            active.landing = None;
            active.travels.arrived();
        }
        let acts = active.run.step(&Seen {
            now: Instant::now(),
            region: &region,
            teleport,
            quiet,
            held,
            exposure: renderer.exposure_reading(),
            picture: active.picture.as_ref().and_then(|p| p.saved),
        });
        if active.picture.as_ref().is_some_and(|p| p.saved.is_some()) {
            active.picture = None;
        }
        self.test_run_obey(active, acts);
    }

    /// A picture of the run's is still to be asked for.
    pub(super) fn test_run_picture_due(&self) -> bool {
        let picture = self.test_pictures.run.as_ref().and_then(|a| a.picture.as_ref());
        picture.is_some_and(|p| !p.asked && p.saved.is_none())
    }

    /// Before the frame is sent: ask for the run's picture, in turn with the
    /// others who take one.
    pub(super) fn test_run_request(&mut self, renderer: &mut Renderer) {
        let awaited = self
            .test_pictures
            .run
            .as_ref()
            .and_then(|a| a.picture.as_ref())
            .is_some_and(|p| p.asked && p.saved.is_none());
        take_back(
            &mut self.test_pictures.asked_for,
            awaited,
            &mut renderer.capture_scene,
            &mut renderer.captured,
        );
        let others = self.drawing_paused()
            || self.pictures_wait
            || self.scene_capture_pending
            || self.inventory_images.capturing.is_some()
            || self.inventory_images.staged
            || self.inventory_images.auto_capture_pending
            || self.report_abuse.capture_pending
            || renderer.capture_scene;
        let Some(picture) = self.test_pictures.run.as_mut().and_then(|a| a.picture.as_mut()) else {
            return;
        };
        if !picture.staged {
            picture.staged = true;
        } else if !picture.asked && picture.saved.is_none() && !others {
            picture.asked = true;
            if renderer.can_capture() {
                // (one that came too late for an earlier shot is not this one)
                renderer.captured = None;
                renderer.capture_scene = true;
                self.test_pictures.asked_for = true;
            } else {
                picture.saved = Some(false);
            }
        }
    }

    /// The picture asked has come: save it.
    pub(super) fn test_run_captured(&mut self, renderer: &mut Renderer) {
        let Some(picture) = self.test_pictures.run.as_mut().and_then(|a| a.picture.as_mut()) else {
            return;
        };
        if !picture.asked || picture.saved.is_some() {
            return;
        }
        let Some((w, h, pixels)) = renderer.captured.take() else {
            return;
        };
        self.test_pictures.asked_for = false;
        if renderer.captured_order_pending() {
            picture.asked = false;
            return;
        }
        let saved = save_picture(&picture.path, &pixels, w, h);
        picture.saved = Some(saved.is_ok());
        let line = std::mem::take(&mut picture.line);
        let Some(active) = self.test_pictures.run.as_mut() else {
            return;
        };
        match saved {
            Ok(()) => {
                active.written += 1;
                active.log.push(line);
            }
            Err(e) => {
                log::warn!("test run: picture not saved: {e}");
                active.log.push(format!("{line}: not written, {e}"));
                active.write_error = Some(e);
            }
        }
    }

    fn test_run_obey(&mut self, mut active: Box<Active>, acts: Vec<Do>) {
        let mut acts: std::collections::VecDeque<Do> = acts.into();
        while let Some(act) = acts.pop_front() {
            match act {
                Do::Teleport { scene } => {
                    let name = active.scenes[scene].name.clone();
                    active.log.push(format!("{}. {name}: teleport", scene + 1));
                    match self.test_run_teleport(&active.scenes[scene]) {
                        Ok(landing) => active.landing = Some(landing),
                        Err(why) => acts.extend(active.run.refused(why)),
                    }
                }
                Do::Show { scene, shot } => {
                    active.landing = None;
                    if let Err(why) = self.test_run_show(&mut active, scene, shot) {
                        acts.extend(active.run.refused(why));
                    }
                }
                Do::Take { scene, shot, exposure } => {
                    // once more just before the picture: the view and the
                    // Reference as the shot's, whatever was touched meanwhile
                    if let Err(why) = self.test_run_show(&mut active, scene, shot) {
                        acts.extend(active.run.refused(why));
                        continue;
                    }
                    let name = &active.scenes[scene].name;
                    let file = file_name(scene, shot, name);
                    let line = format!("{}. {name}: {file}, exposure {exposure:.3}", scene + 1);
                    active.picture = Some(Picture {
                        line,
                        path: active.folder.join(file),
                        staged: false,
                        asked: false,
                        saved: None,
                    });
                }
                Do::Note { scene, shot, why } => {
                    if why == Missing::NotArrived && self.world.teleporting {
                        // (a cancel only sent may come too late)
                        let stays = self.test_run_give_up_teleport();
                        let here = self.world.region_name();
                        active.travels.given_up(stays, &active.run.items()[scene].region, &here);
                    }
                    active.picture = None;
                    active.landing = None;
                    let name = &active.scenes[scene].name;
                    let what = match shot {
                        Some(shot) => format!("no picture {}", file_name(scene, shot, name)),
                        None => "skipped".to_owned(),
                    };
                    active.log.push(format!("{}. {name}: {what}, {}", scene + 1, said(&why)));
                    if why == Missing::NotLoaded {
                        active.log.push(format!("  still loading: {}", active.loading));
                    }
                }
                Do::CancelTeleport => {
                    let stays = self.test_run_give_up_teleport();
                    active.travels.may_arrive |= !stays;
                    active.log.push(stop_line(stays).to_owned());
                }
                Do::Finish(end) => {
                    self.test_run_finish(*active, end);
                    return;
                }
            }
        }
        self.test_pictures.run = Some(active);
    }

    /// Err: why the Scene's region is not gone to.
    fn test_run_teleport(&mut self, scene: &Scene) -> Result<Vec3, String> {
        if let Some(why) = super::scenes::restore_refused(self.world.rlva.camera_view_held(), self.vr_mode) {
            return Err(why);
        }
        let at = &scene.camera_specification.camera_location;
        if self.world.rlva_hides_region(&at.sim) {
            return Err(tr!("scenes-restore-hidden").to_owned());
        }
        let here = self.world.main_region.and_then(|h| self.world.grid_of(h));
        let here = scenes::grid_id(&self.settings.grid, &self.settings.custom_login_uri, here.as_deref());
        if here.as_ref() != Some(&at.grid) {
            return Err(tr!("scenes-test-grid").to_owned());
        }
        let [x, y, z] = scene.avatar_place().unwrap_or([at.x, at.y, at.z]);
        let landing = Vec3::new(x as f32, y as f32, z as f32);
        // (the run's own teleport: the stop in begin_teleport finds no run,
        // which `test_run_obey` holds while it acts)
        let asking = self.suitcase_ask.is_some();
        if self.teleport_to_location(at.sim.clone(), landing) {
            Ok(landing)
        } else {
            // the Scene is skipped: no question stays behind for it
            if !asking {
                self.suitcase_ask = None;
            }
            Err("the teleport was refused".to_owned())
        }
    }

    /// The Reference as the shot has it, then the Scene's view.
    fn test_run_show(&mut self, active: &mut Active, scene: usize, shot: Shot) -> Result<(), String> {
        let on = shot.reference_on();
        crate::looks::set_reference(&mut self.settings, on);
        crate::looks::keep_protections(&mut self.settings, &active.protections);
        // (nothing else moves the time of day while a run goes on)
        if on {
            if !self.settings.reference_sky {
                self.panels.time_of_day = self.settings.time_of_day;
                active.environment_touched = true;
            }
        } else if self.world.eep.parcel_held() {
            // (a parcel's own sky stays; put on again if the run moved it)
            if std::mem::take(&mut active.environment_touched) {
                self.world.reapply_parcel_environment();
            }
        } else {
            // every picture with the Reference off shows the user's own sky,
            // whatever was picked while the run went on
            self.world.eep.give_back_own(&active.environment);
            self.panels.time_of_day = if active.started_on {
                self.settings.time_of_day
            } else {
                self.world.eep.parcel_form().1
            };
            active.environment_touched = false;
        }
        self.snapshots.settings_changed = true;
        self.test_pictures.restoring = true;
        let restored = self.restore_scene(&active.run.items()[scene].file);
        self.test_pictures.restoring = false;
        restored
    }

    fn test_run_finish(&mut self, mut active: Active, end: End) {
        // (a change of account or a lost connection stops the run before
        // the settings are swapped: back_to_login)
        self.panels.time_of_day = give_back(active.kept, &active.environment, &mut self.settings, &mut self.world);
        let roll_at_start = active.camera.roll;
        if self.world.main_region == active.region {
            self.camera = active.camera;
            self.set_mouselook_grab(self.camera.mouselook());
        } else {
            // the camera kept is placed in another region
            self.reset_camera_view_only();
        }
        // (a tilt a Scene's view set is not one for the Director to keep)
        self.camera.take_tilt_set();
        let own = self.settings.photo_fov_before.unwrap_or(self.settings.camera.fov);
        self.director
            .restore_opened_view(&mut self.settings, active.director_opened, (own, roll_at_start));
        self.snapshots.settings_changed = true;
        // (what the user changed during the run reaches the file)
        if !self.demo || demo_saves() {
            self.settings.save();
        }
        if let Some((handle, name)) = active.demo_home
            && let Some(region) = self.world.regions.get_mut(&handle)
        {
            region.name = name;
        }
        let last = match end {
            End::Done => "Done.",
            End::Failing => "Ended: two Scenes in a row failed.",
            End::Stopped => "Stopped.",
        };
        active.log.push(last.to_owned());
        let file = active.folder.join("run.txt");
        let log_error = crate::atomic_file::write(&file, (active.log.join("\n") + "\n").as_bytes())
            .err()
            .map(|e| e.to_string());
        if let Some(e) = &log_error {
            log::warn!("test run: run.txt not written: {e}");
        }
        log::info!("test run: {last}");
        let text = end_text(&Ended {
            end,
            written: active.written,
            total: active.run.items().len() * 3,
            folder: &crate::cache_location::display(&active.folder),
            write_error: active.write_error.as_deref(),
            log_error: log_error.as_deref(),
            may_arrive: active.travels.may_arrive,
            // (in the region of the start the camera kept is given back)
            view_turned: active.travels.arrived && self.world.main_region != active.region,
        });
        // over the photo mode the message is a passing line, and a logout ends
        // the photo mode: the bell's History keeps it
        if self.viewfinder_on() {
            self.world.keep_in_history(tr!("scenes-title").to_string(), text.clone());
        }
        self.scene_message(text);
    }

    /// The sign over the world while a run goes on, with its Stop.
    pub(super) fn test_run_sign(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(active) = &self.test_pictures.run else {
            return;
        };
        let scenes = active.run.items().len();
        let scene = (active.run.scene() + 1).min(scenes);
        let text = tr!("scenes-test-running", teleports = active.teleports, scene = scene, scenes = scenes);
        if run_sign(ctx, p, text.to_owned()) {
            self.test_run_user_stop();
        }
    }
}

/// The end of a run, whatever ended it: the user's settings and their own sky
/// and water are theirs again, and the saves of both go on. Returns the time
/// of day the environment window is to show.
fn give_back(kept: Kept, environment: &OwnEnvironment, settings: &mut Settings, world: &mut World) -> u8 {
    kept.give_back(settings);
    // what was taken at Start, whatever stands now; then the saves go on
    world.eep.give_back_own(environment);
    let time_of_day = world.eep.parcel_form().1;
    if world.eep.parcel_held() {
        world.reapply_parcel_environment();
    }
    world.eep.hold_saves_for_run(false);
    time_of_day
}

/// A picture asked of the renderer that no run waits for any more (Stop, a
/// limit) is not left for the next who takes one: the request still waiting
/// there is taken back, and what came is dropped.
fn take_back<T>(asked_for: &mut bool, awaited: bool, capture_scene: &mut bool, captured: &mut Option<T>) {
    if *asked_for && !awaited {
        *asked_for = false;
        *capture_scene = false;
        *captured = None;
    }
}

/// Save one picture. A file half written is not left behind.
fn save_picture(path: &Path, pixels: &[u8], w: u32, h: u32) -> Result<(), String> {
    image::save_buffer(path, pixels, w, h, image::ExtendedColorType::Rgba8).map_err(|e| {
        // (none there: nothing to take away)
        let _ = std::fs::remove_file(path);
        e.to_string()
    })
}

/// What the end of a run has to tell.
struct Ended<'a> {
    end: End,
    written: usize,
    total: usize,
    folder: &'a str,
    write_error: Option<&'a str>,
    log_error: Option<&'a str>,
    may_arrive: bool,
    view_turned: bool,
}

/// The message at the end of a run: how it ended, how many of the pictures
/// are there, and what could not be written.
fn end_text(ended: &Ended) -> String {
    let mut text = match ended.end {
        End::Done => tr!("scenes-test-done").to_owned(),
        End::Failing => tr!("scenes-test-failing").to_owned(),
        End::Stopped => tr!("scenes-test-stopped").to_owned(),
    };
    let state = match ended.written {
        0 => "none",
        n if n >= ended.total => "all",
        _ => "some",
    };
    let mut say = |more: &str| {
        text.push(' ');
        text.push_str(more);
    };
    say(&tr!(
        "scenes-test-count",
        state = state,
        written = ended.written,
        total = ended.total,
        folder = ended.folder
    ));
    if let Some(e) = ended.write_error {
        say(&tr!("scenes-test-write-failed", error = e));
    }
    if let Some(e) = ended.log_error {
        say(&tr!("scenes-test-log-failed", error = e));
    }
    if ended.may_arrive {
        say(tr!("scenes-test-may-arrive"));
    }
    if ended.view_turned {
        say(tr!("scenes-test-view"));
    }
    text
}

/// run.txt's line for a Stop during a teleport: `stays` is whether the avatar
/// stays for sure.
fn stop_line(stays: bool) -> &'static str {
    if stays {
        "  Stop: the teleport was given up"
    } else {
        "  Stop: too late to be sure, the teleport may still arrive"
    }
}

/// Draw the sign over everything, the teleport screen too: true on its Stop.
/// Called after whatever else claims the top, once a frame.
fn run_sign(ctx: &egui::Context, p: &Palette, text: String) -> bool {
    let mut stop = false;
    let area = egui::Area::new(egui::Id::unique("test_run_sign"))
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 48.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            crate::ui::widgets::overlay(ui, p, egui::Margin::same(8), |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(text).color(p.warn));
                    stop = ui.button(tr!("scenes-test-stop")).clicked();
                });
            });
        });
    ctx.move_to_top(area.response.layer_id);
    stop
}

/// The offline demo saves the settings and the local environment like a
/// session, to show what a run leaves in the files: only in the test install's
/// own data folder, and only when asked (docs/TESTING.md).
pub(super) fn demo_saves() -> bool {
    std::env::var_os("AURORA_DEMO_SAVE_SETTINGS").is_some_and(|v| v == "1") && aurora_updater::test_environment().is_some()
}

fn item(file: &str, scene: &Scene) -> Item {
    Item {
        file: file.to_owned(),
        region: scene.camera_specification.camera_location.sim.clone(),
    }
}

/// Why, as run.txt says it.
fn said(why: &Missing) -> &str {
    match why {
        Missing::Refused(why) => why,
        Missing::TeleportFailed => "the teleport failed",
        Missing::NotArrived => "did not arrive",
        Missing::NotLoaded => "not loaded",
        Missing::ExposureNotSettled => "exposure not settled",
        Missing::NoPicture => "no picture was written",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_cannot_be_written_is_told_at_the_end() {
        let dir = std::env::temp_dir().join(format!("aurora-test-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let pixels = [0u8; 16];
        assert_eq!(save_picture(&dir.join("one.png"), &pixels, 2, 2), Ok(()));
        // a folder that cannot be written: a file stands where it should be
        let folder = dir.join("run");
        std::fs::write(&folder, "").expect("a file");
        let error = save_picture(&folder.join("two.png"), &pixels, 2, 2).expect_err("not written");
        assert!(crate::atomic_file::write(&folder.join("run.txt"), b"x").is_err());
        let ended = |written, write_error, log_error| {
            end_text(&Ended {
                end: End::Done,
                written,
                total: 6,
                folder: "F",
                write_error,
                log_error,
                may_arrive: false,
                view_turned: false,
            })
        };
        let none = ended(0, Some(error.as_str()), Some("denied"));
        for part in [
            "None of the",
            "could not be written: ",
            error.as_str(),
            "run.txt could not be written: denied",
        ] {
            assert!(none.contains(part), "{part} in {none}");
        }
        let some = ended(3, Some("full"), None);
        assert!(some.contains("others are missing") && some.contains("full"), "{some}");
        let all = ended(6, None, None);
        assert!(
            all.contains("All ") && !all.contains("missing") && !all.contains("could not"),
            "{all}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_picture_of_several_is_said_as_one() {
        let said = |language, written: usize| {
            aurora_i18n::tr_in!(
                language,
                "scenes-test-count",
                state = "some",
                written = written,
                total = 6usize,
                folder = "F"
            )
            .replace(['\u{2068}', '\u{2069}'], "")
        };
        assert!(said("en", 1).starts_with("1 of 6 pictures is in F;"), "{}", said("en", 1));
        assert!(said("en", 2).starts_with("2 of 6 pictures are in F;"), "{}", said("en", 2));
        assert!(said("fr", 1).starts_with("1 photo sur 6 est dans F"), "{}", said("fr", 1));
        assert!(said("fr", 2).starts_with("2 photos sur 6 sont dans F"), "{}", said("fr", 2));
    }

    #[test]
    fn a_run_gives_the_settings_back_and_holds_the_file_meanwhile() {
        let off = Settings {
            exposure: 0.7,
            max_particles: 123,
            ..Default::default()
        };
        let mut on = off.clone();
        crate::looks::set_reference(&mut on, true);
        // the user's tuning of the Reference
        on.exposure = 1.3;
        for mut s in [off, on] {
            s.save_blocked = false;
            let before = serde_json::to_value(&s).unwrap();
            let held = s.look_held.clone();
            let kept = Kept::take(&mut s);
            for shot in [false, true, false] {
                crate::looks::set_reference(&mut s, shot);
                assert!(s.save_blocked);
                s.camera.fov = 0.5;
            }
            kept.give_back(&mut s);
            assert!(!s.save_blocked);
            assert_eq!(s.look_held, held);
            assert_eq!(serde_json::to_value(&s).unwrap(), before);
        }
    }

    #[test]
    fn the_view_angle_given_back_is_the_users_whether_the_photo_mode_is_open() {
        const OWN: f32 = 1.0;
        const PHOTO: f32 = 0.6;
        const SCENE: f32 = 0.3;
        for (open_at_start, open_at_end) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut s = Settings::default();
            s.camera.fov = if open_at_start { PHOTO } else { OWN };
            s.photo_fov_before = open_at_start.then_some(OWN);
            let kept = Kept::take(&mut s);
            // a Scene was shown, and the photo mode opened or closed
            s.camera.fov = SCENE;
            s.photo_fov_before = open_at_end.then_some(SCENE);
            kept.give_back(&mut s);
            let shown = if open_at_start && open_at_end { PHOTO } else { OWN };
            assert_eq!(s.camera.fov, shown, "{open_at_start} {open_at_end}");
            assert_eq!(s.photo_fov_before, open_at_end.then_some(OWN), "{open_at_start} {open_at_end}");
        }
    }

    #[test]
    fn the_never_draw_list_and_the_surface_protection_stay_the_users() {
        let mut own = Settings {
            render_exceptions: vec![("someone".to_owned(), 1)],
            large_surface_protection: true,
            large_surface_prim_threshold: 33.0,
            ..Default::default()
        };
        for on_at_start in [false, true] {
            crate::looks::set_reference(&mut own, on_at_start);
            let mut s = own.clone();
            let protections = crate::looks::own_protections(&s);
            for shot in [false, true, false] {
                crate::looks::set_reference(&mut s, shot);
                crate::looks::keep_protections(&mut s, &protections);
                assert_eq!(s.render_exceptions, vec![("someone".to_owned(), 1)], "{on_at_start} {shot}");
                assert!(s.large_surface_protection, "{on_at_start} {shot}");
                assert_eq!(s.large_surface_prim_threshold, 33.0, "{on_at_start} {shot}");
            }
        }
    }

    /// What a logout, a lost connection or any Stop leaves: the user's look and
    /// their own sky, and both saved again. (That `back_to_login`, the menu's
    /// Log out and the restart notice make the Stop is not under test: an App
    /// starts the net, the updater and the sound.)
    #[test]
    fn a_stopped_run_leaves_the_users_own_to_be_saved() {
        let mut settings = Settings {
            exposure: 0.7,
            save_blocked: false,
            ..Default::default()
        };
        let before = serde_json::to_value(&settings).unwrap();
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        // as Start does, then as a shot does
        let environment = world.eep.own_environment();
        world.hold_environment_saves();
        let kept = Kept::take(&mut settings);
        crate::looks::set_reference(&mut settings, true);
        world.eep.set_time_of_day(1);
        assert_eq!(world.eep.parcel_form().1, 1);
        assert!(settings.save_blocked && world.eep.saves_held_for_run());

        let mut run = Run::new(vec![Item {
            file: "a".to_owned(),
            region: "Away".to_owned(),
        }]);
        assert_eq!(run.stop(), vec![Do::Finish(End::Stopped)]);
        let time_of_day = give_back(kept, &environment, &mut settings, &mut world);

        assert!(!settings.save_blocked && !world.eep.saves_held_for_run());
        assert_eq!(serde_json::to_value(&settings).unwrap(), before);
        assert_eq!((time_of_day, world.eep.parcel_form().1), (0, 0));
    }

    /// A teleport given up during a Stop (the user's, a restart notice's, a
    /// limit's) may still arrive: that is said until it has.
    #[test]
    fn a_teleport_given_up_is_said_to_maybe_arrive_until_it_has() {
        let end = |travels: &Travels| {
            end_text(&Ended {
                end: End::Stopped,
                written: 0,
                total: 3,
                folder: "F",
                write_error: None,
                log_error: None,
                may_arrive: travels.may_arrive,
                view_turned: false,
            })
        };
        let says = tr!("scenes-test-may-arrive");
        let mut travels = Travels::default();
        travels.given_up(true, "Away", "Home");
        assert!(!travels.abandoned && !end(&travels).contains(says));
        travels.given_up(false, "Away", "Home");
        assert!(travels.abandoned && end(&travels).contains(says));
        travels.seen("Home");
        assert!(travels.may_arrive, "still where it was");
        travels.seen("away");
        assert!(travels.arrived && !travels.abandoned && !end(&travels).contains(says));
        // a later teleport of the run's that arrives: the one given up cannot
        travels.given_up(false, "Away", "Home");
        travels.arrived();
        assert!(!travels.may_arrive && !travels.abandoned);
        // one to the region the avatar is in: being there says nothing
        let mut travels = Travels::default();
        travels.given_up(false, "Home", "home");
        travels.seen("Home");
        assert!(travels.may_arrive);
    }

    #[test]
    fn a_picture_no_run_waits_for_is_taken_back() {
        let taken = |mut asked_for: bool, awaited: bool| {
            let mut capture_scene = true;
            let mut captured = Some(1u8);
            take_back(&mut asked_for, awaited, &mut capture_scene, &mut captured);
            (asked_for, capture_scene, captured)
        };
        // Stop or a limit while the request waited, or after the picture came
        assert_eq!(taken(true, false), (false, false, None));
        // the run still waits for it
        assert_eq!(taken(true, true), (true, true, Some(1)));
        // another's request and picture are left alone
        assert_eq!(taken(false, false), (false, true, Some(1)));
    }

    #[test]
    fn run_txt_says_given_up_only_when_the_avatar_stays() {
        assert!(super::stop_line(true).ends_with("the teleport was given up"));
        assert!(super::stop_line(false).ends_with("the teleport may still arrive"));
    }

    #[test]
    fn the_stop_of_the_sign_stays_above_the_teleport_screen() {
        use egui::{Pos2, Rect, Shape, Vec2};
        let ctx = egui::Context::default();
        let p = crate::theme::Theme::default().palette();
        let label = aurora_i18n::tr!("scenes-test-stop");
        let frame = |events: Vec<egui::Event>| {
            let mut stopped = false;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 900.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    crate::ui::loading::teleport_overlay(
                        ui.ctx(),
                        &p,
                        None,
                        None,
                        "Teleport",
                        "Lagune",
                        "Scene",
                        Some(0.2),
                        1.0,
                        &crate::ui::loading::Place::default(),
                        true,
                    );
                    stopped = run_sign(ui.ctx(), &p, "Running".to_owned());
                },
            );
            output.textures_delta.clear();
            let at = output.shapes.iter().find_map(|clipped| match &clipped.shape {
                Shape::Text(text) if text.galley.text() == label => Some(text.visual_bounding_rect().center()),
                _ => None,
            });
            (stopped, at)
        };
        let click = |at: Pos2| {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            [
                vec![egui::Event::PointerMoved(at)],
                vec![button(true)],
                vec![button(false)],
                Vec::new(),
            ]
        };
        frame(Vec::new());
        let at = frame(Vec::new()).1.expect("the Stop button is painted");
        for events in click(Pos2::new(600.0, 700.0)) {
            assert!(!frame(events).0);
        }
        assert!(
            click(at).into_iter().any(|events| frame(events).0),
            "the teleport screen took the click"
        );
    }
}
