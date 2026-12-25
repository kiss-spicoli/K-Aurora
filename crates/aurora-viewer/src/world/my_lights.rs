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
    /// Projected texture; none is plain white (IMG_WHITE). A new spot
    /// takes Circle 40–50 (`scene::spot_images::DEFAULT`).
    pub texture: Option<Uuid>,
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
            aim_fixed: false,
            aim_heading: 0.0,
            aim_elevation: -90.0,
            roll: 0.0,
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
    writer: Option<crossbeam_channel::Sender<MyLights>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Store {
    fn drop(&mut self) {
        // the last change is written before the thread ends
        self.writer.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// How long the writer waits for the changes to settle before it writes.
const SAVE_SETTLE: std::time::Duration = std::time::Duration::from_millis(400);

impl Store {
    /// Read the account's lights (a small file); an unreadable one is kept
    /// aside (`tolerant::backup`) and the lights start empty.
    pub fn load(path: &std::path::Path) -> Self {
        let lights = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).and_then(from_stored).unwrap_or_else(|error| {
                log::warn!("Cannot read My Lights: {error}");
                crate::tolerant::backup(path);
                MyLights::default()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => MyLights::default(),
            Err(error) => {
                log::warn!("Cannot read My Lights: {error}");
                MyLights::default()
            }
        };
        let (writer, writes) = crossbeam_channel::unbounded::<MyLights>();
        let path = path.to_owned();
        let worker = std::thread::Builder::new().name("aurora-my-lights".into()).spawn(move || {
            while let Ok(mut lights) = writes.recv() {
                std::thread::sleep(SAVE_SETTLE);
                while let Ok(newer) = writes.try_recv() {
                    lights = newer;
                }
                let save = || -> Result<(), Box<dyn std::error::Error>> {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    crate::atomic_file::write(&path, &serde_json::to_vec_pretty(&lights)?)?;
                    Ok(())
                };
                if let Err(error) = save() {
                    log::warn!("Cannot save My Lights: {error}");
                }
            }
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
            writer,
            worker,
        }
    }

    /// Lights for the session only (a demo scenario): neither they nor
    /// later changes are written to the account's file.
    pub fn set_session(&mut self, lights: MyLights) {
        self.session = true;
        self.lights = lights;
    }

    /// Hands a change to the writer; called once a frame.
    pub fn save_changes(&mut self) {
        if self.session || self.lights == self.saved {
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
/// folded into its intensity (0..1) and dropped.
pub fn from_stored(mut value: serde_json::Value) -> serde_json::Result<MyLights> {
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
    serde_json::from_value(value)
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
mod tests {
    use super::*;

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
        let lights = from_stored(json).expect("deserialize").lights;
        let intensities: Vec<f32> = lights.iter().map(|l| l.intensity).collect();
        assert_eq!(intensities, [2.0, 2.0, 4.0, 0.7]);
        // a file written now reads back the same
        let now = MyLights {
            lights: lights.clone(),
            ..MyLights::default()
        };
        let again = from_stored(serde_json::to_value(&now).expect("serialize")).expect("deserialize");
        assert_eq!(again, now);
        assert!(from_stored(serde_json::json!({"lights": "none"})).is_err());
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
