//! Scenes in the app (`crate::scenes`, K-Aurora#14): what a Scene takes from
//! the view when it is saved, how a saved one is restored, when either is
//! refused, and the window's actions.

use super::App;
use crate::keybinds::Input;
use crate::scenes::{
    self, AvatarLocation, CameraLocation, CameraSpecification, FORMAT, Invalid, LocalOnlyContent, Refused, Request, Scene,
};
use crate::settings::Settings;
use crate::theme::Palette;
use crate::ui::scenes::{Action, FileDone, Way};
use crate::world::World;
use aurora_i18n::tr;
use glam::Vec3;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// Why a Scene moves nothing. The user reads the notice, which names the sim
/// where that helps; the log gets the fixed word only, for logs are handed on
/// with bug reports.
#[derive(Debug, PartialEq)]
pub(super) struct Refusal {
    pub(super) notice: String,
    word: &'static str,
}

impl Refusal {
    fn new(word: &'static str, notice: impl Into<String>) -> Self {
        Self {
            notice: notice.into(),
            word,
        }
    }

    /// What the log gets.
    pub(super) fn logged(&self) -> &str {
        self.word
    }

    fn held() -> Self {
        Self::new("the camera is restricted", tr!("scenes-restore-held"))
    }

    fn headset() -> Self {
        Self::new("in the headset", tr!("scenes-restore-headset"))
    }

    fn hidden() -> Self {
        Self::new("the location is hidden", tr!("scenes-restore-hidden"))
    }

    fn grid_unknown() -> Self {
        Self::new("the grid is not known yet", tr!("scenes-refused-grid"))
    }

    /// `grid`: the one the file names, or the address its sim's name is.
    fn other_grid(grid: &str) -> Self {
        Self::new("another grid", tr!("scenes-restore-other-grid", grid = grid))
    }

    fn gone() -> Self {
        Self::new("the Scene is gone", tr!("scenes-gone"))
    }

    fn not_here(sim: &str) -> Self {
        Self::new("the Scene is elsewhere", tr!("scenes-restore-elsewhere", region = sim))
    }

    fn camera_unseen(sim: &str) -> Self {
        Self::new("the camera's sim is not in view", tr!("scenes-camera-region-unseen", region = sim))
    }

    /// RLVa keeps the avatar where it is.
    fn restricted() -> Self {
        Self::new("restricted by RLVa", tr!("rlva-blocked"))
    }

    /// Nothing moves yet, but the view still waits (`restore_ready`).
    fn waits(name: &str, sim: &str) -> Self {
        let notice = tr!("scenes-restore-waits", name = name, region = sim);
        Self::new("it still waits for the camera's sim", notice)
    }

    fn busy(sim: &str) -> Self {
        Self::new("another one is under way", tr!("scenes-teleport-busy", region = sim))
    }

    fn refused(sim: &str) -> Self {
        Self::new("the teleport was refused", tr!("scenes-teleport-refused", region = sim))
    }

    fn failed(name: &str, sim: &str) -> Self {
        let notice = tr!("scenes-teleport-failed", name = name, region = sim);
        Self::new("the teleport failed or was cancelled", notice)
    }

    fn elsewhere(name: &str, sim: &str) -> Self {
        let notice = tr!("scenes-teleport-elsewhere", name = name, region = sim);
        Self::new("the teleport did not end in its sim", notice)
    }
}

/// Why no Scene moves the camera now, whichever it is: RLVa holds the view,
/// or a headset has it. Its views have a rig of their own (`apply_vr_mode`),
/// and one that jumps or tilts by itself is bad for whoever wears it.
fn restore_refused(held: bool, headset: Option<crate::camera::VrView>) -> Option<Refusal> {
    if held {
        Some(Refusal::held())
    } else if headset.is_some() {
        Some(Refusal::headset())
    } else {
        None
    }
}

/// A view whose teleport has landed and that still waits, for the camera's sim.
/// One on its way, or whose sim's rating the user is asked about, stays.
fn give_up_landed(waiting: &mut Option<Journey>) {
    waiting.take_if(|journey| journey.landed.is_some());
}

/// A view that waits is given up, and the window says so, or the view would
/// seem to be lost. Another teleport gives up any (`landed_only` false);
/// Escape, "Reset camera" and walking only one whose teleport has landed
/// (`landed_only`). Moving the camera by hand gives up none: people look
/// around after landing.
pub(super) fn give_up_wait(waiting: &mut Option<Journey>, notice: &mut Option<String>, landed_only: bool) {
    if waiting.take_if(|journey| !landed_only || journey.landed.is_some()).is_some() {
        *notice = Some(tr!("scenes-view-called-off").to_string());
        log::info!("scenes: the waiting view is given up");
    }
}

/// [`give_up_wait`], and what is still to be said as a notice: with the window
/// closed nobody sees its line.
fn give_up_unseen(waiting: &mut Option<Journey>, notice: &mut Option<String>, landed_only: bool, window_open: bool) -> Option<String> {
    let waited = waiting.is_some();
    give_up_wait(waiting, notice, landed_only);
    let given_up = waited && waiting.is_none();
    (given_up && !window_open).then(|| tr!("scenes-view-called-off").to_string())
}

/// The view a new "Teleport" brings from now on. It replaces the one that
/// waited: what starting its teleport said of that one is no longer news.
fn start_wait(waiting: &mut Option<Journey>, notice: &mut Option<String>, scene: Scene) {
    *notice = None;
    *waiting = Some(Journey::new(scene));
}

/// Walking or turning: what takes the camera back to the avatar
/// (`MoveInput::resets_camera`), without looking up or down, which is moving
/// the camera by hand.
pub(super) fn walks(i: &crate::agent::MoveInput, crouch_latched: bool) -> bool {
    crate::agent::MoveInput { joystick_pitch: 0.0, ..*i }.resets_camera(crouch_latched)
}

/// Where the camera of a saved Scene goes, from where the avatar is. Err: why
/// it cannot be shown now.
fn view_point(world: &World, settings: &Settings, headset: Option<crate::camera::VrView>, scene: &Scene) -> Result<Vec3, Refusal> {
    if let Some(why) = restore_refused(world.rlva.camera_view_held(), headset) {
        return Err(why);
    }
    if whereabouts(world, settings, scene)? == Whereabouts::Away {
        return Err(Refusal::not_here(scene.place().sim));
    }
    camera_point(world, scene).ok_or_else(|| Refusal::camera_unseen(&scene.camera_specification.camera_location.sim))
}

/// What "Restore" does before the camera moves, for the Scene as found in the
/// list. The press is the newer wish: a view of another Scene whose teleport
/// has landed, and that still waits, is given up, or it would move the camera
/// later. Ok: the Scene, and where its camera goes.
fn restore_ready(
    world: &World,
    settings: &Settings,
    headset: Option<crate::camera::VrView>,
    waiting: &mut Option<Journey>,
    found: Result<Scene, Refusal>,
) -> Result<(Scene, Vec3), Refusal> {
    let scene = found?;
    waiting.take_if(|journey| journey.landed.is_some() && journey.scene != scene);
    match view_point(world, settings, headset, &scene) {
        Ok(eye) => {
            // it is shown: a landed wait for it would only show it once more
            give_up_landed(waiting);
            Ok((scene, eye))
        }
        // the very Scene that waits goes on waiting: "the camera stays where it
        // is" would be untrue once its region comes into view
        Err(why) => {
            let camera = &scene.camera_specification.camera_location.sim;
            let still = waiting.as_ref().is_some_and(|journey| journey.scene == scene);
            Err(if still && why == Refusal::camera_unseen(camera) {
                Refusal::waits(&scene.name, camera)
            } else {
                why
            })
        }
    }
}

/// What "Teleport" does before anything starts. The press is the newer wish: a
/// landed view that still waits is given up, whatever the answer; a teleport
/// under way keeps its view (one that does start gives up every earlier view,
/// `App::begin_teleport`). Ok: the Scene's sim, and where the landing is asked.
///
/// RLVa is asked here, as the place windows ask before they offer a teleport:
/// by name, a sim the map does not know passes the command's own rule and is
/// asked about again only once the avatar is off its seat
/// (`App::send_deferred_teleport`), where @unsit finds nobody sitting.
fn teleport_ready<'a>(
    world: &World,
    settings: &Settings,
    headset: Option<crate::camera::VrView>,
    waiting: &mut Option<Journey>,
    under_way: bool,
    scene: &'a Scene,
) -> Result<(&'a str, Vec3), Refusal> {
    if !under_way {
        give_up_landed(waiting);
    }
    if let Some(why) = restore_refused(world.rlva.camera_view_held(), headset) {
        return Err(why);
    }
    whereabouts(world, settings, scene)?;
    let scenes::Place { sim, at: [x, y, z] } = scene.place();
    // the one under way goes on, with the view that waits for it
    if under_way {
        return Err(Refusal::busy(sim));
    }
    let landing = Vec3::new(x as f32, y as f32, z as f32);
    let asked = aurora_net::NetCommand::TeleportToRegion {
        request: uuid::Uuid::nil(),
        name: sim.to_owned(),
        position: landing,
        look_at: Vec3::X,
    };
    // @tploc and @unsit hold the avatar; @sittp and @tplocal keep it from a
    // near place
    if !world.rlva_can_teleport_location() || !world.rlva_allows_command(&asked, uuid::Uuid::nil()) {
        return Err(Refusal::restricted());
    }
    Ok((sim, landing))
}

/// The grid the avatar is on, as a Scene records it; None until it is known.
fn grid_here(world: &World, settings: &Settings) -> Option<String> {
    let grid = world.grid_of(world.main_region?);
    scenes::grid_id(&settings.grid, &settings.custom_login_uri, grid.as_deref())
}

/// Where a Scene's place (`Scene::place`) is, seen from where the avatar is.
#[derive(Debug, PartialEq)]
enum Whereabouts {
    /// The avatar is in it.
    Here,
    /// Another one of this grid, a neighbour too.
    Away,
}

/// Err: why the Scene cannot be shown from here at all.
fn whereabouts(world: &World, settings: &Settings, scene: &Scene) -> Result<Whereabouts, Refusal> {
    // before anything that would name the region
    if world.rlva.has("showloc") {
        return Err(Refusal::hidden());
    }
    let Some(grid) = grid_here(world, settings) else {
        return Err(Refusal::grid_unknown());
    };
    let recorded = scene.camera_specification.camera_location.grid.as_str();
    if grid != recorded {
        return Err(Refusal::other_grid(recorded));
    }
    let sim = scene.place().sim;
    // as in KStorm, only the avatar's own region counts: a region left by a
    // teleport stays connected for a while, a near one like a neighbour
    if world.region_name().to_lowercase() == sim.to_lowercase() {
        return Ok(Whereabouts::Here);
    }
    // the name comes from a file and is where a teleport would go: an
    // address there (hop://…, host:port:Region) leads to another grid,
    // whatever grid the file names
    let address = sim.contains("://") || crate::grids::link_grid(sim).is_some();
    if address {
        return Err(Refusal::other_grid(sim));
    }
    Ok(Whereabouts::Away)
}

/// The camera's point in render space, the avatar being in the Scene's
/// place. The camera may have been over another region: an older file does
/// not tell where that one lies, and it counts only while it is connected.
fn camera_point(world: &World, scene: &Scene) -> Option<Vec3> {
    let at = &scene.camera_specification.camera_location;
    let corner = match scene.camera_sim_offset() {
        Some([x, y]) => Vec3::new(x as f32, y as f32, 0.0),
        None => {
            let (sim, grid) = (at.sim.to_lowercase(), world.grid_of(world.main_region?));
            world
                .regions
                .values()
                .filter(|r| r.name.to_lowercase() == sim && world.grid_of(r.handle) == grid)
                .find_map(|r| world.region_offset(r.handle))
                .filter(|corner| corner.abs().max_element() <= scenes::SIM_OFFSET_LIMIT as f32)?
        }
    };
    Some(corner + Vec3::new(at.x as f32, at.y as f32, at.z as f32))
}

/// After landing, how long the region's name and grid may take to be known,
/// and the camera's region to be connected for a Scene that needs it.
const ARRIVAL_WAIT: Duration = Duration::from_secs(15);

/// How long the question about a region's rating may stay unanswered.
const ANSWER_WAIT: Duration = Duration::from_secs(120);

/// A Scene whose sim is being teleported to: its view waits for the landing.
/// The approach is that of KStorm's Camera Positioning: only this teleport
/// brings the view, and one that fails, is cancelled or ends elsewhere moves
/// no camera.
pub(super) struct Journey {
    scene: Scene,
    /// When its teleport was asked for.
    begun: Instant,
    landed: Option<Instant>,
    /// Refused for the region's rating: since when the user is asked whether
    /// to go on.
    asked: Option<Instant>,
}

/// What a frame knows of the teleport.
struct Travel {
    under_way: bool,
    /// Refused, failed or cancelled.
    failed: bool,
    /// It was refused for the region's rating, and may start again.
    undecided: bool,
    /// The avatar has arrived somewhere since this teleport was asked for.
    arrived: bool,
    /// The region the avatar is in has told its name and its grid, and the
    /// camera's point is known if it is the Scene's.
    known: bool,
}

#[derive(Debug, PartialEq)]
enum Next {
    Wait,
    /// Landed: the view is restored, if this is the Scene's sim.
    Show,
    GiveUp,
}

impl Journey {
    fn new(scene: Scene) -> Self {
        Self {
            scene,
            begun: Instant::now(),
            landed: None,
            asked: None,
        }
    }

    /// The refused teleport starts again. None: it was not this one's.
    pub(super) fn restarted(self) -> Option<Self> {
        self.asked.map(|_| Self::new(self.scene))
    }

    fn next(&mut self, seen: &Travel, now: Instant) -> Next {
        // (a cancel is told as a failure, and a teleport that ends in spite
        // of it finds no journey any more)
        if seen.failed {
            if !seen.undecided {
                return Next::GiveUp;
            }
            let asked = *self.asked.get_or_insert(now);
            let over = now.saturating_duration_since(asked) >= ANSWER_WAIT;
            return if over { Next::GiveUp } else { Next::Wait };
        }
        if seen.under_way {
            self.landed = None;
            return Next::Wait;
        }
        // ended without a failure and without a landing: the server kept
        // the old preference for the rating (reportPreferredMaturityError)
        if !seen.arrived {
            return Next::GiveUp;
        }
        let landed = *self.landed.get_or_insert(now);
        if seen.known || now.saturating_duration_since(landed) >= ARRIVAL_WAIT {
            Next::Show
        } else {
            Next::Wait
        }
    }
}

/// The view is the avatar's own. A flight begun in mouselook with the game
/// controller keeps that mode beneath it, but has a view of its own.
fn through_the_eyes(camera: &crate::camera::Camera) -> bool {
    camera.mouselook() && camera.flycam.is_none()
}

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
        let (world, settings) = (&self.world, &self.settings);
        let own = self.own_draw_distance();
        let way = |scene: &Scene| match whereabouts(world, settings, scene) {
            Ok(Whereabouts::Here) => Way::Restore,
            Ok(Whereabouts::Away) => Way::Teleport,
            Err(why) => Way::Closed(why.notice),
        };
        let hidden = |sim: &str| world.rlva_hides_region(sim);
        let entries = self.scene_store.entries();
        let action = self.scenes_ui.show(ctx, p, &mut open, entries, own, &hidden, &way);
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
            Action::Save { .. } | Action::Restore { .. } | Action::Teleport { .. } | Action::Export { .. } | Action::Import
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
                    self.scene_refused("not restored", why);
                }
                return;
            }
            Action::Teleport { file } => {
                if let Err(why) = self.travel_to_scene(&file) {
                    self.scene_refused("no teleport", why);
                }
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

    /// Escape, a camera reset the user asks for, or walking: the newer wish. A
    /// Scene's view that landed and still waits, for its camera's sim, would
    /// undo it later.
    pub(super) fn leave_waiting_view(&mut self) {
        self.give_up_view(true);
    }

    /// The waiting view is given up (`give_up_wait`), and said where it is seen.
    pub(super) fn give_up_view(&mut self, landed_only: bool) {
        let window_open = self.panels.scenes && self.in_world();
        let unseen = give_up_unseen(&mut self.scene_journey, &mut self.scenes_ui.refusal, landed_only, window_open);
        if let Some(text) = unseen {
            self.scene_message(text);
        }
    }

    /// The camera goes to a saved Scene, with its lens, as if moved there by
    /// hand; the draw distance stays the user's (the window names one that
    /// differs). Only in the region the avatar is in: the others go by
    /// `travel_to_scene`.
    fn restore_scene(&mut self, file: &str) -> Result<(), Refusal> {
        let found = self.scene_saved(file);
        let (scene, eye) = restore_ready(&self.world, &self.settings, self.vr_mode, &mut self.scene_journey, found)?;
        self.move_to_scene(&scene, eye);
        // (no file name in the log: it is made from the Scene's, often a place)
        log::info!("scenes: restored");
        Ok(())
    }

    fn scene_saved(&self, file: &str) -> Result<Scene, Refusal> {
        self.scene_store
            .entries()
            .iter()
            .find(|e| e.file == file)
            .map(|e| e.scene.clone())
            .ok_or_else(Refusal::gone)
    }

    /// Why a Scene moved nothing: in the window, as a notice and, by its word,
    /// in the log.
    fn scene_refused(&mut self, what: &str, why: Refusal) {
        log::info!("scenes: {what}: {}", why.logged());
        self.scenes_ui.refusal = Some(why.notice.clone());
        self.scene_message(why.notice);
    }

    /// Teleport to the sim of a saved Scene; its view follows after the
    /// landing.
    fn travel_to_scene(&mut self, file: &str) -> Result<(), Refusal> {
        let scene = self.scene_saved(file)?;
        self.scene_teleport(&scene)?;
        // (after it: starting a teleport gives up the view of the last one)
        start_wait(&mut self.scene_journey, &mut self.scenes_ui.refusal, scene);
        log::info!("scenes: teleport asked");
        Ok(())
    }

    /// Teleport to a Scene's place: where the avatar stood, else the camera's
    /// point. Where the landing was asked; Err: why nothing started.
    pub(super) fn scene_teleport(&mut self, scene: &Scene) -> Result<Vec3, Refusal> {
        // (a change in Preferences first, as `user_teleport_allowed` does)
        self.rlva_sync_settings();
        let under_way = self.world.teleporting || self.demo_tp_start.is_some();
        let (sim, landing) = teleport_ready(&self.world, &self.settings, self.vr_mode, &mut self.scene_journey, under_way, scene)?;
        let asking = self.suitcase_ask.is_some();
        if self.teleport_to_location(sim.to_owned(), landing) {
            return Ok(landing);
        }
        // no question stays behind for a teleport that brings no view
        if !asking {
            self.suitcase_ask = None;
        }
        Err(Refusal::refused(sim))
    }

    /// Every frame, with the interface hidden too: the view of a Scene
    /// teleported to, once landed.
    pub(super) fn scene_journey_step(&mut self) {
        let Some(mut journey) = self.scene_journey.take() else {
            return;
        };
        let here = whereabouts(&self.world, &self.settings, &journey.scene);
        let lacks_camera = here == Ok(Whereabouts::Here) && camera_point(&self.world, &journey.scene).is_none();
        let seen = Travel {
            under_way: self.world.teleporting || self.demo_tp_start.is_some(),
            failed: self.world.tp_failed,
            undecided: self.world.teleport_undecided(),
            arrived: self.move_complete_at.is_some_and(|at| at >= journey.begun),
            known: !self.world.region_name().is_empty() && grid_here(&self.world, &self.settings).is_some() && !lacks_camera,
        };
        let next = journey.next(&seen, Instant::now());
        if next == Next::Wait {
            self.scene_journey = Some(journey);
            return;
        }
        let scene = journey.scene;
        let name = scene.name.as_str();
        // (the location may have been hidden meanwhile)
        let sim = if self.world.rlva.has("showloc") {
            tr!("rlva-hidden-region")
        } else {
            scene.place().sim
        };
        let shown = if next == Next::GiveUp {
            Err(Refusal::failed(name, sim))
        } else if here == Ok(Whereabouts::Away) {
            Err(Refusal::elsewhere(name, sim))
        } else {
            self.show_scene(&scene)
        };
        match shown {
            Ok(()) => {
                log::info!("scenes: restored after the teleport");
                // such as that of a second teleport pressed on the way
                self.scenes_ui.refusal = None;
            }
            Err(why) => self.scene_refused("not restored after the teleport", why),
        }
    }

    /// The view of `restore_scene`.
    fn show_scene(&mut self, scene: &Scene) -> Result<(), Refusal> {
        let eye = view_point(&self.world, &self.settings, self.vr_mode, scene)?;
        self.move_to_scene(scene, eye);
        Ok(())
    }

    /// The camera and its lens as `scene` has them, at `eye` (`view_point`).
    fn move_to_scene(&mut self, scene: &Scene, eye: Vec3) {
        let spec = &scene.camera_specification;
        let o = spec.camera_orientation;
        let aspect = self.view_aspect();
        let limits = self.world.rlva.camera_fov_limits(aspect);
        self.world.rlva.user_chose_camera_view();
        self.world.rlva.user_chose_fov();
        self.settings.camera.fov = crate::camera::zoom_lens((spec.camera_field_of_view as f32).to_radians(), Some(1.0), aspect, limits);
        let mouselook = self.camera.mouselook();
        self.camera.go_to_view(
            eye,
            scenes::forward(o),
            (o.roll as f32).to_radians(),
            &mut self.world.agent,
            &self.settings.camera,
        );
        self.director.keep_lens(&mut self.settings);
        self.band_forget = true;
        if mouselook {
            self.set_mouselook_grab(false);
        }
        self.preview_at_rest();
        if !self.demo {
            self.settings.save();
        }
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
            log::warn!("scenes: a Scene cannot be written as a file: {why:?}");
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
                    .map(|path| crate::atomic_file::write_as(&path, &bytes, scenes::LOG_NAME)),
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

    fn scenes_replies(&mut self) {
        while let Some(reply) = self.scene_store.poll() {
            match (reply.request, reply.refused) {
                (Request::Save { scene, .. }, None) => {
                    self.scenes_ui.name.clear();
                    self.scene_message(tr!("scenes-saved", name = scene.name.as_str()));
                }
                (Request::Save { scene, .. }, Some(Refused::NameTaken(_))) => self.scenes_ui.replace = Some(scene),
                (Request::Add { scene }, None) => self.scene_message(tr!("scenes-imported", name = scene.name.as_str())),
                (request, Some(why)) => {
                    log::warn!("scenes: {}", why.logged());
                    // no list to show: opening the window reads it again
                    if matches!(request, Request::Load) {
                        self.panels.scenes = false;
                    }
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

    /// The user's own draw distance, not one that stepping or Autotune has
    /// lowered for the moment.
    fn own_draw_distance(&self) -> f32 {
        match (self.settings.draw_stepping, &self.settings.autotune_hold) {
            (Some(stepping), _) => stepping.user,
            (None, Some(hold)) => hold.user(&self.settings).draw_distance,
            (None, None) => self.settings.draw_distance,
        }
    }

    /// The view as a Scene. Err: the notice that says why it cannot be saved.
    fn capture_scene(&self, name: String, with_avatar: bool, (width, height): (u32, u32)) -> Result<Scene, String> {
        if through_the_eyes(&self.camera) {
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
            let (sim, at, avatars) = self
                .scene_region_at(self.world.agent.position)
                .ok_or_else(|| tr!("scenes-refused-no-region").to_owned())?;
            if self.world.rlva_hides_region(&sim) {
                return Err(tr!("scenes-refused-hidden").to_owned());
            }
            // both are connected now, and need not be when it is restored
            let corner = |h| self.world.region_offset(h);
            let apart = avatars != handle && self.world.grid_of(avatars) == self.world.grid_of(handle);
            let camera_sim_offset = corner(handle)
                .zip(corner(avatars))
                .filter(|_| apart)
                .map(|(camera, avatar)| [f64::from(camera.x - avatar.x), f64::from(camera.y - avatar.y)]);
            Some(AvatarLocation {
                sim,
                x: at.x.into(),
                y: at.y.into(),
                z: at.z.into(),
                camera_sim_offset,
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
                frustum_draw_distance: f64::from(self.own_draw_distance()),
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
        let run = std::env::var("AURORA_DEMO_SCENES").unwrap_or_default();
        if !["1", "restore", "files"].contains(&run.as_str()) {
            return;
        }
        // the lens, the draw distance and the photo window of these runs are
        // for them alone, however they end
        self.settings.save_blocked = true;
        match run.as_str() {
            "restore" => return self.scenes_restore_demo(size),
            "files" => return self.scenes_files_demo(size),
            _ => {}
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
            // a refusal with the interface in view: its notice unrolls
            970 => self.scenes_action(
                Action::Restore {
                    file: "gone.json".to_owned(),
                },
                size,
            ),
            1000 => {
                log::info!("demo scenes: quitting");
                self.confirm_exit(crate::ui::exit::Action::Quit);
            }
            _ => {}
        }
    }

    /// AURORA_DEMO_SCENES=restore, a launch after =1: "Demo view" is read
    /// from its file and restored under another draw distance setting and
    /// from the front of the avatar; then the camera is turned about it, goes
    /// back by Escape and by walking, and is moved there from mouselook and in
    /// the photo mode, on the free camera and off it; last before and while the
    /// Director is open.
    fn scenes_restore_demo(&mut self, size: (u32, u32)) {
        // a setting that differs from the Scene's
        const OWN: f32 = 200.0;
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
        let key = |app: &mut App, code: winit::keyboard::KeyCode, down: bool| app.on_input(Input::key(code), down);
        use winit::keyboard::KeyCode::{ArrowUp, Escape};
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
                self.settings.draw_distance = OWN;
                // (the full-screen viewfinder hides every window)
                self.settings.photo_window = crate::settings::PhotoWindowStyle::Panel;
                // so that restoring moves and turns the camera, not only
                // its lens
                self.switch_camera_view(crate::camera::CameraPreset::Front);
            }
            760 => {
                self.log_demo_view("before", size);
                restore(self);
            }
            // (the camera glides there: up to a second)
            880 => self.log_demo_view("restored", size),
            900..920 => self.camera.orbit_drag(6.0, 0.0, 1.0, &mut self.world.agent),
            1000 => {
                self.log_demo_view("turned by hand", size);
                key(self, Escape, true);
                key(self, Escape, false);
            }
            1120 => {
                self.log_demo_view("after Escape", size);
                restore(self);
            }
            1240 => {
                self.log_demo_view("restored again", size);
                key(self, ArrowUp, true);
            }
            1260 => key(self, ArrowUp, false),
            1380 => {
                self.log_demo_view("after walking", size);
                self.toggle_mouselook();
            }
            1420 => {
                self.log_demo_view("in mouselook", size);
                restore(self);
            }
            1540 => {
                self.log_demo_view("restored from mouselook", size);
                self.reset_camera_view();
                self.panels.snapshot = true;
                self.snapshots.ui.free.on = true;
            }
            // so that restoring moves the free camera
            1600 => {
                if let Some(free) = self.camera.free_mut() {
                    free.position += Vec3::new(3.0, 6.0, 4.0);
                    free.yaw += 1.5;
                }
            }
            1660 => {
                self.log_demo_view("photo mode, free", size);
                restore(self);
            }
            1780 => {
                self.log_demo_view("restored in photo mode", size);
                key(self, ArrowUp, true);
            }
            1800 => key(self, ArrowUp, false),
            1840 => {
                self.log_demo_view("free camera flown on", size);
                self.snapshots.ui.free.on = false;
            }
            1960 => {
                self.log_demo_view("free camera ended", size);
                restore(self);
            }
            2080 => {
                self.log_demo_view("restored in photo mode, not free", size);
                self.panels.snapshot = false;
            }
            2110 => key(self, Escape, true),
            2111 => key(self, Escape, false),
            2220 => {
                self.log_demo_view("photo mode closed, after Escape", size);
                restore(self);
            }
            // the Director over the tilted Scene, and Escape under it
            2340 => {
                self.log_demo_view("restored for the Director", size);
                self.panels.director = true;
            }
            2360 => key(self, Escape, true),
            2361 => key(self, Escape, false),
            2460 => {
                self.log_demo_view("Director open, after Escape", size);
                self.panels.director = false;
            }
            2480 => {
                self.log_demo_view("Director closed after Escape", size);
                self.settings.camera.fov = 1.0;
            }
            // the Director first, then the Scene
            2490 => self.panels.director = true,
            2510 => restore(self),
            2630 => {
                self.log_demo_view("restored under the Director", size);
                self.panels.director = false;
            }
            2650 => self.log_demo_view("Director closed after Restore", size),
            2660 => {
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
                // another one than the file's, which must not come with it
                self.settings.draw_distance = 200.0;
                self.switch_camera_view(crate::camera::CameraPreset::Front);
            }
            1040 => match file_of(self, KEPT) {
                Some(file) => self.scenes_action(Action::Restore { file }, size),
                None => log::warn!("demo scenes: {KEPT} did not come back"),
            },
            1160 => self.log_demo_view("restored from the file", size),
            1200 => {
                // the demo's folder as the =1 launch left it
                if let Some(file) = file_of(self, TAKEN) {
                    self.scenes_action(Action::Delete { file }, size);
                }
                let _ = std::fs::remove_file(&path);
            }
            1250 => {
                log::info!("demo scenes: quitting");
                self.confirm_exit(crate::ui::exit::Action::Quit);
            }
            _ => {}
        }
    }

    /// AURORA_DEMO_SCENES=teleport, a launch after =1: the demo's region gets
    /// another name, and the Scene's name goes to the region beside it, as if
    /// just left by a teleport. So "Demo view" is a
    /// teleport away. The question is shown; a teleport is cancelled, one
    /// arrives with the interface hidden (the offline one lands in the same
    /// region, which gets its name back meanwhile), and one ends in a region
    /// of another name. Called with the update, not the interface.
    pub(super) fn scenes_teleport_demo(&mut self, size: (u32, u32)) {
        const ELSEWHERE: &str = "Demo Elsewhere";
        if self.demo && std::env::var("AURORA_DEMO_SCENES").as_deref() == Ok("neighbour") {
            return self.scenes_neighbour_demo(size);
        }
        if !self.demo || std::env::var("AURORA_DEMO_SCENES").as_deref() != Ok("teleport") {
            return;
        }
        // as in `scenes_demo`
        self.settings.save_blocked = true;
        let found = self.scene_store.entries().iter().find(|e| e.scene.name == "Demo view");
        let Some((file, sim)) = found.map(|e| (e.file.clone(), e.scene.place().sim.to_owned())) else {
            match self.frame_count {
                600 => self.panels.scenes = true,
                700 => {
                    log::warn!("demo scenes: Demo view is missing");
                    self.confirm_exit(crate::ui::exit::Action::Quit);
                }
                _ => {}
            }
            return;
        };
        let name_region = |app: &mut App, name: &str| {
            if let Some(region) = app.world.main_region.and_then(|h| app.world.regions.get_mut(&h)) {
                region.name = name.to_owned();
            }
        };
        let travelled = self.demo_tp_start.map_or(Duration::ZERO, |since| since.elapsed());
        let on_the_way = travelled > Duration::from_secs(1);
        let go = Action::Teleport { file: file.clone() };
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
            640 => {
                if let Some(info) = self.world.main().and_then(|r| r.info.clone()) {
                    let mut left = (*info).clone();
                    let (x, y) = aurora_net::handle_to_origin(left.handle);
                    left.handle = aurora_net::origin_to_handle(x + 256, y);
                    left.name = sim;
                    self.world.apply(aurora_net::NetEvent::RegionHandshake(std::sync::Arc::new(left)));
                }
                name_region(self, ELSEWHERE);
                self.settings.draw_distance = 200.0;
                self.switch_camera_view(crate::camera::CameraPreset::Front);
            }
            720 => self.scenes_ui.travelling = Some(file),
            760 => {
                self.log_demo_view("before the teleports", size);
                let named = self.world.regions.values().filter(|r| r.name == sim).count();
                log::info!("demo scenes: regions of the Scene's name still listed: {named}");
                // refused: the avatar is not in that region
                self.scenes_action(Action::Restore { file }, size);
            }
            780 => {
                self.log_demo_view("Restore from elsewhere", size);
                self.scenes_ui.travelling = None;
                self.scenes_action(go, size);
            }
            781..1080 if on_the_way => self.cancel_teleport(),
            1100 => {
                self.log_demo_view("teleport cancelled", size);
                self.scenes_action(go, size);
                self.toggle_ui_feature();
            }
            // refused: the one of 1100 is under way, and still brings its view
            1105 => self.scenes_action(go, size),
            1101..1600 if on_the_way => name_region(self, &sim),
            1600 => {
                self.log_demo_view("teleport arrived, interface hidden", size);
                self.toggle_ui_feature();
            }
            1650 => {
                name_region(self, ELSEWHERE);
                self.switch_camera_view(crate::camera::CameraPreset::Front);
            }
            1700 => self.scenes_action(go, size),
            2200 => self.log_demo_view("teleport ended elsewhere", size),
            2210 => {
                log::info!("demo scenes: quitting");
                self.confirm_exit(crate::ui::exit::Action::Quit);
            }
            _ => {}
        }
    }

    /// AURORA_DEMO_SCENES=neighbour: a region appears east of the demo's, the
    /// camera looks back from over it, and that view is saved with the
    /// avatar's place. It is restored where the avatar stands; again once the
    /// neighbour is gone from the list; and after a teleport from "Demo
    /// Elsewhere" (the offline one lands in the same region, which gets its
    /// name back meanwhile), the neighbour still gone. Then the window closes,
    /// so that the avatar is seen in the view.
    fn scenes_neighbour_demo(&mut self, size: (u32, u32)) {
        const NAME: &str = "Over the neighbour";
        const NEIGHBOUR: &str = "Demo Neighbour";
        // as in `scenes_demo`
        self.settings.save_blocked = true;
        let found = self.scene_store.entries().iter().find(|e| e.scene.name == NAME);
        let (file, home) = found.map_or_else(Default::default, |e| (e.file.clone(), e.scene.place().sim.to_owned()));
        let name_region = |app: &mut App, name: &str| {
            if let Some(region) = app.world.main_region.and_then(|h| app.world.regions.get_mut(&h)) {
                region.name = name.to_owned();
            }
        };
        let front = |app: &mut App, when: &str| {
            app.log_demo_view(when, size);
            app.switch_camera_view(crate::camera::CameraPreset::Front);
        };
        let on_the_way = self.demo_tp_start.is_some_and(|since| since.elapsed() > Duration::from_secs(1));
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
                if let Some(info) = self.world.main().and_then(|r| r.info.clone()) {
                    let mut beside = (*info).clone();
                    let (x, y) = aurora_net::handle_to_origin(beside.handle);
                    beside.handle = aurora_net::origin_to_handle(x + 256, y);
                    beside.name = NEIGHBOUR.to_owned();
                    self.world.apply(aurora_net::NetEvent::RegionHandshake(std::sync::Arc::new(beside)));
                }
            }
            640 => {
                self.settings.camera.fov = 0.2;
                let avatar = self.world.agent.position;
                let eye = Vec3::new(264.0, avatar.y, avatar.z + 20.0);
                let forward = (avatar + Vec3::Z - eye).normalize();
                let tilt = 10f32.to_radians();
                self.camera
                    .go_to_view(eye, forward, tilt, &mut self.world.agent, &self.settings.camera);
            }
            700 => {
                self.log_demo_view("over the neighbour", size);
                self.scenes_ui.with_avatar = true;
                self.scenes_action(Action::Save { name: NAME.to_owned() }, size);
            }
            740 => {
                self.log_demo_scenes("over the neighbour");
                front(self, "saved");
            }
            800 => {
                self.log_demo_view("before", size);
                self.scenes_action(Action::Restore { file }, size);
            }
            880 => {
                front(self, "restored where the avatar stood");
                self.world.regions.retain(|_, r| r.name != NEIGHBOUR);
            }
            960 => {
                let listed = self.world.regions.values().filter(|r| r.name == NEIGHBOUR).count();
                log::info!("demo scenes: the neighbour is listed {listed} times");
                self.scenes_action(Action::Restore { file }, size);
            }
            1040 => {
                front(self, "restored without the neighbour");
                name_region(self, "Demo Elsewhere");
                self.scenes_ui.travelling = Some(file);
            }
            1130 => {
                self.log_demo_view("before the teleport", size);
                self.scenes_ui.travelling = None;
                self.scenes_action(Action::Teleport { file }, size);
                log::info!("demo scenes: landing asked at {:?}", self.demo_tp_dest);
            }
            1131..1500 if on_the_way => name_region(self, &home),
            1500 => {
                self.log_demo_view("teleport arrived without the neighbour", size);
                log::info!("demo scenes: the avatar landed at {:?}", self.world.agent.position);
            }
            // away for the last still: it lies over the middle of the view
            1505 => self.panels.scenes = false,
            1560 => {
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
            "demo scenes: {when}: eye {eye:?} yaw {:.3} pitch {:.3} roll {:.3} fov {:.3} window {size:?} drawn {} setting {} mouselook {} free {} on avatar {}",
            o.yaw,
            o.pitch,
            o.roll,
            self.camera.fov_y.to_degrees(),
            self.scene.draw_distance,
            self.settings.draw_distance,
            self.camera.mouselook(),
            self.camera.free().is_some(),
            self.camera.focus_on_avatar()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Camera, CameraSettings, VrView};
    use crate::settings::GridChoice;
    use aurora_net::{NetEvent, RegionHandle, RegionInfo, origin_to_handle};
    use std::sync::Arc;

    fn arrive(world: &mut World, name: &str, handle: RegionHandle) {
        let known: Option<Arc<RegionInfo>> = crate::demo::events().into_iter().find_map(|e| match e {
            NetEvent::RegionHandshake(info) => Some(info),
            _ => None,
        });
        let mut info = (*known.expect("the demo's region")).clone();
        info.handle = handle;
        info.name = name.to_owned();
        world.apply(NetEvent::RegionHandshake(Arc::new(info)));
    }

    /// In "Example Region", where the test's Scene is.
    fn at_home() -> (World, Settings, RegionHandle) {
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        let home = origin_to_handle(256_000, 256_000);
        world.apply(NetEvent::MainRegionChanged { handle: home });
        arrive(&mut world, "Example Region", home);
        (world, Settings::default(), home)
    }

    /// The way to a Scene saved at `at`, without the avatar's place.
    fn way_to(world: &World, settings: &Settings, at: &CameraLocation) -> Result<Whereabouts, String> {
        let mut scene = scenes::tests::scene("One");
        scene.camera_specification.camera_location = at.clone();
        whereabouts(world, settings, &scene).map_err(|why| why.notice)
    }

    fn example() -> CameraLocation {
        scenes::tests::scene("One").camera_specification.camera_location
    }

    #[test]
    fn a_region_left_by_a_teleport_is_not_around_the_avatar() {
        let (mut world, settings, home) = at_home();
        let at = example();
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Here));
        let far = origin_to_handle(300_032, 256_000);
        world.apply(NetEvent::TeleportStarted { flags: 0 });
        world.apply(NetEvent::TeleportFinished {
            handle: far,
            flying: false,
        });
        world.apply(NetEvent::MainRegionChanged { handle: far });
        arrive(&mut world, "Far Region", far);
        assert!(world.regions.contains_key(&home), "its simulator has not closed it yet");
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Away));
        // some time later it has: the same answer
        world.apply(NetEvent::RegionRemoved { handle: home });
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Away));
        // and home again, the other region still in the list
        world.apply(NetEvent::TeleportStarted { flags: 0 });
        world.apply(NetEvent::TeleportFinished {
            handle: home,
            flying: false,
        });
        world.apply(NetEvent::MainRegionChanged { handle: home });
        arrive(&mut world, "Example Region", home);
        assert!(world.regions.contains_key(&far), "nor has the other's");
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Here));
        let mut there = example();
        there.sim = "Far Region".to_owned();
        assert_eq!(way_to(&world, &settings, &there), Ok(Whereabouts::Away));
    }

    #[test]
    fn a_view_waits_for_its_own_landing_only() {
        let now = Instant::now();
        let travel = |under_way, failed, known| Travel {
            under_way,
            failed,
            undecided: false,
            arrived: !under_way,
            known,
        };
        let journey = || Journey::new(scenes::tests::scene("One"));
        // landed, its region known
        let mut j = journey();
        assert_eq!(j.next(&travel(true, false, true), now), Next::Wait);
        assert_eq!(j.next(&travel(false, false, true), now), Next::Show);
        // failed, refused or cancelled
        assert_eq!(journey().next(&travel(false, true, true), now), Next::GiveUp);
        assert_eq!(journey().next(&travel(true, true, true), now), Next::GiveUp);
        // the region has not said yet who it is; the wait has an end, and
        // begins again when the avatar is moved on
        let mut j = journey();
        assert_eq!(j.next(&travel(false, false, false), now), Next::Wait);
        let later = now + ARRIVAL_WAIT - Duration::from_millis(1);
        assert_eq!(j.next(&travel(false, false, false), later), Next::Wait);
        assert_eq!(j.next(&travel(true, false, false), later), Next::Wait);
        let again = later + Duration::from_secs(1);
        assert_eq!(j.next(&travel(false, false, false), again), Next::Wait);
        assert_eq!(j.next(&travel(false, false, false), again + ARRIVAL_WAIT), Next::Show);
    }

    #[test]
    fn a_view_waits_while_the_user_is_asked_about_the_regions_rating() {
        let now = Instant::now();
        let travel = |under_way, failed, undecided| Travel {
            under_way,
            failed,
            undecided,
            arrived: !under_way && !failed,
            known: true,
        };
        let refused = || {
            let mut j = Journey::new(scenes::tests::scene("One"));
            assert_eq!(j.next(&travel(false, true, true), now), Next::Wait);
            j
        };
        // "Change and continue": the same teleport again, then the view
        let mut j = refused().restarted().expect("goes on");
        assert_eq!(j.next(&travel(true, false, false), now), Next::Wait);
        assert_eq!(j.next(&travel(false, false, false), now), Next::Show);
        // the server keeps the old rating: that teleport ends with no landing
        let mut j = refused().restarted().expect("goes on");
        assert_eq!(j.next(&travel(true, false, false), now), Next::Wait);
        let nowhere = Travel {
            arrived: false,
            ..travel(false, false, false)
        };
        assert_eq!(j.next(&nowhere, now), Next::GiveUp);
        // no answer
        let mut j = refused();
        let long = now + ANSWER_WAIT;
        assert_eq!(j.next(&travel(false, true, true), long - Duration::from_millis(1)), Next::Wait);
        assert_eq!(j.next(&travel(false, true, true), long), Next::GiveUp);
        // "Cancel"
        assert_eq!(refused().next(&travel(false, true, false), now), Next::GiveUp);
        // another teleport's restart does not take this view along
        let mut other = Journey::new(scenes::tests::scene("One"));
        assert_eq!(other.next(&travel(true, false, false), now), Next::Wait);
        assert!(other.restarted().is_none());
    }

    #[test]
    fn a_region_named_by_an_address_is_not_gone_to() {
        let (mut world, mut settings, home) = at_home();
        settings.grid = GridChoice::Custom;
        settings.custom_login_uri = "http://one.example:8002/".to_owned();
        world.home_grid = Some("one.example:8002".to_owned());
        world.regions.get_mut(&home).expect("home").lsl_syntax_id = Some(uuid::Uuid::from_u128(1));
        let mut at = example();
        at.grid = "opensim:one.example:8002".to_owned();
        at.sim = "Harbor Plaza".to_owned();
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Away));
        for sim in [
            "hop://two.example:8002/Plaza",
            "HOP://two.example:8002/Plaza",
            " x-grid-location-info://two.example:8002/region/Plaza",
            "http://two.example:8002/ Plaza",
            "two.example:8002:Plaza",
            "two.example:Plaza",
        ] {
            at.sim = sim.to_owned();
            let refused = Err(tr!("scenes-restore-other-grid", grid = sim));
            assert_eq!(way_to(&world, &settings, &at), refused, "{sim}");
        }
    }

    #[test]
    fn no_scene_is_gone_to_while_the_location_is_hidden() {
        let mut world = crate::world::rlva_location_tests::showloc_world();
        let (settings, mut at) = (Settings::default(), example());
        // a region the viewer is not connected to: the landing would tell it
        at.sim = "Never Seen".to_owned();
        assert_eq!(way_to(&world, &settings, &at), Err(tr!("scenes-restore-hidden").to_owned()));
        world.rlva_console_input("@showloc=y");
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Away));
    }

    fn named(name: &str) -> CameraLocation {
        CameraLocation {
            sim: name.to_owned(),
            ..example()
        }
    }

    #[test]
    fn a_neighbour_is_gone_to_by_teleport() {
        let (mut world, settings, _) = at_home();
        arrive(&mut world, "East Region", origin_to_handle(256_256, 256_000));
        let at = named("east region");
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Away));
    }

    /// By teleport to a region `east` metres from home, whose simulator has
    /// not closed yet: where each of the two is now.
    fn just_left(east: u32) -> [Result<Whereabouts, String>; 2] {
        let (mut world, settings, home) = at_home();
        let there = origin_to_handle(256_000 + east, 256_000);
        world.apply(NetEvent::TeleportStarted { flags: 0 });
        world.apply(NetEvent::TeleportFinished {
            handle: there,
            flying: false,
        });
        world.apply(NetEvent::MainRegionChanged { handle: there });
        arrive(&mut world, "Next Region", there);
        assert!(world.regions.contains_key(&home), "not closed yet");
        [example(), named("Next Region")].map(|at| way_to(&world, &settings, &at))
    }

    #[test]
    fn a_touching_region_just_left_is_gone_to_by_teleport() {
        assert_eq!(just_left(256), [Ok(Whereabouts::Away), Ok(Whereabouts::Here)]);
    }

    #[test]
    fn a_near_region_just_left_is_gone_to_by_teleport() {
        assert_eq!(just_left(768), [Ok(Whereabouts::Away), Ok(Whereabouts::Here)]);
    }

    /// The avatar in "Example Region", the camera over the one east of it.
    fn over_the_neighbour() -> Scene {
        let mut scene = scenes::tests::scene("One");
        let at = &mut scene.camera_specification.camera_location;
        (at.sim, at.x) = ("East Region".to_owned(), 14.0);
        scene.local_only_content.me_avatar = Some(AvatarLocation {
            sim: "Example Region".to_owned(),
            x: 250.0,
            y: 64.0,
            z: 25.0,
            camera_sim_offset: None,
        });
        scene
    }

    /// In the region of that name, the one at home or one beside or far.
    fn standing_in(name: &str) -> (World, Settings) {
        let (mut world, settings, _) = at_home();
        for (region, x) in [("East Region", 256_256), ("Far Region", 300_032)] {
            arrive(&mut world, region, origin_to_handle(x, 256_000));
        }
        let handle = world.regions.values().find(|r| r.name == name).expect(name).handle;
        world.apply(NetEvent::MainRegionChanged { handle });
        assert_eq!(world.region_name(), name);
        (world, settings)
    }

    #[test]
    fn where_the_avatar_stood_a_view_over_the_neighbour_is_restored() {
        let (world, settings) = standing_in("Example Region");
        assert_eq!(whereabouts(&world, &settings, &over_the_neighbour()), Ok(Whereabouts::Here));
    }

    #[test]
    fn a_view_over_the_neighbour_comes_back_without_it_in_view() {
        let (world, _) = standing_in("Example Region");
        let (alone, _, _) = at_home();
        let mut scene = over_the_neighbour();
        let point = Some(Vec3::new(256.0 + 14.0, 64.25, 27.1));
        // an older file: only while that region is connected
        assert_eq!(camera_point(&world, &scene), point);
        assert_eq!(camera_point(&alone, &scene), None);
        let mut offset = |offset| {
            scene.local_only_content.me_avatar.as_mut().expect("saved").camera_sim_offset = Some(offset);
            camera_point(&alone, &scene)
        };
        assert_eq!(offset([256.0, 0.0]), point);
        assert_eq!(offset([1.0e9, 0.0]), None, "not believed");
        // without the avatar's place the camera's region is the place
        scene.local_only_content.me_avatar = None;
        assert_eq!(camera_point(&alone, &scene), Some(Vec3::new(14.0, 64.25, 27.1)));
    }

    #[test]
    fn from_under_the_camera_one_goes_to_where_the_avatar_stood() {
        let (world, settings) = standing_in("East Region");
        assert_eq!(whereabouts(&world, &settings, &over_the_neighbour()), Ok(Whereabouts::Away));
    }

    #[test]
    fn a_teleport_lands_where_the_avatar_stood_wherever_the_camera_was() {
        let (world, settings) = standing_in("Far Region");
        let scene = over_the_neighbour();
        assert_eq!(whereabouts(&world, &settings, &scene), Ok(Whereabouts::Away));
        let (sim, at) = ("Example Region", [250.0, 64.0, 25.0]);
        assert_eq!(scene.place(), scenes::Place { sim, at });
    }

    #[test]
    fn without_the_avatars_place_the_cameras_counts() {
        let mut scene = over_the_neighbour();
        scene.local_only_content.me_avatar = None;
        let (sim, at) = ("East Region", [14.0, 64.25, 27.1]);
        assert_eq!(scene.place(), scenes::Place { sim, at });
        for (region, wanted) in [
            ("Example Region", Whereabouts::Away),
            ("East Region", Whereabouts::Here),
            ("Far Region", Whereabouts::Away),
        ] {
            let (world, settings) = standing_in(region);
            assert_eq!(whereabouts(&world, &settings, &scene), Ok(wanted), "{region}");
        }
    }

    #[test]
    fn a_scene_of_another_grid_or_an_unknown_one_is_refused() {
        let (mut world, mut settings, home) = at_home();
        let mut at = example();
        at.grid = "second-life:aditi".to_owned();
        let other = Err(tr!("scenes-restore-other-grid", grid = "second-life:aditi"));
        assert_eq!(way_to(&world, &settings, &at), other);
        // OpenSim: the region of that name, on the grid it says it is on
        settings.grid = GridChoice::Custom;
        settings.custom_login_uri = "http://one.example:8002/".to_owned();
        world.home_grid = Some("one.example:8002".to_owned());
        at.grid = "opensim:one.example:8002".to_owned();
        assert_eq!(way_to(&world, &settings, &at), Err(tr!("scenes-refused-grid").to_owned()));
        world.regions.get_mut(&home).expect("home").lsl_syntax_id = Some(uuid::Uuid::from_u128(1));
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Here));
        // left for a grid whose map has a region right beside that place
        let there = origin_to_handle(256_256, 256_000);
        world.apply(NetEvent::MainRegionChanged { handle: there });
        arrive(&mut world, "Example Region", there);
        let region = world.regions.get_mut(&there).expect("there");
        region.lsl_syntax_id = Some(uuid::Uuid::from_u128(1));
        region.opensim.grid_url = "http://two.example:8002/".to_owned();
        let other = Err(tr!("scenes-restore-other-grid", grid = at.grid.as_str()));
        assert_eq!(way_to(&world, &settings, &at), other);
        at.grid = "opensim:two.example:8002".to_owned();
        assert_eq!(way_to(&world, &settings, &at), Ok(Whereabouts::Here));
    }

    #[test]
    fn a_flight_begun_in_mouselook_can_be_saved() {
        let (mut camera, s) = (Camera::default(), CameraSettings::default());
        assert!(!through_the_eyes(&camera));
        camera.toggle_mouselook(&mut Default::default(), &s);
        assert!(through_the_eyes(&camera));
        camera.start_flycam(&s, true);
        assert!(camera.mouselook() && !through_the_eyes(&camera));
        camera.clear_flycam();
        assert!(through_the_eyes(&camera));
    }

    #[test]
    fn a_scene_is_not_restored_in_a_headset_nor_under_a_held_view() {
        let refused = |held, view| restore_refused(held, view).map(|why| why.notice);
        assert_eq!(refused(false, None), None);
        for view in [VrView::Avatar, VrView::FirstPerson, VrView::Flycam] {
            assert_eq!(refused(false, Some(view)).as_deref(), Some(tr!("scenes-restore-headset")));
        }
        assert_eq!(refused(true, None).as_deref(), Some(tr!("scenes-restore-held")));
    }

    /// A Scene whose place is a sim neither connected nor on the map.
    fn never_seen() -> Scene {
        let mut scene = over_the_neighbour();
        scene.local_only_content.me_avatar.as_mut().expect("saved").sim = "Never Seen".to_owned();
        scene
    }

    /// "Teleport" with nothing waiting and nothing under way.
    fn ready(world: &World, settings: &Settings, scene: &Scene) -> Result<(), Refusal> {
        teleport_ready(world, settings, None, &mut None, false, scene).map(|_| ())
    }

    /// A view of "First" that waits, its teleport landed or not.
    fn waiting(landed: bool) -> Option<Journey> {
        let mut journey = Journey::new(scenes::tests::scene("First"));
        journey.landed = landed.then(Instant::now);
        Some(journey)
    }

    /// The console's commands are the avatar's own: it needs a name.
    fn with_rlva(world: &mut World) {
        world.agent_id = uuid::Uuid::from_u128(1);
        world.rlva_configure(true);
    }

    #[test]
    fn a_seated_avatar_is_held_from_a_scenes_teleport() {
        let (mut world, settings, _) = at_home();
        with_rlva(&mut world);
        world.agent.seated = true;
        // by name, RLVa's rule for the command itself lets such a sim through
        let scene = never_seen();
        let held = |world: &World| ready(world, &settings, &scene);
        assert_eq!(held(&world), Ok(()), "nothing forbids it");
        world.rlva_console_input("@unsit=n");
        assert!(world.rlva.has("unsit"), "the restriction holds");
        assert_eq!(held(&world), Err(Refusal::restricted()));
        world.agent.seated = false;
        assert_eq!(held(&world), Ok(()), "standing");
        world.agent.seated = true;
        world.rlva_console_input("@unsit=y");
        assert_eq!(held(&world), Ok(()), "allowed again");
        world.rlva_console_input("@tploc=n");
        assert_eq!(held(&world), Err(Refusal::restricted()));
    }

    #[test]
    fn a_near_place_that_sittp_keeps_the_avatar_from_is_restricted() {
        // the Scene's place is in the region west of here, across the border
        let (mut world, settings) = standing_in("East Region");
        with_rlva(&mut world);
        world.agent.position = Vec3::new(10.0, 64.0, 25.0);
        let scene = over_the_neighbour();
        assert_eq!(ready(&world, &settings, &scene), Ok(()));
        world.rlva_console_input("@sittp=n");
        assert!(world.rlva_can_teleport_location(), "no rule that holds the avatar");
        assert_eq!(ready(&world, &settings, &scene), Err(Refusal::restricted()));
    }

    #[test]
    fn teleport_gives_up_a_landed_view_whatever_the_answer() {
        let (world, settings) = standing_in("Far Region");
        let scene = over_the_neighbour();
        let press = |waiting: &mut Option<Journey>, headset, under_way| {
            teleport_ready(&world, &settings, headset, waiting, under_way, &scene).map(|_| ())
        };
        // refused by the very first check
        let mut journey = waiting(true);
        assert_eq!(press(&mut journey, Some(VrView::Flycam), false), Err(Refusal::headset()));
        assert!(journey.is_none());
        let mut journey = waiting(true);
        assert_eq!(press(&mut journey, None, false), Ok(()));
        assert!(journey.is_none());
        let mut journey = waiting(true);
        assert_eq!(press(&mut journey, None, true), Err(Refusal::busy("Example Region")));
        assert!(journey.is_some(), "the teleport under way keeps its view");
        // not landed: the question about the region's rating is still open, and
        // a yes has to bring the view
        let mut journey = waiting(false);
        assert_eq!(press(&mut journey, Some(VrView::Flycam), false), Err(Refusal::headset()));
        assert!(journey.is_some());
    }

    /// The window's notice, as a press left it.
    fn said() -> Option<String> {
        Some("said".to_owned())
    }

    fn called_off() -> Option<String> {
        Some(tr!("scenes-view-called-off").to_string())
    }

    #[test]
    fn a_view_given_up_while_the_window_is_closed_is_a_notice_too() {
        for (landed, landed_only) in [(false, false), (true, true)] {
            let (mut journey, mut notice) = (waiting(landed), None);
            assert_eq!(give_up_unseen(&mut journey, &mut notice, landed_only, false), called_off());
            assert!(journey.is_none());
            // the window opened afterwards has cleared its line: said once only
            assert_eq!(give_up_unseen(&mut journey, &mut notice, landed_only, false), None);
        }
        // open: the line in the window is enough
        let (mut journey, mut notice) = (waiting(true), None);
        assert_eq!(give_up_unseen(&mut journey, &mut notice, true, true), None);
        assert_eq!(notice, called_off());
        // not landed: Escape and walking give nothing up
        let (mut journey, mut notice) = (waiting(false), None);
        assert_eq!(give_up_unseen(&mut journey, &mut notice, true, false), None);
        assert!(journey.is_some());
    }

    #[test]
    fn another_teleport_gives_up_any_waiting_view_and_says_so() {
        let (mut journey, mut notice) = (waiting(false), said());
        give_up_wait(&mut journey, &mut notice, false);
        assert!(journey.is_none());
        assert_eq!(notice, called_off());
        // nothing waits: what the window says is of something else
        let mut notice = said();
        give_up_wait(&mut None, &mut notice, false);
        assert_eq!(notice, said());
    }

    #[test]
    fn escape_and_walking_give_up_a_landed_view_and_say_so() {
        let (mut journey, mut notice) = (waiting(true), said());
        give_up_wait(&mut journey, &mut notice, true);
        assert!(journey.is_none());
        assert_eq!(notice, called_off());
        // a further step: nothing waits, and nothing more is said
        let mut notice = said();
        give_up_wait(&mut journey, &mut notice, true);
        assert_eq!(notice, said());
    }

    #[test]
    fn a_new_teleports_view_replaces_the_last_without_a_word() {
        // what `begin_teleport` said of the view the press replaces
        let (mut journey, mut notice) = (None, called_off());
        start_wait(&mut journey, &mut notice, scenes::tests::scene("Second"));
        assert!(journey.is_some_and(|journey| journey.scene == scenes::tests::scene("Second")));
        assert_eq!(notice, None);
    }

    #[test]
    fn escape_and_walking_leave_a_view_that_has_not_landed() {
        let (mut journey, mut notice) = (waiting(false), said());
        give_up_wait(&mut journey, &mut notice, true);
        assert!(journey.is_some(), "on its way, or its sim's rating is asked about");
        assert_eq!(notice, said());
    }

    #[test]
    fn walking_and_turning_count_and_looking_up_or_down_does_not() {
        use crate::agent::MoveInput;
        let look = MoveInput {
            joystick_pitch: 0.5,
            ..Default::default()
        };
        assert!(look.resets_camera(false), "it does take a restored view back");
        assert!(!walks(&look, false));
        assert!(walks(&MoveInput { forward: true, ..look }, false));
        assert!(walks(
            &MoveInput {
                joystick_yaw: 0.5,
                ..Default::default()
            },
            false
        ));
    }

    #[test]
    fn restore_gives_up_only_a_landed_view_of_another_scene() {
        let (world, settings) = standing_in("Example Region");
        // (in a headset nothing is shown: only the press counts)
        let press =
            |waiting: &mut Option<Journey>, found| restore_ready(&world, &settings, Some(VrView::Flycam), waiting, found).map(|_| ());
        let other = || Ok(scenes::tests::scene("Second"));
        let mut journey = waiting(true);
        assert_eq!(press(&mut journey, other()), Err(Refusal::headset()));
        assert!(journey.is_none());
        let mut journey = waiting(false);
        assert_eq!(press(&mut journey, other()), Err(Refusal::headset()));
        assert!(journey.is_some(), "its teleport is still on the way");
        let mut journey = waiting(true);
        assert_eq!(press(&mut journey, Ok(scenes::tests::scene("First"))), Err(Refusal::headset()));
        assert!(journey.is_some(), "what waits is what is asked again");
        // a Scene that is gone changes nothing
        let mut journey = waiting(true);
        assert_eq!(press(&mut journey, Err(Refusal::gone())), Err(Refusal::gone()));
        assert!(journey.is_some());
    }

    #[test]
    fn restore_of_the_waiting_scene_says_that_it_still_waits() {
        // an older file, and its camera's sim not in view
        let (world, settings, _) = at_home();
        let scene = over_the_neighbour();
        let press = |waiting: &mut Option<Journey>| restore_ready(&world, &settings, None, waiting, Ok(scene.clone())).map(|_| ());
        assert_eq!(press(&mut None), Err(Refusal::camera_unseen("East Region")));
        let mut journey = Some(Journey::new(scene.clone()));
        journey.as_mut().expect("waiting").landed = Some(Instant::now());
        assert_eq!(press(&mut journey), Err(Refusal::waits(&scene.name, "East Region")));
        assert!(journey.is_some());
    }

    #[test]
    fn a_view_that_is_shown_waits_no_more() {
        let (world, settings) = standing_in("Example Region");
        let scene = over_the_neighbour();
        let mut journey = Some(Journey::new(scene.clone()));
        journey.as_mut().expect("waiting").landed = Some(Instant::now());
        let shown = restore_ready(&world, &settings, None, &mut journey, Ok(scene));
        assert_eq!(shown.map(|(_, eye)| eye), Ok(Vec3::new(256.0 + 14.0, 64.25, 27.1)));
        assert!(journey.is_none());
    }

    #[test]
    fn the_log_gets_a_word_and_not_the_sims_name() {
        let sim = "Never Seen";
        let named = [
            Refusal::other_grid(sim),
            Refusal::not_here(sim),
            Refusal::camera_unseen(sim),
            Refusal::busy(sim),
            Refusal::refused(sim),
            Refusal::failed("One", sim),
            Refusal::elsewhere("One", sim),
            Refusal::waits("One", sim),
        ];
        for why in named {
            assert!(why.notice.contains(sim), "the user reads where: {why:?}");
            assert!(!why.logged().contains(sim), "in the log: {}", why.logged());
        }
    }
}
