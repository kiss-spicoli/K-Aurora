// Original copyright notices of the code this file ports or follows, from the
// AyaneStorm and KStorm viewer sources (indra/, both built on Firestorm):
//   newview/aslightrig.cpp, newview/aslightrig.h
//     no copyright line in its header: written by chanayane (AyaneStorm),
//     extended by Kissmy Spicoli (KStorm)
//     no licence in its header: originally the sources' LICENSE (LGPL 2.1)
// and from the Second Life viewer and Firestorm sources (indra/):
//   newview/pipeline.cpp
//     Copyright (C) 2005-2013, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from December 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! My Lights: viewer-local photography lights, placed around our avatar or
//! fixed in a region, that light the scene for this viewer only.
//!
//! Port of KStorm's light rig (ASLightRig, indra/newview/aslightrig.cpp,
//! AyaneStorm's self-lighting floater extended by KStorm with spots, fixed
//! placement, boost, fixed aim and rigs; originally LGPL 2.1). KStorm makes
//! each light an invisible 0.01 m viewer object; Aurora's lights are plain
//! data (`aurora_render::PointLight`), so a My Light is a record this module
//! resolves to a position and a rotation each frame, and `scene::lights`
//! turns into a frame light the same way it turns a prim light.
//!
//! Nothing here is ever sent to the grid or written into anything it
//! stores (AGENTS.md section 2, "No data of our own in shared places"):
//! the lights live in the viewer and in the account's `my_lights.json`.
//! Firestorm has no such feature; the reference for its behaviour is KStorm.

use super::inventory::actions;
use glam::{DVec3, Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Autosave file of the account folder. Remove when presets and their
/// autosave (My Lights item 9) land: they replace and migrate it.
pub const FILE: &str = "my_lights.json";

/// A fixed light's offset from its base location, per axis (m):
/// ASLightRig::MAX_FIXED_OFFSET.
pub const MAX_FIXED_OFFSET: f32 = 10.0;
/// A light's brightest intensity: four times a prim light's 1. KStorm
/// splits it into an intensity (0..1) and a boost (1..4, ASLightRig's
/// MIN_BOOST and MAX_BOOST) that only ever multiply each other; Aurora
/// keeps their product, one value.
pub const MAX_INTENSITY: f32 = 4.0;
/// A light's lowest intensity: a negative light takes light away, down to
/// as much as a prim light of 1 gives (design item "Negative Light
/// Intensity").
pub const MIN_INTENSITY: f32 = -1.0;
/// My Lights the frame keeps at most, within its 64 lights, so a rig never
/// starves the prim lights of a busy place (design decision D4).
pub const MAX_IN_FRAME: usize = 8;
/// Size of KStorm's light object (LIGHT_OBJECT_SCALE): a spot's frustum is
/// that of a prim projector of this size, so its apex, near plane and
/// aspect match KStorm's.
pub const SPOT_SCALE: f32 = 0.01;
/// The joint a follow light falls back to when its own is missing
/// (ASLightRig::updateTransform).
pub const FALLBACK_JOINT: &str = "mChest";

/// Where a light is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Placement {
    /// Placed around a joint of our avatar every frame ("worn"):
    /// `distance` along the joint's forward axis, `height` along its up
    /// axis, the whole turned `azimuth` degrees around its up axis (0 =
    /// front).
    Follow {
        joint: String,
        distance: f32,
        height: f32,
        azimuth: f32,
    },
    /// At a global position (`base` plus `offset`) in its home region,
    /// named `region_name` and on `grid`: dormant, with no light, while that
    /// region is not loaded.
    Fixed {
        region: u64,
        region_name: String,
        grid: String,
        base: [f64; 3],
        /// World axes, each clamped to Â±`MAX_FIXED_OFFSET`.
        offset: [f32; 3],
    },
}

impl Default for Placement {
    fn default() -> Self {
        Placement::Follow {
            joint: FALLBACK_JOINT.to_owned(),
            distance: 0.5,
            height: 0.0,
            azimuth: 0.0,
        }
    }
}

/// A light with a projector: it lights a frustum through a texture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spot {
    /// The joint it aims at.
    pub aim_joint: String,
    /// Degrees in the light's own frame; positive yaw turns the aim left,
    /// positive pitch turns it up.
    pub aim_yaw: f32,
    pub aim_pitch: f32,
    /// Vertical field of view (radians), focus and ambiance, as
    /// LLLightImageParams.
    pub fov: f32,
    pub focus: f32,
    pub ambiance: f32,
    /// Projected texture: an image built into the viewer; none is plain
    /// white (IMG_WHITE). A new spot takes Circle 40–50
    /// (`scene::spot_images::DEFAULT`). Any other texture only says what to
    /// look for (`World::adopt_my_lights_items`): the one `texture_item` had,
    /// or the one of a light saved before items were.
    pub texture: Option<Uuid>,
    /// The inventory item whose texture is projected:
    /// looked up each frame with the rights held then
    /// (`World::spot_image`), as a studio light's (`LightTexture::Item`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture_item: Option<Uuid>,
    /// A fixed spot may aim along a fixed world direction instead of at
    /// the joint (KStorm's fixed aim): compass `aim_heading` (0 = north, 90
    /// = east) and `aim_elevation` (-90 = straight down), in degrees.
    pub aim_fixed: bool,
    pub aim_heading: f32,
    pub aim_elevation: f32,
    /// Degrees the image turns about the beam, -180 to 180 (`rolled`).
    /// Aurora's own: KStorm's image always stands upright.
    pub roll: f32,
}

impl Default for Spot {
    fn default() -> Self {
        Spot {
            aim_joint: "mNeck".to_owned(),
            aim_yaw: 0.0,
            aim_pitch: 0.0,
            fov: std::f32::consts::FRAC_PI_2,
            focus: 0.0,
            ambiance: 0.0,
            texture: Some(crate::scene::spot_images::DEFAULT),
            texture_item: None,
            aim_fixed: false,
            aim_heading: 0.0,
            aim_elevation: -90.0,
            roll: 0.0,
        }
    }
}

impl Spot {
    /// Project `texture` (a built-in image, none), and no item any more.
    pub fn show_texture(&mut self, texture: Option<Uuid>) {
        self.texture = texture;
        self.texture_item = None;
    }

    /// Project the texture of the inventory item `item`, `texture` now.
    pub fn show_item(&mut self, item: Uuid, texture: Uuid) {
        self.texture = Some(texture);
        self.texture_item = Some(item);
    }

    /// The texture whose item is to be found: the spot has none, or one that
    /// is gone or may not be copied.
    fn itemless(&self, inv: &super::inventory::Inventory) -> Option<Uuid> {
        self.texture
            .filter(|id| !crate::scene::spot_images::is_spot_image(id))
            .filter(|_| self.texture_item.is_none_or(|item| actions::light_texture(inv, item).is_none()))
    }
}

/// LLFolderType::FT_TRASH.
const FT_TRASH: i32 = 14;

/// What a spot projects now (`World::spot_image`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotImageNow {
    /// None chosen: a plain white cone.
    White,
    Image(Uuid),
    /// Not known yet: the inventory is still being read.
    Waiting,
    /// Not in the inventory with the right to copy.
    Refused,
}

impl SpotImageNow {
    /// The texture drawn: the default circle where the chosen one may not be.
    pub fn drawn(self) -> Uuid {
        match self {
            SpotImageNow::White => aurora_prim::te::BLANK_TEXTURE,
            SpotImageNow::Image(id) => id,
            SpotImageNow::Waiting | SpotImageNow::Refused => crate::scene::spot_images::DEFAULT,
        }
    }
}

/// What the reflections hold of My Lights, seen each frame: a probe keeps
/// the light it was captured in until its next turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reflected {
    /// A light of them shines.
    lit: bool,
    /// They alone shine.
    only: bool,
}

impl Reflected {
    /// The reflections are to be captured again once `now` follows: the
    /// lights went out, or the world's lamps came or went with Only My
    /// Lights. Not when one of several lights changes, nor while a slider
    /// moves.
    pub fn stale(self, now: Reflected) -> bool {
        self.lit && !now.lit || self.only != now.only
    }
}

/// Where a light is, seen from here now (`World::my_light_whereabouts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whereabouts {
    /// Worn, or fixed in a region that is loaded.
    Here,
    /// Fixed in a region that is not loaded, or on another grid.
    Away,
    /// Not known yet: a region that just arrived has no name or grid for a
    /// moment.
    Unknown,
}

impl super::World {
    /// `light` is here or away. While we arrive somewhere, or its region has
    /// no name yet, it is neither: nothing that clears the lights of a place
    /// may take it.
    pub fn my_light_whereabouts(&self, light: &MyLight) -> Whereabouts {
        let Placement::Fixed {
            region, region_name, grid, ..
        } = &light.placement
        else {
            return Whereabouts::Here;
        };
        let nameless = |r: &super::Region| r.name.is_empty();
        let Some(main) = self.main_region else {
            return Whereabouts::Unknown;
        };
        if self.regions.get(region).is_some_and(nameless) {
            return Whereabouts::Unknown;
        }
        if !self.regions.values().any(|r| r.name == *region_name) {
            return Whereabouts::Away;
        }
        match self.grid_of(main) {
            // (on OpenSim; one with no grid takes it in a moment,
            // `settle_my_lights_homes`)
            Some(current) if grid.is_empty() || grid.eq_ignore_ascii_case(&current) => Whereabouts::Here,
            Some(_) => Whereabouts::Away,
            // Second Life, the demo, or an OpenSim region that has not said
            // its grid, which some never do: a light fixed so is lit there
            None if grid.is_empty() => Whereabouts::Here,
            None if self.home_grid.is_some() => Whereabouts::Unknown,
            None => Whereabouts::Away,
        }
    }

    /// Lights fixed before their region said its name or its grid take them
    /// once it has: without them they would sleep for good.
    pub fn settle_my_lights_homes(&mut self) {
        let mut lights = std::mem::take(&mut self.my_lights.lights.lights);
        for light in &mut lights {
            let Placement::Fixed {
                region, region_name, grid, ..
            } = &mut light.placement
            else {
                continue;
            };
            let Some(home) = self.regions.get(region).filter(|r| !r.name.is_empty()) else {
                continue;
            };
            if region_name.is_empty() {
                region_name.clone_from(&home.name);
            }
            // (its own region's: the main one may be on another grid)
            if grid.is_empty()
                && *region_name == home.name
                && let Some(now) = self.grid_of(*region)
            {
                *grid = now;
            }
        }
        self.my_lights.lights.lights = lights;
    }

    /// The name of a light's region as it may be shown: RLVa's `@showloc`
    /// hides those of the regions around.
    pub fn my_light_region(&self, region_name: &str) -> String {
        if self.rlva_private_region(region_name) {
            aurora_i18n::tr!("rlva-hidden-region").to_owned()
        } else {
            region_name.to_owned()
        }
    }

    /// RLVa holds the scene's light (@setenv, @setsphere): no light of this
    /// viewer alone, which would light an imposed darkness.
    pub fn scene_light_held(&self) -> bool {
        self.rlva.has("setenv") || self.rlva.has("setsphere")
    }

    /// My Lights are switched on and may shine: no setting changes while
    /// RLVa holds them.
    pub fn my_lights_shine(&self) -> bool {
        self.my_lights.lights.master && !self.scene_light_held()
    }

    /// `light` has a place in the scene: worn, or fixed in a region that is
    /// loaded now (`home_loaded`).
    pub fn my_light_awake(&self, light: &MyLight) -> bool {
        match &light.placement {
            Placement::Follow { .. } => true,
            Placement::Fixed {
                region, region_name, grid, ..
            } => {
                let loaded = self.regions.get(region).map(|r| r.name.as_str());
                let current = self.main_region.and_then(|h| self.grid_of(h)).unwrap_or_default();
                home_loaded(region_name, grid, loaded, &current)
            }
        }
    }

    pub fn my_lights_reflected(&self) -> Reflected {
        let (set, shine) = (&self.my_lights.lights, self.my_lights_shine());
        Reflected {
            lit: shine && set.lights.iter().any(|l| l.lit() && self.my_light_awake(l)),
            only: shine && set.only_mine,
        }
    }

    /// What `spot` projects, with the rights of now: the studio lights' rule
    /// (`actions::light_texture`).
    pub fn spot_image(&self, spot: &Spot) -> SpotImageNow {
        let missing = if self.inventory.background_idle {
            SpotImageNow::Refused
        } else {
            SpotImageNow::Waiting
        };
        if let Some(item) = spot.texture_item {
            return actions::light_texture(&self.inventory, item).map_or(missing, SpotImageNow::Image);
        }
        match spot.texture {
            None => SpotImageNow::White,
            Some(id) if crate::scene::spot_images::is_spot_image(&id) => SpotImageNow::Image(id),
            Some(_) => missing,
        }
    }

    /// Lights saved with a texture's id, or whose item is gone: each takes an
    /// item of the inventory that has this texture and may be copied, not one
    /// in the Trash, soon gone too. Without one the light stays as it is, and
    /// the item
    /// is looked for again once the inventory changes. Not before the whole
    /// inventory is read.
    pub fn adopt_my_lights_items(&mut self) {
        let inv = &self.inventory;
        if !inv.background_idle || self.my_lights.adopted == Some(inv.generation) {
            return;
        }
        // the texture an item has now stands beside it: the id to look for
        // once the item is gone (a restored backup has none)
        for light in &mut self.my_lights.lights.lights {
            for spot in [&mut light.spot, &mut light.kept_spot].into_iter().flatten() {
                if let Some(texture) = spot.texture_item.and_then(|item| actions::light_texture(inv, item)) {
                    spot.texture = Some(texture);
                }
            }
        }
        let spots = |l: &MyLight| {
            [
                l.spot.as_ref().and_then(|s| s.itemless(inv)),
                l.kept_spot.as_ref().and_then(|s| s.itemless(inv)),
            ]
        };
        let wanted: std::collections::HashSet<Uuid> = self.my_lights.lights.lights.iter().flat_map(spots).flatten().collect();
        if wanted.is_empty() {
            return;
        }
        self.my_lights.adopted = Some(inv.generation);
        let mut found = std::collections::HashMap::<Uuid, Uuid>::new();
        for item in inv.items.values().filter(|i| wanted.contains(&i.asset_id)) {
            if actions::light_texture(inv, item.id) == Some(item.asset_id) && !inv.in_folder_type(item.id, FT_TRASH) {
                // (the same one at each start, whatever the map's order)
                let kept = found.entry(item.asset_id).or_insert(item.id);
                *kept = (*kept).min(item.id);
            }
        }
        for light in &mut self.my_lights.lights.lights {
            for spot in [&mut light.spot, &mut light.kept_spot].into_iter().flatten() {
                if let Some((texture, item)) = spot.itemless(inv).and_then(|id| Some((id, *found.get(&id)?))) {
                    spot.show_item(item, texture);
                }
            }
        }
    }
}

/// One light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MyLight {
    pub id: Uuid,
    pub name: String,
    /// The light's own switch, independent of the master and of its rig.
    pub on: bool,
    /// The rig it belongs to (empty: none): its lights switch together.
    pub rig: String,
    pub rig_on: bool,
    pub placement: Placement,
    /// sRGB, 0..1, as the colour picker gives it.
    pub color: [f32; 3],
    /// `MIN_INTENSITY`..`MAX_INTENSITY`: below 0 the light darkens, up to 1
    /// a prim light's, beyond it brighter than a prim light may be.
    pub intensity: f32,
    /// Metres, as a prim light's.
    pub radius: f32,
    pub falloff: f32,
    pub spot: Option<Spot>,
    /// The spot's settings while the light is a point light, so that
    /// turning the spot back on finds its aim, cone and image again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept_spot: Option<Spot>,
    /// The joint the light followed before it was made fixed: made a
    /// follow light again, it follows that joint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_joint: Option<String>,
    /// The light casts shadows, traced and in a projector's shadow map
    /// (KStorm's ks_light_shadows): on for a new light, kept while the
    /// light is switched off.
    pub cast_shadows: bool,
}

impl Default for MyLight {
    fn default() -> Self {
        MyLight {
            id: Uuid::new_v4(),
            name: "Light".to_owned(),
            on: true,
            rig: String::new(),
            rig_on: true,
            placement: Placement::default(),
            color: [1.0; 3],
            intensity: 1.0,
            radius: 5.0,
            falloff: 1.0,
            spot: None,
            kept_spot: None,
            follow_joint: None,
            cast_shadows: true,
        }
    }
}

impl MyLight {
    /// The light shines: its own switch and its rig's are on
    /// (ASLightRig::isEnabled, the master apart).
    pub fn lit(&self) -> bool {
        self.on && self.rig_on
    }

    /// The spot aims along a world direction (ASLightRig::usesFixedAim).
    /// KStorm offers it to a fixed light only; here a follow light may
    /// keep it too, so that switching the placement never turns the beam.
    pub fn fixed_aim(&self) -> Option<(f32, f32)> {
        let spot = self.spot.as_ref().filter(|s| s.aim_fixed)?;
        Some((spot.aim_heading, spot.aim_elevation))
    }

    /// Turn the spot on or off, keeping its settings while it is off.
    pub fn set_spot(&mut self, on: bool) {
        if on && self.spot.is_none() {
            self.spot = Some(self.kept_spot.take().unwrap_or_default());
        } else if !on && let Some(spot) = self.spot.take() {
            self.kept_spot = Some(spot);
        }
    }

    /// Make the light fixed where it is (`at`, render space of the main
    /// region): its base takes that position and its offsets start at
    /// zero, as ASLightRig::makeFixedHere freezes a light where it
    /// shines. Its colour, intensity, reach and spot are untouched, and
    /// the joint it followed is remembered.
    pub fn make_fixed(&mut self, region: u64, region_name: &str, grid: &str, origin: (u32, u32), at: Vec3) {
        if let Placement::Follow { joint, .. } = &self.placement {
            self.follow_joint = Some(joint.clone());
        }
        self.placement = fixed_at(region, region_name, grid, origin, at);
    }

    /// Make the light follow a joint, from where it is (`at`, when its
    /// region is loaded): the joint it followed before, else the joint
    /// nearest to it among `joints` (name, position, rotation), else the
    /// chest; its distance, height and azimuth put it where it was, within
    /// the follow ranges. Everything else is untouched.
    pub fn make_follow(&mut self, at: Option<Vec3>, joints: &[(&str, Vec3, Quat)]) {
        if matches!(self.placement, Placement::Follow { .. }) {
            return;
        }
        let nearest = || {
            let at = at?;
            joints
                .iter()
                .min_by(|a, b| a.1.distance_squared(at).total_cmp(&b.1.distance_squared(at)))
                .map(|j| j.0.to_owned())
        };
        let joint = self
            .follow_joint
            .take()
            .or_else(nearest)
            .unwrap_or_else(|| FALLBACK_JOINT.to_owned());
        let frame = joints
            .iter()
            .find(|j| j.0 == joint)
            .or_else(|| joints.iter().find(|j| j.0 == FALLBACK_JOINT));
        // where it was, or the default placement's place when it is not here
        let (distance, height, azimuth) = match (at, frame) {
            (Some(at), Some(&(_, pos, rot))) => follow_from(pos, rot, at),
            _ => (0.5, 0.0, 0.0),
        };
        self.placement = Placement::Follow {
            joint,
            distance,
            height,
            azimuth,
        };
    }
}

/// Every light, with the switches of the whole set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MyLights {
    /// Master switch: off removes every light at once.
    pub master: bool,
    /// Only My Lights reach the frame: prim and worn lights are left out.
    pub only_mine: bool,
    pub beacons: bool,
    pub lights: Vec<MyLight>,
    /// The master switch while the Calibration Reference is on, in place of
    /// `master`, which keeps the person's. Never written.
    #[serde(skip)]
    pub reference_master: Option<bool>,
}

impl MyLights {
    /// The master switch in effect.
    pub fn master_on(&self) -> bool {
        self.reference_master.unwrap_or(self.master)
    }

    /// The one the switch in effect changes.
    pub fn master_mut(&mut self) -> &mut bool {
        self.reference_master.as_mut().unwrap_or(&mut self.master)
    }
}

impl Default for MyLights {
    fn default() -> Self {
        MyLights {
            master: true,
            only_mine: false,
            beacons: false,
            lights: Vec::new(),
            reference_master: None,
        }
    }
}

/// The lights of the account, kept in `FILE` (design decision D2: a
/// stand-in for item 9's presets and autosave, which replace it). Every
/// change is saved by a writer thread, a moment after the last one, so a
/// slider being dragged writes the file once it rests.
#[derive(Default)]
pub struct Store {
    pub lights: MyLights,
    /// The lights as last handed to the writer.
    saved: MyLights,
    /// Lights set for the session only (a demo scenario): never saved.
    session: bool,
    /// The inventory (its generation) last searched for the items of lights
    /// saved with a texture's id (`World::adopt_my_lights_items`).
    adopted: Option<u64>,
    /// The file is there and could not be read: its lights come here once it
    /// can be, and nothing is written over it before.
    unread: Option<crossbeam_channel::Receiver<MyLights>>,
    /// Shared with the writer: the copy to be made before a save.
    aside: Aside,
    path: std::path::PathBuf,
    writer: Option<crossbeam_channel::Sender<MyLights>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Store {
    fn drop(&mut self) {
        // the last change is written before the thread ends
        self.save_changes();
        self.writer.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // read at the very last: the lights of this session join the file's
        if self.unread.is_some() && !self.session {
            if self.take_read() {
                if self.lights != self.saved
                    && let Err(error) = write(&self.path, &self.lights, &self.aside)
                {
                    log::warn!("My Lights not saved at exit: {error}");
                }
            } else if !self.lights.lights.is_empty() {
                log::warn!("My Lights not saved: their file could not be read all session");
            }
        }
    }
}

/// How long the writer waits for the changes to settle before it writes.
const SAVE_SETTLE: std::time::Duration = std::time::Duration::from_millis(400);

/// The bytes of a file not wholly understood, until a copy of it stands:
/// what was understood serves meanwhile, only the saves wait.
type Aside = std::sync::Arc<parking_lot::Mutex<Option<Vec<u8>>>>;

/// Makes the copy still owed, if any.
fn keep_aside(path: &std::path::Path, aside: &Aside) -> std::io::Result<()> {
    let mut owed = aside.lock();
    if let Some(bytes) = owed.as_ref() {
        crate::atomic_file::write(&crate::tolerant::backup_path(path), bytes)?;
        *owed = None;
    }
    Ok(())
}

/// The lights of the file at `path`, none without one; an error is a file
/// that is there and cannot be read now.
fn read(path: &std::path::Path, aside: &Aside) -> std::io::Result<MyLights> {
    use crate::atomic_file::Published;
    let bytes = match crate::atomic_file::read_published(path) {
        Published::Bytes(bytes) => bytes,
        Published::Absent => return Ok(MyLights::default()),
        Published::Refused(error) => return Err(error),
    };
    let value = serde_json::from_slice(&bytes).inspect_err(|error| log::warn!("My Lights are not readable JSON: {error}"));
    let stored = value.ok().and_then(from_stored);
    if stored.as_ref().is_none_or(crate::tolerant::Read::repaired) {
        *aside.lock() = Some(bytes);
        if let Err(error) = keep_aside(path, aside) {
            log::warn!("No copy of My Lights yet ({error}); nothing is saved before one stands");
        }
    }
    Ok(stored.map(|stored| stored.value).unwrap_or_default())
}

/// A file that was refused, read again until it is, waiting longer each
/// time, and once more when its owner is gone.
fn read_again(
    path: &std::path::Path,
    aside: &Aside,
    owner: &crossbeam_channel::Receiver<MyLights>,
    found: &crossbeam_channel::Sender<MyLights>,
) {
    let mut backoff = crate::save_retry::Backoff::default();
    loop {
        let wait = backoff.failed(std::time::Instant::now());
        // (nothing is sent before the file is read)
        let closing = owner.recv_timeout(wait) == Err(crossbeam_channel::RecvTimeoutError::Disconnected);
        match read(path, aside) {
            Ok(lights) => {
                log::info!("My Lights read after all");
                let _ = found.send(lights);
                return;
            }
            Err(error) => log::warn!("Cannot read My Lights yet: {error}"),
        }
        if closing {
            return;
        }
    }
}

fn write(path: &std::path::Path, lights: &MyLights, aside: &Aside) -> std::io::Result<()> {
    keep_aside(path, aside)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::atomic_file::write(path, &serde_json::to_vec_pretty(lights)?)
}

impl Store {
    /// Read the account's lights (a small file); one that is not JSON is
    /// kept aside (`tolerant::backup_path`) and the lights start empty, and so is
    /// one with a value this build does not know, which alone is left out.
    /// A file that is refused is read again, by the writer's thread.
    pub fn load(path: &std::path::Path) -> Self {
        let aside = Aside::default();
        let (lights, refused) = match read(path, &aside) {
            Ok(lights) => (lights, false),
            Err(error) => {
                log::warn!("Cannot read My Lights ({error}); tried again");
                (MyLights::default(), true)
            }
        };
        let (writer, writes) = crossbeam_channel::unbounded::<MyLights>();
        let (found, unread) = crossbeam_channel::bounded::<MyLights>(1);
        let (file, owed) = (path.to_owned(), aside.clone());
        let worker = std::thread::Builder::new().name("aurora-my-lights".into()).spawn(move || {
            if refused {
                read_again(&file, &owed, &writes, &found);
            }
            crate::save_retry::write_latest("My Lights", &writes, |lights| {
                std::thread::sleep(SAVE_SETTLE);
                write(&file, lights, &owed)
            });
        });
        let (writer, worker) = match worker {
            Ok(worker) => (Some(writer), Some(worker)),
            Err(error) => {
                log::warn!("Cannot start My Lights storage: {error}");
                (None, None)
            }
        };
        Store {
            saved: lights.clone(),
            lights,
            session: false,
            adopted: None,
            unread: refused.then_some(unread),
            aside,
            path: path.to_owned(),
            writer,
            worker,
        }
    }

    /// The lights of a file refused at first, once it was read: those made
    /// meanwhile join them. False while there is nothing yet.
    fn take_read(&mut self) -> bool {
        let Some(found) = self.unread.as_ref().and_then(|unread| unread.try_recv().ok()) else {
            return false;
        };
        self.unread = None;
        self.saved = found.clone();
        let made = std::mem::replace(&mut self.lights, found);
        // the session began with the defaults: a switch that differs from
        // them was thrown by the user
        let (now, unset) = (&mut self.lights, MyLights::default());
        for (switch, thrown, start) in [
            (&mut now.master, made.master, unset.master),
            (&mut now.only_mine, made.only_mine, unset.only_mine),
            (&mut now.beacons, made.beacons, unset.beacons),
        ] {
            if thrown != start {
                *switch = thrown;
            }
        }
        now.lights.extend(made.lights);
        self.adopted = None;
        true
    }

    /// Lights for the session only (a demo scenario): neither they nor
    /// later changes are written to the account's file.
    pub fn set_session(&mut self, lights: MyLights) {
        self.session = true;
        self.lights = lights;
    }

    /// A light has a texture's id again: its item is looked for
    /// (`World::adopt_my_lights_items`).
    pub fn look_for_items_again(&mut self) {
        self.adopted = None;
    }

    /// Hands a change to the writer; called once a frame.
    pub fn save_changes(&mut self) {
        if self.session || self.unread.is_some() && !self.take_read() || self.lights == self.saved {
            return;
        }
        self.saved = self.lights.clone();
        if let Some(writer) = &self.writer {
            let _ = writer.send(self.saved.clone());
        }
    }
}

/// A follow light's position from its joint's world frame
/// (ASLightRig::updateTransform): the offset (distance forward, height up)
/// turned by the azimuth around the joint's up axis, then by the joint.
pub fn follow_position(joint_pos: Vec3, joint_rot: Quat, distance: f32, height: f32, azimuth_deg: f32) -> Vec3 {
    let offset = Quat::from_rotation_z(azimuth_deg.to_radians()) * Vec3::new(distance, 0.0, height);
    joint_pos + joint_rot * offset
}

/// An offset clamped to Â±`MAX_FIXED_OFFSET` per axis
/// (ASLightRig::setFixedOffset).
pub fn clamp_offset(offset: [f32; 3]) -> [f32; 3] {
    offset.map(|v| {
        if v.is_finite() {
            v.clamp(-MAX_FIXED_OFFSET, MAX_FIXED_OFFSET)
        } else {
            0.0
        }
    })
}

/// A fixed light's render-space position, the main region's corner at
/// `main_origin` (global metres): its base plus its clamped offset.
pub fn fixed_position(main_origin: (u32, u32), base: [f64; 3], offset: [f32; 3]) -> Vec3 {
    let o = clamp_offset(offset);
    let global = DVec3::from(base) + DVec3::new(o[0].into(), o[1].into(), o[2].into());
    Vec3::new(
        (global.x - f64::from(main_origin.0)) as f32,
        (global.y - f64::from(main_origin.1)) as f32,
        global.z as f32,
    )
}

/// A fixed placement at render-space `at` of the main region (`region`,
/// named `region_name` on `grid`, its corner at `origin`): the base takes
/// the global position and the offset starts at zero, as KStorm's "place
/// at camera" buttons set them (ASFloaterMyLights::placeSelectedAt).
pub fn fixed_at(region: u64, region_name: &str, grid: &str, origin: (u32, u32), at: Vec3) -> Placement {
    Placement::Fixed {
        region,
        region_name: region_name.to_owned(),
        grid: grid.to_owned(),
        base: [
            f64::from(origin.0) + f64::from(at.x),
            f64::from(origin.1) + f64::from(at.y),
            f64::from(at.z),
        ],
        offset: [0.0; 3],
    }
}

/// A fixed light is awake: its home region is loaded, under the same name
/// and on the same grid (ASLightRig::getHomeRegion; grid ids compared in
/// lower case, as KStorm does since OpenSim and Second Life builds spell
/// them differently).
pub fn home_loaded(region_name: &str, grid: &str, loaded_name: Option<&str>, current_grid: &str) -> bool {
    loaded_name == Some(region_name) && grid.eq_ignore_ascii_case(current_grid)
}

/// Where a spot points: ASLightRig::computeSpotRotation. The rotation's -Z
/// axis (a projector's direction, LLPipeline::setupSpotLight) points from
/// `position` at `target`, or at `fallback` when the target is missing or
/// sits on the light, and straight down when both do. The image stays
/// upright (its up axis follows world up, or world X when the beam is
/// within 0.99 of vertical); then the pitch turns it about its own X axis
/// and the yaw about its own Y axis, so the yaw stays level. A fixed aim
/// (`fixed`: compass heading and elevation, degrees) is the final
/// direction, with no yaw or pitch.
pub fn spot_rotation(
    position: Vec3,
    target: Option<Vec3>,
    fallback: Vec3,
    yaw_deg: f32,
    pitch_deg: f32,
    fixed: Option<(f32, f32)>,
) -> Quat {
    let forward = match fixed {
        Some((heading, elevation)) => {
            let (h, e) = (heading.to_radians(), elevation.to_radians());
            Vec3::new(h.sin() * e.cos(), h.cos() * e.cos(), e.sin())
        }
        None => target
            .map(|t| t - position)
            .filter(|f| f.length_squared() >= 1e-6)
            .unwrap_or(fallback - position),
    };
    let forward = if forward.length_squared() < 1e-6 {
        Vec3::NEG_Z
    } else {
        forward.normalize()
    };
    let up = if forward.dot(Vec3::Z).abs() > 0.99 { Vec3::X } else { Vec3::Z };
    let z = -forward;
    let x = up.cross(z).normalize();
    let y = z.cross(x);
    let base = Quat::from_mat3(&Mat3::from_cols(x, y, z)).normalize();
    if fixed.is_some() {
        return base;
    }
    // KStorm's LLQuaternion(pitch, X) * LLQuaternion(yaw, Y), applied
    // before `base` (LL quaternions compose left to right)
    let offset = Quat::from_rotation_y(yaw_deg.to_radians()) * Quat::from_rotation_x(pitch_deg.to_radians());
    (base * offset).normalize()
}

/// A spot's rotation with its image turned `roll_deg` about the beam:
/// counter-clockwise as seen from behind the light, the beam unchanged.
pub fn rolled(rotation: Quat, roll_deg: f32) -> Quat {
    (rotation * Quat::from_rotation_z(roll_deg.to_radians())).normalize()
}

/// The follow placement that puts a light at `at` (render space), around
/// a joint at `joint_pos` turned `joint_rot`: [`follow_position`] inverted.
/// The light's handles move it, and the window's sliders follow: distance
/// and height stop at the sliders' ends, the azimuth turns all the way.
/// Aurora's own: KStorm moves a light with its sliders only.
pub fn follow_from(joint_pos: Vec3, joint_rot: Quat, at: Vec3) -> (f32, f32, f32) {
    let local = joint_rot.inverse() * (at - joint_pos);
    let distance = local.truncate().length();
    let azimuth = if distance > 1e-4 {
        local.y.atan2(local.x).to_degrees().rem_euclid(360.0)
    } else {
        0.0
    };
    (
        distance.clamp(MIN_FOLLOW_DISTANCE, MAX_FOLLOW_DISTANCE),
        local.z.clamp(-MAX_FOLLOW_HEIGHT, MAX_FOLLOW_HEIGHT),
        azimuth.min(359.9),
    )
}

/// The window's ranges of a follow light. KStorm's are 3 m and Â±2 m
/// (floater_as_my_lights.xml); here they reach a fixed light's Â±10 m, so
/// that a fixed light made a follow light stays where it is.
pub const MIN_FOLLOW_DISTANCE: f32 = 0.05;
pub const MAX_FOLLOW_DISTANCE: f32 = 10.0;
pub const MAX_FOLLOW_HEIGHT: f32 = 10.0;
/// The joints a light made a follow light may take, the nearest one when
/// it followed none before (the window's aim joints).
pub const FOLLOW_JOINTS: [&str; 13] = [
    "mHead",
    "mNeck",
    "mChest",
    "mTorso",
    "mPelvis",
    "mShoulderLeft",
    "mShoulderRight",
    "mWristLeft",
    "mWristRight",
    "mKneeLeft",
    "mKneeRight",
    "mFootLeft",
    "mFootRight",
];

/// A fixed light moved by `delta` (metres): the offset takes the move
/// while it stays within Â±`MAX_FIXED_OFFSET`, and what goes past it moves
/// the base, so a drag never meets a wall and the sliders stay at their
/// end (decided for Aurora: KStorm moves a fixed light with its sliders
/// only).
pub fn fixed_moved(base: [f64; 3], offset: [f32; 3], delta: Vec3) -> ([f64; 3], [f32; 3]) {
    let mut base = base;
    let mut offset = clamp_offset(offset);
    for axis in 0..3 {
        let wanted = offset[axis] + delta[axis];
        let kept = wanted.clamp(-MAX_FIXED_OFFSET, MAX_FIXED_OFFSET);
        base[axis] += f64::from(wanted - kept);
        offset[axis] = kept;
    }
    (base, offset)
}

/// The aim offsets (yaw, pitch: degrees, within Â±90 as the window's
/// sliders) that turn a spot whose base rotation (no offset) is `base` to
/// point along `forward`: [`spot_rotation`]'s offset inverted. A spot
/// aimed at a joint keeps following it; its handles change the offsets.
pub fn aim_offsets(base: Quat, forward: Vec3) -> (f32, f32) {
    let Some(d) = (base.inverse() * forward).try_normalize() else {
        return (0.0, 0.0);
    };
    // offset * -Z = (-cos p sin y, sin p, -cos p cos y)
    let pitch = d.y.clamp(-1.0, 1.0).asin().to_degrees();
    let yaw = (-d.x).atan2(-d.z).to_degrees();
    (yaw.clamp(-90.0, 90.0), pitch.clamp(-90.0, 90.0))
}

/// A fixed aim's compass heading (degrees, 0..360 from north, clockwise)
/// and elevation (âˆ’90..90) for a direction: [`spot_rotation`]'s fixed aim
/// inverted.
pub fn heading_elevation(forward: Vec3) -> (f32, f32) {
    let Some(f) = forward.try_normalize() else {
        return (0.0, -90.0);
    };
    let elevation = f.z.clamp(-1.0, 1.0).asin().to_degrees();
    let heading = if f.truncate().length_squared() > 1e-8 {
        f.x.atan2(f.y).to_degrees().rem_euclid(360.0).min(359.9)
    } else {
        0.0
    };
    (heading, elevation)
}

/// A spot's field of view (radians) for a cone `across` metres wide on
/// each side at `along` metres from the light: the side handles of the
/// cone, within the window's 1..170 degrees.
pub fn fov_from(along: f32, across: f32) -> f32 {
    if along <= 1e-4 {
        return 170f32.to_radians();
    }
    (2.0 * (across.abs() / along).atan()).clamp(1f32.to_radians(), 170f32.to_radians())
}

/// The lights of a stored file. A file written before intensity and boost
/// became one value keeps its brightness: each light's boost (1..4) is
/// folded into its intensity (0..1) and dropped. A value this build does not
/// know costs that value only (`tolerant`).
pub fn from_stored(mut value: serde_json::Value) -> Option<crate::tolerant::Read<MyLights>> {
    if let Some(lights) = value.get_mut("lights").and_then(serde_json::Value::as_array_mut) {
        for light in lights.iter_mut().filter_map(serde_json::Value::as_object_mut) {
            let Some(boost) = light.remove("boost") else {
                continue;
            };
            let boost = boost.as_f64().filter(|b| b.is_finite()).unwrap_or(1.0).clamp(1.0, 4.0);
            let intensity = light
                .get("intensity")
                .and_then(serde_json::Value::as_f64)
                .filter(|i| i.is_finite())
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            light.insert("intensity".to_owned(), serde_json::Value::from(intensity * boost));
        }
    }
    crate::tolerant::from_value(value, FILE)
}

/// The account's file as a settings backup may hold it: a backup is carried
/// around and shared, so the asset ids of the textures stay out (AGENTS.md,
/// "Asset ids"). A spot finds its texture again by its item; one that has
/// none takes the default circle. Nothing when the file is not JSON.
pub fn for_backup(text: &str) -> Option<String> {
    let mut value: serde_json::Value = serde_json::from_str(text).ok()?;
    let lights = value.get_mut("lights").and_then(serde_json::Value::as_array_mut);
    for light in lights.into_iter().flatten() {
        for name in ["spot", "kept_spot"] {
            let Some(spot) = light.get_mut(name).and_then(serde_json::Value::as_object_mut) else {
                continue;
            };
            let ours = |texture: &serde_json::Value| {
                let id = texture.as_str().and_then(|id| Uuid::parse_str(id).ok());
                texture.is_null() || id.is_some_and(|id| crate::scene::spot_images::is_spot_image(&id))
            };
            if spot.get("texture").is_some_and(|texture| !ours(texture)) {
                spot.remove("texture");
            }
        }
    }
    serde_json::to_string_pretty(&value).ok()
}

/// The frame light's linear colour, premultiplied by its intensity: the
/// colour picker's sRGB made linear as a prim light's
/// (LLVOVolume::setLightSRGBColor), times its intensity and the 3.25 of
/// the PBR punctual intensity that `scene::lights` gives prim lights
/// (pipeline.cpp, multiPointLightF). Not clamped at a prim light's 1: from
/// `MIN_INTENSITY` (a negative light's colour is negative) to
/// `MAX_INTENSITY`.
pub fn linear_color(srgb: [f32; 3], intensity: f32) -> Vec3 {
    let linear = srgb.map(|c| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    let intensity = if intensity.is_finite() {
        intensity.clamp(MIN_INTENSITY, MAX_INTENSITY)
    } else {
        0.0
    };
    Vec3::from(linear) * intensity * 3.25
}

/// A light's reach and falloff in the frame: a prim light's, 1.5 times its
/// radius (0.1 to 30 m) and half its falloff (pipeline.cpp:
/// getLightRadius() * 1.5, DEFERRED_LIGHT_FALLOFF).
pub fn reach_and_falloff(radius: f32, falloff: f32) -> (f32, f32) {
    ((radius * 1.5).clamp(0.1, 30.0), falloff * 0.5)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world::World;
    use aurora_net::inventory::InvItem;

    fn world() -> World {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        world.agent_id = Uuid::from_u128(1);
        world.inventory.owner = world.agent_id;
        world
    }

    /// An object of ours says the RLVa command `text`.
    pub(crate) fn hold_scene_light(world: &mut World, text: &str) {
        use aurora_net::{ChatMessage, ChatSourceType, ChatType};
        world.rlva.configure(true);
        assert!(world.rlva.receive(&ChatMessage {
            from_name: "Collar".into(),
            source_id: Uuid::from_u128(0xc0),
            owner_id: world.agent_id,
            source_type: ChatSourceType::Object,
            chat_type: ChatType::OwnerSay,
            region: None,
            position: Vec3::ZERO,
            message: text.into(),
        }));
    }

    fn give(world: &mut World, item: u128, asset: u128, owner_mask: u32) -> Uuid {
        let id = Uuid::from_u128(item);
        let owner = world.agent_id;
        world.inventory.items.insert(
            id,
            InvItem {
                id,
                owner,
                asset_id: Uuid::from_u128(asset),
                owner_mask,
                ..Default::default()
            },
        );
        world.inventory.generation += 1;
        id
    }

    fn trash(id: Uuid) -> crate::world::inventory::Folder {
        crate::world::inventory::Folder {
            info: aurora_net::inventory::InvFolder {
                id,
                type_default: FT_TRASH,
                ..Default::default()
            },
            state: crate::world::inventory::FetchState::Fetched,
            children: Vec::new(),
            items: Vec::new(),
            library: false,
        }
    }

    /// A spot that projects `texture`, saved by its id.
    fn old_light(texture: u128) -> MyLight {
        let mut spot = Spot::default();
        spot.show_texture(Some(Uuid::from_u128(texture)));
        MyLight {
            spot: Some(spot),
            ..MyLight::default()
        }
    }

    /// @setenv and @setsphere put My Lights out, Only My Lights with them,
    /// and nothing of the lights changes: they are back after the hold.
    #[test]
    fn rlva_holds_the_lights_and_changes_nothing_of_them() {
        for hold in ["setenv", "setsphere"] {
            let mut world = world();
            world.my_lights.lights.only_mine = true;
            world.my_lights.lights.lights = vec![MyLight::default()];
            let before = world.my_lights.lights.clone();
            let free = world.my_lights_reflected();
            assert!(world.my_lights_shine() && free.lit && free.only);
            hold_scene_light(&mut world, &format!("@{hold}=n"));
            assert!(!world.my_lights_shine(), "{hold}");
            assert_eq!(world.my_lights_reflected(), Reflected::default(), "{hold}");
            assert_eq!(world.my_lights.lights, before);
            hold_scene_light(&mut world, &format!("@{hold}=y"));
            assert_eq!(world.my_lights_reflected(), free, "{hold}");
        }
    }

    /// Once when the last light goes out or Only My Lights changes, not when
    /// a light comes on, one of two goes out, or a light changes.
    #[test]
    fn the_reflections_are_drawn_again_when_the_lights_go_out() {
        let mut world = world();
        let mut seen = world.my_lights_reflected();
        let mut stale = |world: &World| {
            let now = world.my_lights_reflected();
            std::mem::replace(&mut seen, now).stale(now)
        };
        // (and one asleep in a region not loaded, which lights nothing here)
        let away = MyLight {
            placement: fixed_at(7, "Home", "", (256_000, 256_000), Vec3::ZERO),
            ..MyLight::default()
        };
        world.my_lights.lights.lights = vec![MyLight::default(), MyLight::default(), away];
        assert!(!stale(&world), "they come on");
        world.my_lights.lights.lights[0].intensity = 0.3;
        assert!(!stale(&world), "a slider");
        world.my_lights.lights.lights[0].on = false;
        assert!(!stale(&world), "one of two");
        world.my_lights.lights.lights[1].on = false;
        assert!(stale(&world), "the last one");
        assert!(!stale(&world), "once");
        world.my_lights.lights.lights[1].on = true;
        assert!(!stale(&world));
        world.my_lights.lights.master = false;
        assert!(stale(&world), "the switch of them all");
        world.my_lights.lights.master = true;
        assert!(!stale(&world));
        for only in [true, false] {
            world.my_lights.lights.only_mine = only;
            assert!(stale(&world), "only mine: {only}");
            assert!(!stale(&world), "once");
        }
        hold_scene_light(&mut world, "@setenv=n");
        assert!(stale(&world), "RLVa");
        assert!(!stale(&world), "once");
    }

    /// A texture is projected with the right to copy its item, asked each
    /// time; the default circle otherwise. Built-in images need no item.
    #[test]
    fn a_spot_projects_what_may_be_copied_now() {
        use crate::scene::spot_images::{DEFAULT, IMAGES};
        let mut world = world();
        let mut spot = Spot::default();
        assert_eq!(world.spot_image(&spot), SpotImageNow::Image(DEFAULT));
        for image in &IMAGES {
            spot.show_texture(Some(image.id));
            assert_eq!(world.spot_image(&spot), SpotImageNow::Image(image.id));
        }
        spot.show_texture(None);
        assert_eq!(world.spot_image(&spot), SpotImageNow::White);
        let item = give(&mut world, 0x11, 0x21, actions::COPY);
        spot.show_item(item, Uuid::from_u128(0x21));
        assert_eq!(world.spot_image(&spot), SpotImageNow::Image(Uuid::from_u128(0x21)));
        // not there yet, then known not to be there
        world.inventory.items.clear();
        assert_eq!(world.spot_image(&spot), SpotImageNow::Waiting);
        world.inventory.background_idle = true;
        assert_eq!(world.spot_image(&spot), SpotImageNow::Refused);
        give(&mut world, 0x11, 0x21, actions::TRANSFER);
        assert_eq!(world.spot_image(&spot), SpotImageNow::Refused, "no copy");
        assert_eq!(SpotImageNow::Refused.drawn(), DEFAULT);
        spot.show_texture(Some(Uuid::from_u128(0x21)));
        assert_eq!(world.spot_image(&spot), SpotImageNow::Refused, "saved by its id");
    }

    /// A light saved with a texture's id takes the item once the inventory is
    /// read, a spot switched off too; without one its id stays, and an item
    /// that comes later is found.
    #[test]
    fn lights_saved_with_a_texture_find_its_item() {
        let mut world = world();
        let mut off = old_light(0x21);
        off.set_spot(false);
        world.my_lights.lights.lights = vec![old_light(0x21), old_light(0x22), off, MyLight::default()];
        let saved = world.my_lights.lights.clone();
        give(&mut world, 0x10, 0x21, actions::TRANSFER);
        give(&mut world, 0x12, 0x21, actions::FULL);
        let first = give(&mut world, 0x11, 0x21, actions::COPY);
        give(&mut world, 0x13, 0x22, actions::TRANSFER);
        world.adopt_my_lights_items();
        assert_eq!(world.my_lights.lights, saved, "the inventory is still being read");
        world.inventory.background_idle = true;
        world.adopt_my_lights_items();
        let lights = &world.my_lights.lights.lights;
        for spot in [&lights[0].spot, &lights[2].kept_spot] {
            let spot = spot.as_ref().expect("a spot");
            assert_eq!((spot.texture, spot.texture_item), (Some(Uuid::from_u128(0x21)), Some(first)));
        }
        assert_eq!(lights[1], saved.lights[1], "no copy: the id stays");
        assert_eq!(lights[3], saved.lights[3]);
        // from a backup, which has no texture ids: its item gives it back
        let restored = world.my_lights.lights.lights[0].spot.as_mut().expect("a spot");
        restored.texture = Some(crate::scene::spot_images::DEFAULT);
        world.my_lights.adopted = None;
        world.adopt_my_lights_items();
        let spot = world.my_lights.lights.lights[0].spot.as_ref().expect("a spot");
        assert_eq!((spot.texture, spot.texture_item), (Some(Uuid::from_u128(0x21)), Some(first)));
        // one in the Trash is left there
        let bin = Uuid::from_u128(0x40);
        world.inventory.folders.insert(bin, trash(bin));
        let binned = give(&mut world, 0x09, 0x22, actions::COPY);
        world.inventory.items.get_mut(&binned).expect("given").parent = bin;
        world.inventory.generation += 1;
        world.adopt_my_lights_items();
        assert_eq!(world.my_lights.lights.lights[1], saved.lights[1], "the id stays");
        let later = give(&mut world, 0x14, 0x22, actions::COPY);
        world.adopt_my_lights_items();
        let spot = world.my_lights.lights.lights[1].spot.as_ref().expect("a spot");
        assert_eq!(spot.texture_item, Some(later));
        // its item deleted: another one of the same texture takes its place,
        // and without another the light keeps what it knows
        for next in [Some(0x12), None] {
            let gone = world.my_lights.lights.lights[0]
                .spot
                .as_ref()
                .and_then(|s| s.texture_item)
                .expect("an item");
            world.inventory.items.remove(&gone);
            world.inventory.generation += 1;
            world.adopt_my_lights_items();
            let spot = world.my_lights.lights.lights[0].spot.clone().expect("a spot");
            assert_eq!(spot.texture, Some(Uuid::from_u128(0x21)));
            assert_eq!(spot.texture_item, Some(next.map_or(gone, Uuid::from_u128)));
            assert_eq!(world.spot_image(&spot) == SpotImageNow::Refused, next.is_none());
        }
    }

    /// The file: a light saved before items reads as it was, and one with an
    /// item comes back with it.
    #[test]
    fn the_saved_spots_keep_their_texture_or_their_item() {
        let id = Uuid::from_u128(0x21);
        let json = format!(r#"{{"lights":[{{"spot":{{"texture":"{id}"}}}}]}}"#);
        let read: MyLights = serde_json::from_str(&json).expect("deserialize");
        let spot = read.lights[0].spot.clone().expect("a spot");
        assert_eq!((spot.texture, spot.texture_item), (Some(id), None));
        let again = serde_json::to_string(&read).expect("serialize");
        assert!(again.contains(&id.to_string()) && !again.contains("texture_item"));
        let mut item = spot;
        item.show_item(Uuid::from_u128(0x11), id);
        let json = serde_json::to_string(&item).expect("serialize");
        assert_eq!(serde_json::from_str::<Spot>(&json).expect("deserialize"), item);
    }

    /// An own folder with an account's file of one light, "Key".
    fn stored() -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("aurora-my-lights-{}", Uuid::new_v4()));
        let path = dir.join(FILE);
        write(&path, &set_of(&["Key"]), &Aside::default()).expect("a file");
        (dir, path)
    }

    /// The offline demo's region, with us in it.
    fn here() -> World {
        let mut world = world();
        for event in crate::demo::events() {
            world.apply(event);
        }
        world
    }

    fn set_of(names: &[&str]) -> MyLights {
        let light = |name: &&str| MyLight {
            name: (*name).to_owned(),
            ..MyLight::default()
        };
        MyLights {
            lights: names.iter().map(light).collect(),
            ..MyLights::default()
        }
    }

    fn names(path: &std::path::Path) -> Vec<String> {
        let bytes = std::fs::read(path).expect("the file");
        let set: MyLights = serde_json::from_slice(&bytes).expect("lights");
        set.lights.into_iter().map(|l| l.name).collect()
    }

    /// A virus scanner or a backup holds the file at login: it is not taken
    /// for an empty one, and what is made meanwhile joins its lights.
    #[cfg(windows)]
    #[test]
    fn a_file_held_at_login_keeps_its_lights() {
        use std::os::windows::fs::OpenOptionsExt;
        let (dir, path) = stored();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).expect("held");
        let mut store = Store::load(&path);
        store.lights.lights.extend(set_of(&["Rim"]).lights);
        store.lights.only_mine = true;
        store.save_changes();
        drop(held);
        drop(store);
        assert_eq!(names(&path), ["Key", "Rim"]);
        assert!(
            read(&path, &Aside::default()).expect("read").only_mine,
            "a switch thrown meanwhile stays"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Of a newer build's file, only what is not understood is left out, and
    /// the file is kept aside.
    #[test]
    fn a_value_not_known_costs_no_other_light() {
        let (dir, path) = stored();
        let text = r#"{"only_mine": "sometimes", "lights": [
            {"name": "Key", "placement": {"kind": "orbit", "speed": 2}},
            {"name": "Rim", "radius": 7.0},
            {"name": "Fill", "color": "warm", "falloff": 2.0}]}"#;
        std::fs::write(&path, text).expect("written");
        let store = Store::load(&path);
        let read: Vec<_> = store.lights.lights.iter().map(|l| (l.name.as_str(), l.radius, l.falloff)).collect();
        assert_eq!(read, [("Key", 5.0, 1.0), ("Rim", 7.0, 1.0), ("Fill", 5.0, 2.0)]);
        let aside = std::fs::read_to_string(crate::tolerant::backup_path(&path)).expect("kept aside");
        assert_eq!(aside, text);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// While no copy of such a file can be made, nothing is saved over it;
    /// the lights understood are there all the same.
    #[test]
    fn a_file_not_understood_stays_until_its_copy_stands() {
        let (dir, path) = stored();
        let text = r#"{"lights": [{"name": "Key", "radius": "far"}]}"#;
        std::fs::write(&path, text).expect("written");
        let aside = crate::tolerant::backup_path(&path);
        std::fs::create_dir(&aside).expect("a folder in the copy's place");
        let mut store = Store::load(&path);
        assert_eq!(store.lights.lights.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Key"]);
        store.lights.lights.extend(set_of(&["Rim"]).lights);
        store.save_changes();
        std::thread::sleep(SAVE_SETTLE * 3);
        assert_eq!(std::fs::read_to_string(&path).expect("there"), text);
        std::fs::remove_dir(&aside).expect("removed");
        drop(store);
        assert_eq!(std::fs::read_to_string(&aside).expect("kept aside"), text);
        assert_eq!(names(&path), ["Key", "Rim"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A refused save stays owed, and is written at the latest when the
    /// viewer closes or the account logs out.
    #[test]
    fn a_refused_save_is_made_at_the_end() {
        let dir = std::env::temp_dir().join(format!("aurora-my-lights-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let account = dir.join("account");
        let path = account.join(FILE);
        let mut store = Store::load(&path);
        // a file stands where the account's folder should be
        std::fs::write(&account, "in the way").expect("written");
        store.lights = set_of(&["Key"]);
        store.save_changes();
        std::thread::sleep(SAVE_SETTLE * 3);
        std::fs::remove_file(&account).expect("removed");
        drop(store);
        assert_eq!(names(&path), ["Key"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// In the first moments of a region its name, and on OpenSim its grid,
    /// are not known: a light fixed there then is awake for good, and one
    /// saved there is never "away".
    #[test]
    fn a_light_fixed_before_the_region_is_known_stays_and_is_not_away() {
        use Whereabouts::{Away, Here, Unknown};
        let mut world = here();
        let main = world.main_region.expect("a region");
        let origin = world.main_origin().expect("its place");
        let name = world.regions[&main].name.clone();
        let fixed = |region: u64, name: &str, grid: &str| MyLight {
            placement: fixed_at(region, name, grid, origin, Vec3::ONE),
            ..MyLight::default()
        };
        let places = |world: &World| -> Vec<Whereabouts> {
            world
                .my_lights
                .lights
                .lights
                .iter()
                .map(|l| world.my_light_whereabouts(l))
                .collect()
        };
        let set_name = |world: &mut World, name: &str| world.regions.get_mut(&main).expect("the region").name = name.to_owned();

        // Second Life: no grid is ever told
        assert_eq!(world.home_grid, None);
        world.my_lights.lights.lights = vec![fixed(main, &name, ""), fixed(main, "", ""), fixed(7, "Elsewhere", "")];
        set_name(&mut world, "");
        world.settle_my_lights_homes();
        assert_eq!(places(&world), [Unknown, Unknown, Away]);
        set_name(&mut world, &name);
        world.settle_my_lights_homes();
        assert_eq!(places(&world), [Here, Here, Away]);
        // between two regions nothing is known at all
        world.main_region = None;
        assert_eq!(places(&world), [Unknown; 3]);
        world.main_region = Some(main);

        // OpenSim, whose region tells it, or never does
        world.home_grid = Some("grid.example:8002".to_owned());
        let home = world.home_grid.clone().expect("a grid");
        world.regions.get_mut(&main).expect("the region").lsl_syntax_id = None;
        world.my_lights.lights.lights = vec![
            fixed(main, &name, ""),
            fixed(main, &name, &home),
            fixed(7, "Elsewhere", &home),
            fixed(main, &name, "other.example"),
        ];
        world.settle_my_lights_homes();
        assert_eq!(places(&world), [Here, Unknown, Away, Unknown]);
        // the main region's grid is not that of a light in another one
        let next = main + (256 << 32);
        let mut neighbour = here().regions.remove(&main).expect("a region");
        (neighbour.handle, neighbour.name, neighbour.lsl_syntax_id) = (next, "Next".to_owned(), Some(Uuid::from_u128(3)));
        world.regions.insert(next, neighbour);
        world.main_region = Some(next);
        world.settle_my_lights_homes();
        let grid = |world: &World| match &world.my_lights.lights.lights[0].placement {
            Placement::Fixed { grid, .. } => grid.clone(),
            Placement::Follow { .. } => panic!("it is fixed"),
        };
        assert_eq!(grid(&world), "");
        world.main_region = Some(main);
        world.regions.get_mut(&main).expect("the region").lsl_syntax_id = Some(Uuid::from_u128(3));
        world.settle_my_lights_homes();
        assert_eq!(grid(&world), home);
        assert_eq!(places(&world), [Here, Here, Away, Away]);
        let awake: Vec<bool> = world.my_lights.lights.lights.iter().map(|l| world.my_light_awake(l)).collect();
        assert_eq!(awake, [true, true, false, false]);
    }

    #[test]
    fn showloc_hides_the_region_of_a_light_here() {
        let mut world = here();
        let main = world.main_region.expect("a region");
        let name = world.regions[&main].name.clone();
        assert_eq!(world.my_light_region(&name), name);
        hold_scene_light(&mut world, "@showloc=n");
        assert_eq!(world.my_light_region(&name), aurora_i18n::tr!("rlva-hidden-region"));
        assert_eq!(world.my_light_region("Far Away"), "Far Away");
    }

    /// A backup may be given away: no asset id of a texture is in it, and
    /// each spot has its item still.
    #[test]
    fn a_backup_holds_no_texture_of_the_lights() {
        let (asset, item, old) = (Uuid::from_u128(0xa55e7), Uuid::from_u128(0x17e3), Uuid::from_u128(0x01d));
        let mut spot = Spot::default();
        spot.show_item(item, asset);
        let mut set = set_of(&["Key", "Rim", "Fill"]);
        set.lights[0].spot = Some(spot.clone());
        set.lights[1].kept_spot = Some(spot);
        set.lights[2].spot = old_light(0x01d).spot;
        let text = for_backup(&serde_json::to_string(&set).expect("serialize")).expect("a backup");
        assert!(!text.contains(&asset.to_string()) && !text.contains(&old.to_string()), "{text}");
        let back = from_stored(serde_json::from_str(&text).expect("JSON")).expect("lights");
        assert!(!back.repaired());
        let spots: Vec<_> = back
            .value
            .lights
            .iter()
            .map(|l| l.spot.as_ref().or(l.kept_spot.as_ref()).expect("a spot"))
            .collect();
        assert_eq!([0, 1, 2].map(|n| spots[n].texture_item), [Some(item), Some(item), None]);
        assert_eq!(spots[2].texture, Some(crate::scene::spot_images::DEFAULT));
        // a built-in image and plain white stay as they are
        let mut plain = set_of(&["Key", "Rim"]);
        plain.lights[0].spot = Some(Spot::default());
        plain.lights[1].spot = Some(Spot {
            texture: None,
            ..Spot::default()
        });
        let text = for_backup(&serde_json::to_string(&plain).expect("serialize")).expect("a backup");
        assert_eq!(
            from_stored(serde_json::from_str(&text).expect("JSON")).expect("lights").value,
            plain
        );
        assert_eq!(for_backup("not JSON"), None);
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        a.distance(b) < 1e-4
    }

    /// Positions some hundred metres out, through f64 and back.
    fn near(a: Vec3, b: Vec3) -> bool {
        a.distance(b) < 1e-3
    }

    fn dir(q: Quat) -> Vec3 {
        q * Vec3::NEG_Z
    }

    #[test]
    fn a_new_light_casts_shadows_and_keeps_its_choice_switched_off() {
        let mut light = MyLight::default();
        assert!(light.cast_shadows);
        light.cast_shadows = false;
        light.on = false;
        light.on = true;
        assert!(!light.cast_shadows);
        // a light saved before the switch existed casts shadows
        let saved: MyLight = serde_json::from_str(r#"{"name":"Old"}"#).expect("a saved light");
        assert!(saved.cast_shadows);
    }

    #[test]
    fn a_follow_light_sits_in_front_of_its_joint() {
        let p = follow_position(Vec3::new(1.0, 2.0, 3.0), Quat::IDENTITY, 0.5, 0.2, 0.0);
        assert!(close(p, Vec3::new(1.5, 2.0, 3.2)));
    }

    #[test]
    fn the_azimuth_turns_a_follow_light_around_the_joint_up_axis() {
        // 90 degrees: from the front (+X) to the avatar's left (+Y)
        let p = follow_position(Vec3::ZERO, Quat::IDENTITY, 1.0, 0.0, 90.0);
        assert!(close(p, Vec3::Y));
    }

    #[test]
    fn a_follow_light_turns_with_the_avatar() {
        // an avatar facing north (+Y): its front light is north of it
        let facing_north = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let p = follow_position(Vec3::ZERO, facing_north, 1.0, 0.5, 0.0);
        assert!(close(p, Vec3::new(0.0, 1.0, 0.5)));
    }

    #[test]
    fn a_fixed_light_is_placed_relative_to_the_main_region() {
        let base = [256_010.0, 512_020.0, 30.0];
        // in the main region
        assert!(close(
            fixed_position((256_000, 512_000), base, [0.0; 3]),
            Vec3::new(10.0, 20.0, 30.0)
        ));
        // seen from the region to the east: west of its corner
        assert!(close(
            fixed_position((256_256, 512_000), base, [1.0, 0.0, 0.0]),
            Vec3::new(-245.0, 20.0, 30.0)
        ));
    }

    #[test]
    fn a_fixed_offset_is_clamped_to_ten_metres() {
        assert_eq!(clamp_offset([12.0, -30.0, 4.0]), [10.0, -10.0, 4.0]);
        assert_eq!(clamp_offset([f32::NAN, f32::INFINITY, 0.0]), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_fixed_light_keeps_its_place_in_the_world_whatever_region_the_avatar_is_in() {
        // fixed in a region, then seen from its eastern neighbour after a
        // teleport: the same place in the world, 256 m further west
        let at = Vec3::new(40.0, 200.0, 25.0);
        let Placement::Fixed { base, offset, .. } = fixed_at(1, "Plaza", "agni", (256_000, 256_000), at) else {
            panic!("a fixed placement")
        };
        assert!(close(fixed_position((256_000, 256_000), base, offset), at));
        assert!(close(
            fixed_position((256_256, 256_000), base, offset),
            at - Vec3::new(256.0, 0.0, 0.0)
        ));
        // and back home, unchanged
        assert!(close(fixed_position((256_000, 256_000), base, offset), at));
    }

    #[test]
    fn a_fixed_light_sleeps_while_its_home_region_is_not_loaded() {
        assert!(home_loaded("Plaza", "agni", Some("Plaza"), "Agni"));
        assert!(!home_loaded("Plaza", "agni", None, "agni"));
        assert!(!home_loaded("Plaza", "agni", Some("Other"), "agni"));
        assert!(!home_loaded("Plaza", "agni", Some("Plaza"), "aditi"));
    }

    #[test]
    fn a_spot_aims_at_its_joint() {
        let q = spot_rotation(Vec3::new(2.0, 0.0, 1.5), Some(Vec3::new(0.0, 0.0, 1.5)), Vec3::ZERO, 0.0, 0.0, None);
        assert!(close(dir(q), Vec3::NEG_X));
        // the image stays upright: its up axis is world up
        assert!(close(q * Vec3::Y, Vec3::Z));
    }

    #[test]
    fn a_spot_falls_back_to_the_avatar_when_its_joint_is_missing_or_on_it() {
        let fallback = Vec3::new(0.0, 3.0, 0.0);
        let q = spot_rotation(Vec3::ZERO, None, fallback, 0.0, 0.0, None);
        assert!(close(dir(q), Vec3::Y));
        let q = spot_rotation(Vec3::ZERO, Some(Vec3::ZERO), fallback, 0.0, 0.0, None);
        assert!(close(dir(q), Vec3::Y));
    }

    #[test]
    fn a_spot_on_its_target_points_down() {
        let q = spot_rotation(Vec3::ONE, Some(Vec3::ONE), Vec3::ONE, 0.0, 0.0, None);
        assert!(close(dir(q), Vec3::NEG_Z));
    }

    #[test]
    fn a_vertical_spot_takes_world_x_as_its_up_axis() {
        let q = spot_rotation(Vec3::new(0.0, 0.0, 5.0), Some(Vec3::ZERO), Vec3::ZERO, 0.0, 0.0, None);
        assert!(close(dir(q), Vec3::NEG_Z));
        assert!(q.is_finite());
        assert!(close(q * Vec3::Y, Vec3::X));
    }

    #[test]
    fn positive_yaw_turns_the_aim_left_and_pitch_up() {
        // a spot south of its target aims north; its left is west
        let at = Some(Vec3::new(0.0, 5.0, 0.0));
        let q = spot_rotation(Vec3::ZERO, at, Vec3::ZERO, 90.0, 0.0, None);
        assert!(close(dir(q), Vec3::NEG_X));
        let q = spot_rotation(Vec3::ZERO, at, Vec3::ZERO, 0.0, 90.0, None);
        assert!(close(dir(q), Vec3::Z));
        // the yaw stays level with the horizon once pitched
        let q = spot_rotation(Vec3::ZERO, at, Vec3::ZERO, 90.0, 30.0, None);
        let d = dir(q);
        assert!((d.z - 30f32.to_radians().sin()).abs() < 1e-4, "{d:?}");
        assert!(d.x < 0.0 && d.y.abs() < 1e-4, "{d:?}");
    }

    #[test]
    fn a_fixed_aim_follows_its_compass_heading() {
        // east, level; yaw and pitch do not apply
        let q = spot_rotation(Vec3::ZERO, Some(Vec3::Y), Vec3::ZERO, 45.0, 10.0, Some((90.0, 0.0)));
        assert!(close(dir(q), Vec3::X));
        let q = spot_rotation(Vec3::ZERO, None, Vec3::ZERO, 0.0, 0.0, Some((0.0, -90.0)));
        assert!(close(dir(q), Vec3::NEG_Z));
    }

    #[test]
    fn a_spot_keeps_its_fixed_aim_whatever_its_placement() {
        let mut light = MyLight {
            spot: Some(Spot {
                aim_fixed: true,
                aim_heading: 30.0,
                ..Spot::default()
            }),
            ..MyLight::default()
        };
        assert_eq!(light.fixed_aim(), Some((30.0, -90.0)));
        light.make_fixed(0, "Plaza", "agni", (256_000, 256_000), Vec3::new(10.0, 20.0, 30.0));
        assert_eq!(light.fixed_aim(), Some((30.0, -90.0)));
        light.spot.as_mut().expect("a spot").aim_fixed = false;
        assert_eq!(light.fixed_aim(), None);
    }

    #[test]
    fn a_roll_turns_the_image_and_leaves_the_beam() {
        let q = spot_rotation(Vec3::new(2.0, 0.0, 1.5), Some(Vec3::new(0.0, 0.0, 1.5)), Vec3::ZERO, 0.0, 0.0, None);
        let r = rolled(q, 90.0);
        assert!(close(dir(r), dir(q)));
        // the image's up axis turns to where its left was
        assert!(close(r * Vec3::Y, q * Vec3::NEG_X));
        assert!(close(dir(rolled(q, 180.0)), dir(q)));
        assert!(close(rolled(q, 0.0) * Vec3::Y, q * Vec3::Y));
    }

    #[test]
    fn a_spot_turned_off_and_on_again_finds_its_settings() {
        let spot = Spot {
            aim_joint: "mHead".into(),
            aim_yaw: 25.0,
            fov: 0.5,
            texture: Some(Uuid::from_u128(7)),
            ..Spot::default()
        };
        let mut light = MyLight {
            spot: Some(spot.clone()),
            ..MyLight::default()
        };
        light.set_spot(false);
        assert_eq!(light.spot, None);
        light.set_spot(true);
        assert_eq!(light.spot, Some(spot));
        assert_eq!(light.kept_spot, None);
        // a light never a spot starts with the default one
        let mut plain = MyLight::default();
        plain.set_spot(true);
        assert_eq!(plain.spot, Some(Spot::default()));
    }

    fn joints() -> Vec<(&'static str, Vec3, Quat)> {
        vec![
            ("mChest", Vec3::new(100.0, 100.0, 21.4), Quat::from_rotation_z(0.7)),
            ("mHead", Vec3::new(100.0, 100.0, 22.0), Quat::from_rotation_z(0.7)),
            ("mFootLeft", Vec3::new(100.1, 100.0, 20.1), Quat::from_rotation_z(0.2)),
        ]
    }

    fn position(light: &MyLight, joints: &[(&str, Vec3, Quat)]) -> Vec3 {
        match &light.placement {
            Placement::Follow {
                joint,
                distance,
                height,
                azimuth,
            } => {
                let (_, at, turn) = joints.iter().find(|j| j.0 == joint).expect("its joint");
                follow_position(*at, *turn, *distance, *height, *azimuth)
            }
            Placement::Fixed { base, offset, .. } => fixed_position((256_000, 256_000), *base, *offset),
        }
    }

    #[test]
    fn switching_follow_and_fixed_keeps_the_light_where_it_is() {
        let joints = joints();
        let mut light = MyLight {
            placement: Placement::Follow {
                joint: "mHead".into(),
                distance: 1.2,
                height: 0.3,
                azimuth: 40.0,
            },
            intensity: 2.5,
            radius: 7.0,
            ..MyLight::default()
        };
        let before = position(&light, &joints);
        light.make_fixed(0, "Plaza", "agni", (256_000, 256_000), before);
        let Placement::Fixed { offset, .. } = light.placement else {
            panic!("a fixed light")
        };
        assert_eq!(offset, [0.0; 3]);
        assert!(near(position(&light, &joints), before));
        assert_eq!(light.follow_joint.as_deref(), Some("mHead"));
        // back to following: the same joint, the same place
        light.make_follow(Some(before), &joints);
        assert!(matches!(&light.placement, Placement::Follow { joint, .. } if joint == "mHead"));
        assert!(near(position(&light, &joints), before));
        assert_eq!((light.intensity, light.radius), (2.5, 7.0));
    }

    #[test]
    fn a_light_fixed_from_the_start_follows_the_joint_nearest_to_it() {
        let joints = joints();
        let mut light = MyLight::default();
        let at = Vec3::new(100.5, 100.2, 20.3);
        light.make_fixed(0, "Plaza", "agni", (256_000, 256_000), at);
        light.follow_joint = None;
        light.make_follow(Some(at), &joints);
        assert!(matches!(&light.placement, Placement::Follow { joint, .. } if joint == "mFootLeft"));
        assert!(near(position(&light, &joints), at));
        // 9 m away still reaches; away from its region, it takes the default place
        let far = Vec3::new(108.0, 104.0, 21.4);
        light.make_fixed(0, "Plaza", "agni", (256_000, 256_000), far);
        light.make_follow(Some(far), &joints);
        assert!(near(position(&light, &joints), far));
        light.make_fixed(0, "Plaza", "agni", (256_000, 256_000), far);
        light.make_follow(None, &joints);
        assert!(matches!(
            light.placement,
            Placement::Follow {
                distance: 0.5,
                height: 0.0,
                azimuth: 0.0,
                ..
            }
        ));
    }

    #[test]
    fn the_colour_matches_a_prim_light_and_the_intensity_goes_beyond_it() {
        let white = linear_color([1.0; 3], 1.0);
        assert!(close(white, Vec3::splat(3.25)));
        // mid grey in sRGB is about 0.214 linear
        let grey = linear_color([0.5; 3], 1.0);
        assert!((grey.x / 3.25 - 0.214).abs() < 1e-3);
        assert!(close(linear_color([1.0; 3], 2.0), Vec3::splat(6.5)));
        // the intensity stays within -1 to 4; below 0 the colour is negative
        assert!(close(linear_color([1.0; 3], 9.0), Vec3::splat(13.0)));
        assert!(close(linear_color([1.0; 3], -1.0), Vec3::splat(-3.25)));
        assert!(close(linear_color([1.0; 3], -0.5), Vec3::splat(-1.625)));
        assert!(close(linear_color([1.0; 3], -9.0), Vec3::splat(-3.25)));
        assert!(close(linear_color([1.0; 3], f32::NAN), Vec3::ZERO));
    }

    #[test]
    fn a_light_moved_by_its_handles_comes_back_as_its_follow_values() {
        let joint = Vec3::new(10.0, 20.0, 1.5);
        let turn = Quat::from_rotation_z(0.7);
        for (d, h, a) in [(0.5, 0.0, 0.0), (1.2, -0.4, 90.0), (2.0, 1.5, 200.0), (0.3, 0.2, 359.0)] {
            let at = follow_position(joint, turn, d, h, a);
            let (d2, h2, a2) = follow_from(joint, turn, at);
            assert!(
                (d2 - d).abs() < 1e-4 && (h2 - h).abs() < 1e-4 && (a2 - a).abs() < 1e-3,
                "{d} {h} {a}"
            );
        }
        // past the sliders' ends: distance and height stop there
        let far = follow_position(joint, turn, 15.0, 12.0, 45.0);
        let (d, h, _) = follow_from(joint, turn, far);
        assert_eq!((d, h), (MAX_FOLLOW_DISTANCE, MAX_FOLLOW_HEIGHT));
        assert_eq!(follow_from(joint, turn, joint), (MIN_FOLLOW_DISTANCE, 0.0, 0.0));
    }

    #[test]
    fn a_fixed_light_moved_past_its_offsets_moves_its_base() {
        let base = [256_100.0, 256_200.0, 30.0];
        let (b, o) = fixed_moved(base, [2.0, 0.0, 9.0], Vec3::new(3.0, -4.0, 5.0));
        assert_eq!(o, [5.0, -4.0, 10.0]);
        assert_eq!(b, [256_100.0, 256_200.0, 34.0]);
        // the light is where the move puts it
        let before = fixed_position((256_000, 256_000), base, [2.0, 0.0, 9.0]);
        let after = fixed_position((256_000, 256_000), b, o);
        assert!(close(after - before, Vec3::new(3.0, -4.0, 5.0)));
    }

    #[test]
    fn a_spot_turned_by_its_handles_comes_back_as_its_aim_values() {
        let position = Vec3::new(1.0, 2.0, 3.0);
        let target = Some(Vec3::new(4.0, 6.0, 2.0));
        let base = spot_rotation(position, target, Vec3::ZERO, 0.0, 0.0, None);
        for (yaw, pitch) in [(0.0, 0.0), (30.0, -20.0), (-75.0, 60.0)] {
            let turned = spot_rotation(position, target, Vec3::ZERO, yaw, pitch, None);
            let (y2, p2) = aim_offsets(base, turned * Vec3::NEG_Z);
            assert!((y2 - yaw).abs() < 1e-3 && (p2 - pitch).abs() < 1e-3, "{yaw} {pitch}: {y2} {p2}");
        }
        for (heading, elevation) in [(0.0, 0.0), (90.0, -30.0), (250.0, 45.0)] {
            let fixed = spot_rotation(position, None, Vec3::ZERO, 0.0, 0.0, Some((heading, elevation)));
            let (h2, e2) = heading_elevation(fixed * Vec3::NEG_Z);
            assert!(
                (h2 - heading).abs() < 1e-3 && (e2 - elevation).abs() < 1e-3,
                "{heading} {elevation}"
            );
        }
        assert!((fov_from(2.0, 2.0).to_degrees() - 90.0).abs() < 1e-3);
        assert!((fov_from(0.0, 1.0).to_degrees() - 170.0).abs() < 1e-3);
        assert!((fov_from(10.0, 0.0).to_degrees() - 1.0).abs() < 1e-3);
    }

    #[test]
    fn a_stored_boost_is_folded_into_the_intensity() {
        let json = serde_json::json!({"lights": [
            {"name": "Boosted", "intensity": 0.5, "boost": 4.0},
            {"name": "Boost alone", "boost": 2.0},
            {"name": "Out of range", "intensity": 3.0, "boost": 9.0},
            {"name": "Plain", "intensity": 0.7},
        ]});
        let lights = from_stored(json).expect("deserialize").value.lights;
        let intensities: Vec<f32> = lights.iter().map(|l| l.intensity).collect();
        assert_eq!(intensities, [2.0, 2.0, 4.0, 0.7]);
        // a file written now reads back the same
        let now = MyLights {
            lights: lights.clone(),
            ..MyLights::default()
        };
        let again = from_stored(serde_json::to_value(&now).expect("serialize")).expect("deserialize");
        assert_eq!((again.value, again.dropped.len()), (now, 0));
    }

    #[test]
    fn a_light_placed_here_is_back_where_it_was_placed() {
        let at = Vec3::new(12.5, 200.25, 31.0);
        let placed = fixed_at(7, "Home", "", (256_000, 255_744), at);
        let Placement::Fixed {
            base, offset, region_name, ..
        } = &placed
        else {
            panic!("a fixed placement");
        };
        assert_eq!(region_name, "Home");
        assert_eq!(*offset, [0.0; 3]);
        assert!(close(fixed_position((256_000, 255_744), *base, *offset), at));
        // seen from the region to the east, it is 256 m west
        assert!(close(fixed_position((256_256, 255_744), *base, *offset), at - Vec3::X * 256.0));
    }

    #[test]
    fn reach_and_falloff_are_a_prim_lights() {
        assert_eq!(reach_and_falloff(5.0, 1.0), (7.5, 0.5));
        assert_eq!(reach_and_falloff(40.0, 0.0), (30.0, 0.0));
        assert_eq!(reach_and_falloff(0.0, 2.0), (0.1, 1.0));
    }

    #[test]
    fn a_light_is_lit_with_its_own_and_its_rigs_switch_on() {
        let mut light = MyLight::default();
        assert!(light.lit());
        light.rig_on = false;
        assert!(!light.lit());
        light.rig_on = true;
        light.on = false;
        assert!(!light.lit());
    }

    #[test]
    fn the_saved_lights_read_back_and_missing_fields_take_their_defaults() {
        let lights = MyLights {
            lights: vec![MyLight {
                spot: Some(Spot::default()),
                ..MyLight::default()
            }],
            ..MyLights::default()
        };
        let json = serde_json::to_string(&lights).expect("serialize");
        assert_eq!(serde_json::from_str::<MyLights>(&json).expect("deserialize"), lights);
        let partial: MyLights = serde_json::from_str(r#"{"lights":[{"name":"Key"}]}"#).expect("deserialize");
        assert!(partial.master);
        assert_eq!(partial.lights[0].name, "Key");
        assert_eq!(partial.lights[0].radius, 5.0);
    }
}
