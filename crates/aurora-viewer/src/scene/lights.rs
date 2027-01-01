// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   llprimitive/llprimitive.cpp, newview/llfloater360capture.cpp,
//   newview/llfloater360capture.h, newview/llviewerobject.cpp,
//   newview/llviewerobject.h, newview/llvovolume.cpp, newview/llvovolume.h,
//   newview/pipeline.cpp
//     Copyright (C) 2010-2011, Linden Research, Inc.
//     originally LGPL 2.1 only
// and from the AyaneStorm and KStorm viewer sources (indra/, both built on
// Firestorm):
//   newview/aslightrig.cpp, newview/aslightrig.h
//     no copyright line in its header: written by chanayane (AyaneStorm),
//     extended by Kissmy Spicoli (KStorm)
//     no licence in its header: originally the sources' LICENSE (LGPL 2.1)
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! Local lights of a frame: the prim lights around the camera, as
//! LLPipeline::calcNearbyLights and renderDeferredLighting collect them
//! (indra/newview/pipeline.cpp, originally LGPL 2.1, Linden Research). A
//! light with a light texture is a projector (LLVOVolume::isLightSpotlight):
//! it lights the frustum that leaves its prim, through that texture. Shadow
//! slots follow LLPipeline::generateSunShadow (mShadowSpotLight /
//! mTargetShadowSpotLight), extended to an adjustable budget in Aurora.
//!
//! The Legacy Viewer keeps the 256 nearest lights within the draw distance
//! (RenderLocalLightCount) and draws those in the camera's frustum. The main
//! view here takes up to 4096 (`aurora_render::light_list`), the other views
//! the first 64: the lights whose sphere reaches the frustum come first,
//! nearest first, then the others while room is left. Nearest by distance alone, the worn
//! lights of a crowd around and behind the camera filled the list and the
//! lights in front of it went out as it turned (#1032).
//!
//! A reflection probe's capture has a list of its own (`Scene::probe_lights`):
//! the lights nearest to the probe. The Second Life viewer lights it with the
//! camera's list (calcNearbyLights returns at once under gCubeSnapshot), which
//! holds four times as many lights and does not follow the view; with ours,
//! each capture kept the lights the camera happened to face, and the light of
//! a room with more lamps than the list jumped as one walked around in it.
//!
//! The user's studio lights (`snapshot::placed_lights`, Aurora's own) come
//! before them all, My Lights too, and outside the user's maximum: the user
//! put them there. Those with a beam take the first shadow maps. With "Only
//! studio lights" on, they are the only ones (`LightView::world_lights`).

use super::{CullView, Scene};
use crate::snapshot::gobos;
use crate::snapshot::painting::lamps;
use crate::snapshot::placed_lights::{FrameLight, is_placed, sharpen};
use crate::world::World;
use aurora_render::projector_shadows::MAX_PROJECTOR_SHADOWS;
use aurora_render::{PointLight, ProbeCapture, ProbeFrame, Projector, Renderer, SpotShadow};
use glam::{Quat, Vec3};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::Instant;
use uuid::Uuid;

/// Size of the frame's light list.
pub(crate) const LIST: usize = aurora_render::light_list::MAX;
/// The lights of the frame's uniform, all there were before the list: with
/// no more than these, allowed or there, nothing of the list runs.
pub(crate) const MAX_LIGHTS: usize = 64;
/// Pixels asked of a projected texture: LL keeps it at full size while its
/// light is drawn; the beam of a light spreads it over whole walls.
const PROJECTED_PIXELS: f32 = 512.0;
/// The same for a studio spot's: the photo is looked at closely, and there
/// are few of them (`placed_lights::MAX`).
const PLACED_PIXELS: f32 = 1024.0;
/// The same for one a probe's capture alone shows: a face of its cube is that
/// wide (`aurora_render::probes::CAPTURE_RES`).
const PROBED_PIXELS: f32 = aurora_render::probes::CAPTURE_RES as f32;
/// Retain a shadow map until a challenger covers 20% more screen area.
const SHADOW_AREA_RETENTION: f32 = 1.2;
/// A fast camera still leaves at least a quarter-second for each fade.
const MAX_SHADOW_FADE_SPEED: f32 = 4.0;
/// What a studio light with a beam (a spot or a softbox) weighs for the
/// shadow maps: more than any projector of the world (`spot_priority` is an
/// angle, under a quarter turn).
const PLACED_PRIORITY: f32 = 100.0;

/// The camera of a frame, for its lights.
#[derive(Clone, Copy)]
pub struct LightView {
    pub eye: Vec3,
    pub forward: Vec3,
    /// The main view's frustum: the lights that reach it come first.
    pub frustum: CullView,
    /// The draw distance: lights whose sphere starts beyond it are left out
    /// (calcNearbyLights' max_dist, RenderFarClip).
    pub range: f32,
    /// Seconds since the previous frame.
    pub dt: f32,
    /// Projectors cast shadows (the setting, with the sun's shadows on).
    pub projector_shadows: bool,
    pub projector_shadow_limit: u8,
    /// How many of them are kept for the torches of a light painting.
    pub painted_maps: u8,
    /// The studio's spots and softboxes cast shadows (`App::placed_shadows`).
    pub placed_shadows: bool,
    /// The world's lights, prims' and worn, and My Lights light the scene.
    /// False: the studio lights alone do ("Only studio lights", `App::placed_only`).
    pub world_lights: bool,
    /// Keep lights worn by other residents (Preferences › Graphics).
    pub others_attached_lights: bool,
    /// Lights the frame keeps at most (Preferences › Graphics, "Maximum
    /// nearby lights": RenderLocalLightCount); 0, none.
    pub max_lights: usize,
    /// The subject being observed (`Camera::focus_point`, else the point the
    /// camera looks at), when "Put lights on the camera focus first" is on:
    /// the list then keeps first the lights that light it most (`influence`),
    /// then those nearest to it, whatever the camera sees (`by_aim`).
    /// None keeps the Legacy Viewer's order.
    pub aim: Option<Vec3>,
    /// The object the aim was set on by an Alt-click
    /// (`Camera::look_at_focus_object_id`): when it is a light, the list
    /// keeps it first, however faint it looks beside its neighbours.
    pub aimed: Option<Uuid>,
    /// The frame carries a part of a photo, a face of a 360° snapshot or a
    /// film's image: a studio spot's gobo is there at once.
    pub photo: bool,
    /// The frame is one of a light painting's sum (`snapshot::sum_plan`): its
    /// shadow maps are at full strength at once, for the frames compared to
    /// have the same.
    pub steady: bool,
}

/// What a light of the frame shines from, for what is kept for it between
/// frames (its shadow map, its projected texture): a prim's object index,
/// one of My Lights (`world::my_lights`) or a studio light
/// (`snapshot::placed_lights`, by its `source_id`), which have no prim. Their
/// own kinds, so they never share a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LightKey {
    Object(usize),
    Mine(u16),
    Placed(u32),
}

/// The traced shadows' `source_id` of a My Light: its own range from 2^31,
/// past every object index plus one, so the history of its traced shadow
/// follows it as it moves (rt_shadows.rs `traced_lights`), and past the
/// 2^24 of `emitter_key`, so no face is taken for its prim.
pub(crate) const MINE_SOURCE_ID: u32 = 1 << 31;
/// Where a lit My Light is this frame (`Scene::my_light_poses`).
#[derive(Debug, Clone, Copy)]
pub struct MyLightPose {
    /// Its place in `world.my_lights.lights.lights`.
    pub index: usize,
    pub position: Vec3,
    /// The joint a follow light is placed around (position, rotation).
    pub follow: Option<(Vec3, Quat)>,
    /// A spot's rotation (its -Z is the beam), and the one it would have
    /// with no aim offsets.
    pub rotation: Option<Quat>,
    pub aim_base: Option<Quat>,
}

/// A light that may enter the frame's list.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    /// A My Light worn by our avatar (it follows a joint): it comes before
    /// every fixed one, in view or not.
    worn: bool,
    /// Its sphere reaches the main view's frustum.
    in_view: bool,
    /// From the camera to its sphere (calc_light_dist).
    dist: f32,
    /// It is the object aimed at (`LightView::aimed`).
    aimed: bool,
    key: LightKey,
    light: PointLight,
    /// A projector's texture, given a table slot once the light is kept.
    texture: Option<Uuid>,
}

/// LLPipeline's calc_light_dist (pipeline.cpp): from the camera to the
/// light's sphere, 0 inside it.
fn light_dist(center: Vec3, radius: f32, eye: Vec3) -> f32 {
    (center.distance(eye) - radius).max(0.0)
}

/// What a light adds to a surface facing it at `aim`, as the shaders add it
/// (`ll_light_atten` in common.wgsl: a window that falls to 0 at the light's
/// reach, not an inverse square), weighted by the eye's sensitivity to its
/// colour (Rec. 709 luminance of the linear colour times intensity). 0 beyond
/// its reach, and for a projector whose beam does not hold the aim (its
/// matrix, as `projector_at` tests it). The surface's normal is unknown, so
/// no cosine: the aim receives from every side.
fn influence(l: &PointLight, aim: Vec3) -> f32 {
    let d = l.position.distance(aim);
    if d >= l.radius {
        return 0.0;
    }
    if let Some(p) = &l.projector {
        let tc = p.matrix * aim.extend(1.0);
        if tc.z < 0.0 || tc.w <= 0.0 {
            return 0.0;
        }
        let (u, v) = (tc.x / tc.w, tc.y / tc.w);
        if u <= 0.0 || u >= 1.0 || v <= 0.0 || v >= 1.0 {
            return 0.0;
        }
    }
    let f = l.falloff.max(0.0);
    let x = 1.0 - ((d / l.radius + f) / (1.0 + f)).clamp(0.0, 1.0);
    l.color.dot(Vec3::new(0.2126, 0.7152, 0.0722)) * x * x * 2.0
}

/// What a light is sorted by with an `aim` (Preferences › Graphics › "Put
/// lights on the camera focus first"): the light aimed at comes first (a blue
/// lamp adds less to what the eye sees at its own place than the green one
/// beside it), then those that light the aim, the strongest there first
/// (`influence`), then the others, the nearest to it first. The camera has no
/// part: filling the room left by nearness to the camera lit a second group of
/// lights beside it, apart from the subject's.
fn by_aim(c: &Candidate, aim: Vec3) -> u64 {
    if c.aimed {
        return 0;
    }
    let lit = influence(&c.light, aim);
    if lit > 0.0 {
        1 << 32 | u64::from(!lit.to_bits())
    } else {
        2 << 32 | u64::from(light_dist(c.light.position, c.light.radius, aim).abs().to_bits())
    }
}

/// Whether a light gives any light: calc_light_dist leaves out an intensity
/// under 0.001, renderDeferredLighting a colour (times intensity) whose
/// squared length is under 0.001 and a reach of 1 mm or less.
pub(super) fn gives_light(color: [f32; 4], radius: f32) -> bool {
    let linear = Vec3::new(color[0], color[1], color[2]) * color[3];
    color[3] >= 0.001 && linear.length_squared() >= 0.001 && radius * 1.5 > 0.001
}

/// Keep the frame's lights: those that reach the view first, then the
/// nearest (equal distances in object order, the order they came in), `max`
/// of them at most. The Legacy Viewer's RenderLocalLightCount stops
/// renderDeferredLighting after that many of mNearbyLights, nearest first
/// (indra/newview/pipeline.cpp, originally LGPL 2.1, Linden Research); the
/// list here keeps the lights in view first (#1032), so a small limit keeps
/// the nearest that are seen rather than one behind the camera. With an `aim`
/// the first are those on the subject ([`by_aim`]). My
/// Lights come before all of these ([`select_with_mine`]).
///
/// `grouped` orders the lights past that many, the uniform's, so that each 32
/// of them (a block of `light_list`) stand together: a fragment out of the reach of a
/// block leaves it with one test, and nearest first alone made blocks of
/// rings around the camera, whose reach is everywhere. The nearest still
/// come first, in steps of a third of an octave as the list's slices of
/// depth; within a step, along a Z-order curve ([`place`]). The lights that
/// reach a fragment stay the same. Where they are more than may light it,
/// those of the nearest step do, not the nearest of all. An `aim` chooses which
/// lights are kept and which of them are the uniform's; the others stand
/// grouped from the camera all the same, as the slices of depth are its own.
fn select(lights: &mut Vec<Candidate>, max: usize, aim: Option<Vec3>, grouped: Option<usize>, order: &mut Order) {
    // (what is sorted is a number for each light: a light is 200 bytes, and
    // moving 4096 of them about took half a millisecond)
    let Order { keys, sorted } = order;
    let key = |c: &Candidate| match aim {
        Some(aim) => by_aim(c, aim),
        None => u64::from(!c.in_view) << 32 | u64::from(c.dist.abs().to_bits()),
    };
    keys.extend((0..).zip(lights.iter()).map(|(i, c)| (key(c), i)));
    keys.sort_unstable();
    keys.truncate(max.min(LIST));
    if let Some(listed @ [_, ..]) = grouped.and_then(|first| keys.get_mut(first..)) {
        for (key, i) in listed.iter_mut() {
            *key = place(&lights[*i as usize]);
        }
        listed.sort_unstable();
    }
    sorted.extend(keys.iter().map(|&(_, i)| lights[i as usize]));
    std::mem::swap(lights, sorted);
    keys.clear();
    sorted.clear();
}

/// The buffers of [`select`], empty between frames.
#[derive(Default)]
struct Order {
    /// What a light is sorted by, and its number in the list.
    keys: Vec<(u64, u32)>,
    sorted: Vec<Candidate>,
}

/// The place of a light in the order of a grouped list: whether it reaches
/// the view, its step of distance, its cell of 1/64 m along a Z-order curve.
fn place(c: &Candidate) -> u64 {
    // 19 bits an axis: 8 km, the region's corner in the middle
    let cell = ((c.light.position + 4096.0) * 64.0)
        .clamp(Vec3::ZERO, Vec3::splat(524_287.0))
        .as_u64vec3();
    // the bits of a number two apart, for those of the two others
    let spread = |v: u64| {
        let v = (v | v << 32) & 0x001f_0000_0000_ffff;
        let v = (v | v << 16) & 0x001f_0000_ff00_00ff;
        let v = (v | v << 8) & 0x100f_00f0_0f00_f00f;
        let v = (v | v << 4) & 0x10c3_0c30_c30c_30c3;
        (v | v << 2) & 0x1249_2492_4924_9249
    };
    let along = spread(cell.x) | spread(cell.y) << 1 | spread(cell.z) << 2;
    let step = ((c.dist.max(0.25) / 0.25).log2() * 3.0).min(31.0) as u64;
    u64::from(!c.in_view) << 62 | step << 57 | along
}

/// Whether the lights past the uniform's are grouped (AURORA_LIGHT_GROUPS=0:
/// nearest first throughout, for a comparison).
fn groups() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("AURORA_LIGHT_GROUPS").map_or(true, |v| v.trim() != "0"))
}

/// Where a light stands, how it falls off and its hue: all that its light
/// depends on but how bright it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Spot {
    /// In millimetres: the place of a linked or worn lamp is worked out from
    /// its parent's, and that of its copy may differ in the last digits.
    at: [i32; 3],
    /// The bits of its reach, its falloff and its prim's size.
    shape: [u32; 3],
    /// Its colour as parts of its strongest channel, in 1/1024. A highlight is
    /// held to 1 in each channel of each lamp: a red and a yellow lamp at full
    /// intensity leave it orange, and held as one lamp of their sum, yellow.
    hue: [i32; 3],
}

impl Spot {
    /// None for a light that stays apart: a projector's beam is its own.
    fn of(light: &PointLight) -> Option<Spot> {
        (light.projector.is_none() && light.position.is_finite()).then(|| Spot {
            at: (light.position * 1000.0).round().as_ivec3().to_array(),
            shape: [light.radius, light.falloff, light.source_radius].map(f32::to_bits),
            hue: (light.color / light.color.max_element().max(1e-6) * 1024.0)
                .round()
                .as_ivec3()
                .to_array(),
        })
    }
}

/// The first of the lamps at a [`Spot`] (`merge`).
struct First {
    /// Its place among the lights kept.
    at: usize,
    /// The strongest channel of the strongest of them.
    strongest: f32,
    several: bool,
}

/// Make one light of those of one hue at one spot, their colours added up:
/// lamps rezzed again and again in one place cost no more than one, and none of
/// their light is lost to the limit of a fragment (`light_list`).
///
/// The shaders multiply by a light's colour, so the sum lights as the lamps
/// did, with one exception: a Blinn-Phong highlight is held to 1 for each
/// lamp, and the sum's to its colour (`legacy_local_spec`), the same for
/// lamps at full intensity and less for dimmer ones. So only a list too long
/// for the frame's uniform is merged, and with 64 lights or fewer nothing
/// changes.
///
/// `lights` is in object order, and so are the sums: the same at every
/// frame, which what follows a light's changes needs (rt_light_changes.rs).
/// The first of the lamps names the light: its prim is the one its traced
/// rays pass. The others shadow it as they shadowed one another.
///
/// Gives the lights that now stand for several, by their `key`, and the part of
/// their colour that the strongest of the lamps gives: the glare of a highlight
/// takes its red once, not once a lamp (object.wgsl `strongest_of`). With any,
/// the frame uses the long list even with 64 lights or fewer
/// (`aurora_render::light_list::used`), or the highlight of the sum is held to
/// that of one lamp.
fn merge(lights: &mut Vec<Candidate>, spots: &mut HashMap<Spot, First>) -> Vec<(LightKey, f32)> {
    let mut kept = 0;
    for i in 0..lights.len() {
        let c = lights[i];
        let strength = c.light.color.max_element();
        match Spot::of(&c.light).map(|spot| spots.entry(spot)) {
            Some(Entry::Occupied(mut first)) => {
                let first = first.get_mut();
                first.strongest = first.strongest.max(strength);
                first.several = true;
                let into = &mut lights[first.at];
                into.light.color += c.light.color;
                into.in_view |= c.in_view;
                into.dist = into.dist.min(c.dist);
                into.aimed |= c.aimed;
                continue;
            }
            Some(Entry::Vacant(first)) => {
                first.insert(First {
                    at: kept,
                    strongest: strength,
                    several: false,
                });
            }
            None => {}
        }
        lights[kept] = c;
        kept += 1;
    }
    lights.truncate(kept);
    let merged = spots.drain().map(|(_, first)| first).filter(|first| first.several);
    let mut merged: Vec<(LightKey, f32)> = merged
        .map(|first| {
            let c = &lights[first.at];
            (c.key, first.strongest / c.light.color.max_element().max(1e-6))
        })
        .collect();
    merged.sort_unstable_by_key(|&(key, _)| key);
    merged
}

/// The `merged` lights that `lights` kept, by their place there.
fn in_the_list(merged: &[(LightKey, f32)], lights: &[Candidate]) -> Vec<(u32, f32)> {
    if merged.is_empty() {
        return Vec::new();
    }
    let places = (0..).zip(lights);
    let found = places.filter_map(|(at, c)| {
        let one = merged.binary_search_by_key(&c.key, |&(key, _)| key).ok()?;
        Some((at, merged[one].1))
    });
    found.collect()
}

/// Whether the lamps at one spot become one light: only with more lights
/// than the uniform holds, both allowed and there. AURORA_LIGHT_MERGE=0
/// keeps each apart, for a comparison.
fn merges(allowed: usize, there: usize) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    allowed.min(there) > MAX_LIGHTS && *ON.get_or_init(|| std::env::var("AURORA_LIGHT_MERGE").map_or(true, |v| v.trim() != "0"))
}

/// Put My Lights (`mine`) before the prim lights (`lights`), so the light
/// limit never drops them: at most `my_lights::MAX_IN_FRAME` of them, in
/// the My Lights window's order (worn first, then the order they were
/// added), so that the window can dim the ones left out; then the prim
/// lights in the room left. First in the list, they also come first for
/// the traced shadows. `aim`, `first`: [`select`]'s, for the prim lights: how
/// many of the uniform's lights are left for My Lights and them.
fn select_with_mine(
    lights: &mut Vec<Candidate>,
    mine: &mut Vec<Candidate>,
    max: usize,
    aim: Option<Vec3>,
    first: Option<usize>,
    order: &mut Order,
) {
    mine.sort_unstable_by(|a, b| b.worn.cmp(&a.worn).then(a.key.cmp(&b.key)));
    mine.truncate(max.min(crate::world::my_lights::MAX_IN_FRAME));
    let first = first.map(|first| first.saturating_sub(mine.len()));
    select(lights, max - mine.len(), aim, first, order);
    lights.splice(0..0, mine.drain(..));
}

/// The lights that cast no shadow last, the others in their order: the traced
/// shadows are of the list's first lights (rt_shadows.rs `traced_of`). Of a
/// long list only among the uniform's, none of the others is traced: at its
/// very end one of My Lights would light by its block (`light_list`), and
/// lose what is its own.
fn unshadowed_last(lights: &mut [Candidate]) {
    let first = lights.len().min(MAX_LIGHTS);
    lights[..first].sort_by_key(|c| c.light.no_shadows);
}

/// Room for one light more in a frame's full list (one that fits the uniform
/// stays in it): the least of the world's lights goes, the last of them in the
/// list; one of My Lights or a studio light only when nothing else is left.
/// What is kept by a light's place goes with it, its shadow and its part of a
/// merged lamp (`merged`), and follows the others, whose places move up.
pub(crate) fn make_room(lights: &mut Vec<PointLight>, shadows: &mut [Option<SpotShadow>], merged: &mut Vec<(u32, f32)>) {
    let room = if lights.len() > MAX_LIGHTS { LIST } else { MAX_LIGHTS };
    while lights.len() >= room {
        let of_the_world = |light: &PointLight| light.source_id < MINE_SOURCE_ID && !is_placed(light);
        let gone = lights.iter().rposition(of_the_world).unwrap_or(lights.len() - 1);
        lights.remove(gone);
        for slot in shadows.iter_mut() {
            *slot = slot.take_if(|s| s.light as usize != gone);
            if let Some(shadow) = slot
                && shadow.light as usize > gone
            {
                shadow.light -= 1;
            }
        }
        merged.retain(|&(at, _)| at as usize != gone);
        for (at, _) in merged.iter_mut().filter(|(at, _)| *at as usize > gone) {
            *at -= 1;
        }
    }
}

/// Whether `key` is a studio light's.
fn placed_key(key: LightKey) -> bool {
    matches!(key, LightKey::Placed(_))
}

/// The same for a painted lamp's, whose ids come after the studio lights'.
fn painted_key(key: LightKey) -> bool {
    matches!(key, LightKey::Placed(id) if id >= lamps::SOURCE_ID)
}

/// The studio lights put before the lights kept (My Lights, then the
/// world's), over the user's maximum (`max`) and within the shaders' list, or
/// the frame's uniform while the maximum is no more than it holds: the last
/// lights of the world make room for them. `aim`, `grouped`: [`select`]'s
/// order, the studio lights and My Lights counted. Their key is no object's:
/// it follows them from a frame to the next (`PointLight::source_id`).
fn select_with_placed(
    lights: &mut Vec<Candidate>,
    mine: &mut Vec<Candidate>,
    max: usize,
    aim: Option<Vec3>,
    placed: &[FrameLight],
    grouped: bool,
    order: &mut Order,
) {
    let placed = &placed[..placed.len().min(MAX_LIGHTS)];
    let list = if max > MAX_LIGHTS { LIST } else { MAX_LIGHTS };
    let first = grouped.then_some(MAX_LIGHTS - placed.len());
    select_with_mine(lights, mine, max.min(list - placed.len()), aim, first, order);
    let first = placed.iter().map(|p| Candidate {
        worn: false,
        in_view: true,
        dist: 0.0,
        aimed: false,
        key: LightKey::Placed(p.light.source_id),
        light: p.light,
        texture: p.texture,
    });
    lights.splice(0..0, first);
}

/// The light list's working buffers, kept between frames for their room.
#[derive(Default)]
pub struct Scratch {
    lights: Vec<Candidate>,
    /// My Lights of the frame, before they join `lights`.
    mine: Vec<Candidate>,
    /// The first light at each spot (`merge`).
    spots: HashMap<Spot, First>,
    order: Order,
    /// Lights whose projector is in the list.
    projecting: Vec<LightKey>,
    /// `Scene::light_objects`, copied: the loop borrows the scene.
    objects: Vec<usize>,
    shadow_map_count: usize,
}

/// Projectors that cast shadows and how far each has faded in:
/// LLPipeline::generateSunShadow's update of mShadowSpotLight. A projector
/// keeps its shadow map while it is among the `targets`; otherwise its
/// shadows fade out, then the map goes to the target that has none.
#[derive(Debug, Default)]
pub struct SpotShadowSlots {
    /// The projector of each shadow map.
    pub lights: Vec<Option<LightKey>>,
    pub fade: Vec<f32>,
    last_eye: Option<Vec3>,
}

impl SpotShadowSlots {
    /// LLPipeline ranks the apparent area of projectors. Keep that ranking,
    /// with a small retention margin for the maps already drawn: nearby
    /// lights crossing in priority must not repeatedly trade visible shadows.
    /// `kept` of them are a light painting's alone.
    fn targets(&self, ranked: &mut [(f32, LightKey)], limit: usize, kept: usize) -> [Option<LightKey>; MAX_PROJECTOR_SHADOWS] {
        let area = |(angle, key): &(f32, LightKey)| {
            let retention = if self.lights.contains(&Some(*key)) {
                SHADOW_AREA_RETENTION
            } else {
                1.0
            };
            angle * angle * retention
        };
        ranked.sort_by(|a, b| area(b).total_cmp(&area(a)).then(a.1.cmp(&b.1)));
        // (a painted torch weighs nothing: it comes after all the others)
        let (painted, others): (Vec<LightKey>, Vec<LightKey>) = ranked.iter().map(|r| r.1).partition(|key| painted_key(*key));
        let mut held = others.into_iter().take(limit.saturating_sub(kept)).chain(painted).take(limit);
        std::array::from_fn(|_| held.next())
    }

    /// `targets`: the projectors that weigh most on screen within the budget.
    /// The fade lasts a second, less as the camera moves faster.
    pub fn update(&mut self, targets: &[Option<LightKey>], eye: Vec3, dt: f32) {
        let limit = targets.len().min(MAX_PROJECTOR_SHADOWS);
        self.lights.resize(limit, None);
        self.fade.resize(limit, 0.0);
        let speed = self.last_eye.map_or(0.0, |e| e.distance(eye) / dt.max(1e-4));
        self.last_eye = Some(eye);
        let amount = dt * speed.clamp(1.0, MAX_SHADOW_FADE_SPEED);
        // Fade every old owner first, then fill free slots. Assigning while
        // visiting a slot can duplicate an owner which is still fading out.
        for i in 0..limit {
            if self.lights[i].is_some() && targets.contains(&self.lights[i]) {
                self.fade[i] = (self.fade[i] + amount).min(1.0);
            } else {
                self.fade[i] = (self.fade[i] - amount).max(0.0);
                if self.fade[i] == 0.0 || self.lights[i].is_none() {
                    self.lights[i] = None;
                }
            }
        }
        for target in targets.iter().flatten() {
            if self.lights.contains(&Some(*target)) {
                continue;
            }
            if let Some(slot) = self.lights.iter().position(Option::is_none) {
                self.lights[slot] = Some(*target);
                self.fade[slot] = 0.0;
            }
        }
    }

    fn clear(&mut self) {
        *self = SpotShadowSlots::default();
    }

    /// The `targets` have their maps at full strength from this frame on, and
    /// no other projector has one.
    fn at_once(&mut self, targets: &[Option<LightKey>]) {
        let limit = targets.len().min(MAX_PROJECTOR_SHADOWS);
        self.lights.resize(limit, None);
        for light in &mut self.lights {
            *light = light.filter(|_| targets.contains(light));
        }
        for target in targets.iter().flatten() {
            if !self.lights.contains(&Some(*target))
                && let Some(slot) = self.lights.iter_mut().find(|l| l.is_none())
            {
                *slot = Some(*target);
            }
        }
        self.fade = self.lights.iter().map(|l| if l.is_some() { 1.0 } else { 0.0 }).collect();
    }

    /// How many of `limit` maps no lamp of the scene holds, nor a studio
    /// light: those a light painting's torches can have.
    fn free(&self, limit: usize) -> usize {
        limit.saturating_sub(self.lights.iter().flatten().filter(|key| !painted_key(**key)).count())
    }

    /// The projectors' shadows are off, with a studio spot or softbox lit:
    /// the world's give their maps back at once, as `clear` does without one.
    /// Kept to fade out, they would shadow for a second more, and could hold
    /// the map the studio light waits for.
    fn clear_world(&mut self) {
        for (light, fade) in self.lights.iter_mut().zip(&mut self.fade) {
            if light.is_some_and(|key| !placed_key(key)) {
                (*light, *fade) = (None, 0.0);
            }
        }
    }
}

/// What the world's projectors hold, set aside while the Avatar Studio is on
/// screen (`Scene::light_stage`).
#[derive(Debug, Default)]
pub struct WorldLights {
    pub(super) textures: HashMap<LightKey, (Uuid, u32)>,
    shadows: SpotShadowSlots,
}

/// LLVOVolume::updateSpotLightPriority: apparent size of a sphere of the
/// light's radius, one radius down its beam and one radius towards the
/// camera (LLPipeline::calcPixelArea's angle; only the order matters).
fn spot_priority(position: Vec3, direction: Vec3, radius: f32, view: &LightView) -> f32 {
    let center = position + direction * radius - view.forward * radius;
    let mut dist = center.distance(view.eye);
    if dist < 16.0 {
        // calcPixelArea ramps the distance down for nearby objects
        dist = (dist / 16.0).powi(2) * 16.0;
    }
    (radius * 3f32.sqrt() / dist.max(1e-4)).atan()
}

/// What a light of the list weighs for a shadow map; None for one that casts
/// none: a light all round, a My Light set to cast none, a projector of the
/// world with their shadows off or behind the half-space in front of the
/// camera. A studio spot or softbox weighs wherever it is: a front light
/// stands behind the camera.
fn shadow_weight(light: &PointLight, view: &LightView) -> Option<f32> {
    let projector = light.projector.filter(|_| !light.no_shadows)?;
    if lamps::is_painted(light) {
        // (what is left once every other one has its own)
        return view.placed_shadows.then_some(0.0);
    }
    if is_placed(light) {
        return view.placed_shadows.then_some(PLACED_PRIORITY);
    }
    let ahead = view.forward.dot(light.position - view.eye) > -light.radius;
    (view.projector_shadows && ahead).then(|| spot_priority(light.position, projector.direction, light.radius / 1.5, view))
}

/// The avatar that wears the light, if any: a parent up its link is one
/// (the attachment's root, or the prim itself; LLViewerObject::isAttachment).
/// A seat's linkset and animesh are not worn: their avatars are children of
/// the prims, not parents.
pub(super) fn worn(world: &World, o: &crate::world::objects::Object) -> Option<Uuid> {
    let mut current = o;
    for _ in 0..4 {
        let parent = world.objects.parent_of(current).and_then(|i| world.objects.get(i))?;
        if parent.is_avatar() {
            return Some(parent.full_id);
        }
        current = parent;
    }
    None
}

/// Whether a light enters the frame's list. The photo window's switch
/// (`Scene::attached_lights`) drops every worn light, as the Legacy Viewer's
/// RenderAttachedLights does; the Graphics preference (#2474) drops only
/// those of other avatars and keeps ours, beyond the Legacy Viewer's
/// all-or-nothing setting.
fn light_visible(wearer: Option<Uuid>, agent: Uuid, photo_attached: bool, others_attached: bool) -> bool {
    wearer.is_none() || (photo_attached && (others_attached || wearer == Some(agent)))
}

/// The lights of the reflection probes' captures.
#[derive(Debug, Default)]
pub struct ProbeLights {
    /// The list of the probe being captured, chosen at its first face: the
    /// faces of one cube are lit alike.
    list: Vec<PointLight>,
    /// The textures projected in each probe's last capture, by its cube's
    /// slot, one reference each. Let go between two captures, they would load
    /// again at every one, and light the first of them unloaded.
    textures: HashMap<u32, Vec<Uuid>>,
    /// The gobos of `list`, for the faces still to come (`gobo_held`). The
    /// view's own spots hold them longer than that: kept by every probe, a
    /// spot's last gobo would hold its memory long after its next one came.
    gobos: Vec<Uuid>,
}

/// Whether a light still shows the gobo `id`: one of the view (`shown`), one
/// of the `world` that waits for the Avatar Studio to close, or one of the
/// probe's capture on its way.
fn gobo_held(shown: &HashMap<LightKey, (Uuid, u32)>, world: Option<&WorldLights>, probed: &ProbeLights, id: &Uuid) -> bool {
    let world = world.map(|kept| &kept.textures);
    let mut held = shown.values().chain(world.into_iter().flat_map(HashMap::values));
    held.any(|(held, _)| held == id) || probed.gobos.contains(id)
}

impl ProbeLights {
    /// The probe of `slot` now projects `textures`; what is no longer needed,
    /// its last capture's and those of the cubes given up (`shown`: whether a
    /// slot holds one), goes to `release`.
    fn hold(&mut self, slot: u32, textures: Vec<Uuid>, shown: impl Fn(u32) -> bool, mut release: impl FnMut(Uuid)) {
        self.textures.retain(|k, held| {
            let kept = *k != slot && shown(*k);
            if !kept {
                held.drain(..).for_each(&mut release);
            }
            kept
        });
        if !textures.is_empty() {
            self.textures.insert(slot, textures);
        }
    }

    /// A face of the capture on its way has its lights; the `last` one, and
    /// the gobos of `list` may go: the next frame is the first to free them.
    fn face_given(&mut self, last: bool) {
        if last {
            self.gobos.clear();
        }
    }

    /// Every texture held, one entry for each reference: none is after.
    pub(super) fn take_textures(&mut self) -> impl Iterator<Item = Uuid> + use<> {
        self.gobos.clear();
        std::mem::take(&mut self.textures).into_values().flatten()
    }
}

impl Scene {
    /// The Avatar Studio opened (`studio`) or closed. Its stage has a light
    /// list of its own: the world's projectors keep their textures and their
    /// shadow maps meanwhile, and shine again as they did. Let go, their
    /// shadows took a second to fade in again, their light going through the
    /// walls until then.
    pub fn light_stage(&mut self, studio: bool) {
        match (studio, self.world_lights.take()) {
            (true, None) => {
                self.world_lights = Some(WorldLights {
                    textures: std::mem::take(&mut self.light_textures),
                    shadows: std::mem::take(&mut self.spot_shadows),
                });
            }
            (false, Some(world)) => {
                for (id, _) in std::mem::replace(&mut self.light_textures, world.textures).into_values() {
                    self.textures.release(&id);
                }
                self.spot_shadows = world.shadows;
            }
            (_, kept) => self.world_lights = kept,
        }
    }

    /// The lights that reach the view, nearest first, then the other
    /// nearest ones (`select`), after the studio lights `placed`, those of
    /// them that cast shadows, and those that stand for several (`merge`,
    /// `FrameParams::lights_merged`).
    pub fn local_lights(
        &mut self,
        world: &World,
        renderer: &mut Renderer,
        view: &LightView,
        placed: &[FrameLight],
    ) -> (Vec<PointLight>, [Option<SpotShadow>; MAX_PROJECTOR_SHADOWS], Vec<(u32, f32)>) {
        let eye = view.eye;
        let now = Instant::now();
        let Scratch {
            mut lights,
            mut mine,
            mut spots,
            mut order,
            mut projecting,
            mut objects,
            shadow_map_count,
        } = std::mem::take(&mut self.light_scratch);
        let my_lights = &world.my_lights.lights;
        // with no local light allowed, none is even looked at (the Legacy
        // Viewer's calcNearbyLights and renderDeferredLighting skip them all
        // at RenderLocalLightCount 0); Only My Lights leaves every prim and
        // worn light out (KStorm's KSLightRigOnlyMyLights), while My Lights
        // may shine
        let shine = world.my_lights_shine();
        if view.max_lights > 0 && !(shine && my_lights.only_mine) {
            objects.extend(self.light_objects.iter().copied());
        }
        self.light_candidates(world, view, now, &mut objects, &mut lights);
        if view.world_lights && view.max_lights > 0 && shine {
            self.my_light_candidates(world, view, now, &mut mine);
        }
        // (lamps of the world alone: each of My Lights stays its own)
        let merged = if merges(view.max_lights, lights.len()) {
            merge(&mut lights, &mut spots)
        } else {
            Vec::new()
        };
        select_with_placed(&mut lights, &mut mine, view.max_lights, view.aim, placed, groups(), &mut order);
        unshadowed_last(&mut lights);
        let merged = in_the_list(&merged, &lights);
        // the gobos that a worker is making
        let mut making = Vec::new();
        for c in &mut lights {
            if let (Some(mut id), Some(p)) = (c.texture, c.light.projector.as_mut()) {
                if placed_key(c.key) && !self.textures.gobo_ready(&id, view.photo) {
                    // the spot keeps the picture it has until then, or its
                    // round beam
                    making.push(id);
                    let Some(shown) = self.shown_instead(c.key) else {
                        sharpen(p);
                        continue;
                    };
                    id = shown;
                }
                // (the gobo it had is let go before the new one has a place on
                // the card: with the card full, that place is the old one's)
                let slot = self.projected_texture(renderer, c.key, id);
                // (a studio spot keeps its round beam until its texture is
                // there, and when it never comes: no grey square meanwhile)
                if !placed_key(c.key) || self.textures.is_settled(&id) && !self.textures.is_unavailable(&id) {
                    p.texture = slot;
                } else {
                    sharpen(p);
                }
                projecting.push(c.key);
            }
        }
        projecting.sort_unstable();
        // textures of the projectors that left the list
        let textures = &mut self.textures;
        self.light_textures.retain(|idx, (id, _)| {
            let kept = projecting.binary_search(idx).is_ok();
            if !kept {
                textures.release(id);
            }
            kept
        });
        let (shown, world, probed) = (&self.light_textures, self.world_lights.as_ref(), &self.probe_lights);
        textures.free_idle_gobos(renderer, |id| making.contains(id) || gobo_held(shown, world, probed, id));
        // the projectors of the list that weigh most on screen, among
        // those that reach into the half-space in front of the camera
        // (`shadow_weight`)
        let placed_spot = view.placed_shadows && placed.iter().any(|p| p.light.projector.is_some());
        if view.projector_shadows || placed_spot {
            let mut ranked: Vec<(f32, LightKey)> = lights
                .iter()
                .filter_map(|c| Some((shadow_weight(&c.light, view)?, c.key)))
                .collect();
            let limit = usize::from(view.projector_shadow_limit).min(MAX_PROJECTOR_SHADOWS);
            // (without the world's lights, their maps go to the studio's at
            // once, not after a fade no one sees)
            if !view.projector_shadows || !view.world_lights {
                self.spot_shadows.clear_world();
            }
            let targets = self.spot_shadows.targets(&mut ranked, limit, usize::from(view.painted_maps));
            if view.steady {
                self.spot_shadows.at_once(&targets[..limit]);
            } else {
                self.spot_shadows.update(&targets[..limit], eye, view.dt);
            }
            if std::env::var_os("AURORA_PROJECTOR_TRACE").is_some() {
                log::info!(
                    "projector trace: eye={eye:?} targets={targets:?} slots={:?} fade={:?} ranked={ranked:?}",
                    self.spot_shadows.lights,
                    self.spot_shadows.fade
                );
            }
        } else {
            self.spot_shadows.clear();
        }
        let slots = &self.spot_shadows;
        let shadows = std::array::from_fn(|k| {
            let key = slots.lights.get(k).copied().flatten()?;
            let light = lights.iter().position(|c| c.key == key && c.light.projector.is_some())?;
            Some(SpotShadow {
                light: light as u32,
                fade: slots.fade[k],
            })
        });
        let active = shadows.iter().flatten().count();
        if active != shadow_map_count {
            log::info!("projector shadow maps active: {active}, limit {}", view.projector_shadow_limit);
        }
        let list = lights.iter().map(|c| c.light).collect();
        lights.clear();
        projecting.clear();
        self.light_scratch = Scratch {
            lights,
            mine,
            spots,
            order,
            projecting,
            objects,
            shadow_map_count: active,
        };
        (list, shadows, merged)
    }

    /// My Lights that shine, resolved for this frame (ASLightRig::updateTransform
    /// in KStorm, indra/newview/aslightrig.cpp): a follow light around its
    /// joint of our avatar, a fixed one where it was placed while its home
    /// region is loaded; a spot aimed by `my_lights::spot_rotation`, its
    /// frustum that of a 0.01 m prim projector, as KStorm's light object.
    /// Where each lit My Light is this frame and where its spot points:
    /// shared by the frame's lights, their beacons and their handles.
    pub fn my_light_poses(&self, world: &World, now: Instant, unlit: bool) -> Vec<MyLightPose> {
        use crate::world::my_lights::{self, Placement};
        let agent = world.agent_id;
        let avatar = world
            .objects
            .index_of_uuid(&agent)
            .and_then(|i| Self::object_transform(world, i, now, 0));
        let joint = |name: &str| {
            self.joint_frame(world, &agent, name, now)
                .or_else(|| self.joint_frame(world, &agent, my_lights::FALLBACK_JOINT, now))
        };
        let mut poses = Vec::new();
        for (n, light) in world.my_lights.lights.lights.iter().enumerate().take(usize::from(u16::MAX)) {
            if !light.lit() && !unlit {
                continue;
            }
            let mut follow = None;
            let (position, fallback) = match &light.placement {
                Placement::Follow {
                    joint: name,
                    distance,
                    height,
                    azimuth,
                } => {
                    let Some((at, turn)) = joint(name) else {
                        continue;
                    };
                    follow = Some((at, turn));
                    (my_lights::follow_position(at, turn, *distance, *height, *azimuth), at)
                }
                Placement::Fixed { base, offset, .. } => {
                    let Some(origin) = world.main_origin().filter(|_| world.my_light_awake(light)) else {
                        continue;
                    };
                    let Some((avatar_at, _, _)) = avatar else {
                        continue;
                    };
                    (my_lights::fixed_position(origin, *base, *offset), avatar_at)
                }
            };
            let spot = light.spot.as_ref().map(|spot| {
                let target = self.joint_frame(world, &agent, &spot.aim_joint, now).map(|(at, _)| at);
                let aim = |yaw, pitch| my_lights::spot_rotation(position, target, fallback, yaw, pitch, light.fixed_aim());
                // the handles take the aim without its roll
                (my_lights::rolled(aim(spot.aim_yaw, spot.aim_pitch), spot.roll), aim(0.0, 0.0))
            });
            poses.push(MyLightPose {
                index: n,
                position,
                follow,
                rotation: spot.map(|s| s.0),
                aim_base: spot.map(|s| s.1),
            });
        }
        poses
    }

    fn my_light_candidates(&self, world: &World, view: &LightView, now: Instant, out: &mut Vec<Candidate>) {
        use crate::world::my_lights;
        for pose in self.my_light_poses(world, now, false) {
            let (n, position) = (pose.index, pose.position);
            let light = &world.my_lights.lights.lights[n];
            let (radius, falloff) = my_lights::reach_and_falloff(light.radius, light.falloff);
            let dist = light_dist(position, radius / 1.5, view.eye);
            let color = my_lights::linear_color(light.color, light.intensity);
            if dist >= view.range || color.length_squared() < 0.001 {
                continue;
            }
            let mut projector = None;
            let mut texture = None;
            if let (Some(spot), Some(rotation)) = (&light.spot, pose.rotation) {
                let params = Vec3::new(spot.fov, spot.focus, spot.ambiance);
                texture = Some(world.spot_image(spot).drawn());
                projector = Some(Projector::new(
                    position,
                    rotation,
                    Vec3::splat(my_lights::SPOT_SCALE),
                    radius,
                    params,
                    0,
                ));
            }
            out.push(Candidate {
                worn: pose.follow.is_some(),
                in_view: view.frustum.sphere_visible(position, radius),
                dist,
                // (My Lights bypass the ranking: `select_with_mine`)
                aimed: false,
                key: LightKey::Mine(n as u16),
                light: PointLight {
                    position,
                    radius,
                    color,
                    falloff,
                    projector,
                    // a bulb of no size: nothing of the light's own shadows it
                    source_radius: 0.005,
                    source_id: MINE_SOURCE_ID + n as u32,
                    no_shadows: !light.cast_shadows,
                },
                texture,
            });
        }
    }

    /// How many shadow maps of the `limit` a frame has are free for a light
    /// painting's torches, by the last frame drawn.
    pub fn free_shadow_maps(&self, limit: u8) -> usize {
        self.spot_shadows.free(usize::from(limit).min(MAX_PROJECTOR_SHADOWS))
    }

    /// Give the capture of `probes`, if there is one, its lights: those of
    /// its probe, chosen at the first face and held to the last. `view` is the
    /// frame's, for its switches and its draw distance.
    pub fn probe_lights(
        &mut self,
        world: &World,
        renderer: &mut Renderer,
        view: &LightView,
        placed: &[FrameLight],
        probes: &mut ProbeFrame,
    ) {
        if let Some(capture) = probes.capture {
            if capture.first {
                let mut lights = self.probe_candidates(world, view, placed, &capture, Instant::now());
                let (mut held, mut gobos) = (Vec::new(), Vec::new());
                for c in &mut lights {
                    if let (Some(mut id), Some(p)) = (c.texture, c.light.projector.as_mut()) {
                        // (a gobo on its way: what the view shows meanwhile)
                        if placed_key(c.key) && !self.textures.gobo_ready(&id, view.photo) {
                            let Some(shown) = self.shown_instead(c.key) else {
                                sharpen(p);
                                continue;
                            };
                            id = shown;
                        }
                        p.texture = self.textures.acquire(renderer, id, super::textures::TexSource::Asset);
                        let kept = if gobos::find(&id).is_some() { &mut gobos } else { &mut held };
                        kept.push(id);
                        // (as in the view: `local_lights`)
                        if placed_key(c.key) && (!self.textures.is_settled(&id) || self.textures.is_unavailable(&id)) {
                            sharpen(p);
                        }
                    }
                }
                let shown = |slot| probes.probes.iter().any(|p| p.slot[0] == slot);
                let textures = &mut self.textures;
                self.probe_lights.hold(capture.slot, held, shown, |id| textures.release(&id));
                self.probe_lights.list = lights.iter().map(|c| c.light).collect();
                self.probe_lights.gobos = gobos;
            }
            probes.lights.clone_from(&self.probe_lights.list);
            self.probe_lights.face_given(capture.finish);
        }
        for id in self.probe_lights.textures.values().flatten() {
            self.textures.note_usage(id, PROBED_PIXELS);
        }
    }

    /// The lights of a probe's capture: the nearest to the probe among those
    /// that reach what it draws, wherever the camera is and looks. The
    /// default probe draws the terrain to the horizon: its reach is the
    /// view's. The frame's uniform holds them, however many the view may have.
    fn probe_candidates(
        &self,
        world: &World,
        view: &LightView,
        placed: &[FrameLight],
        capture: &ProbeCapture,
        now: Instant,
    ) -> Vec<Candidate> {
        let from = LightView {
            eye: capture.origin,
            range: if capture.sky_only { view.range } else { capture.reach },
            // (the camera's subject is none of the probe's)
            aim: None,
            aimed: None,
            ..*view
        };
        let shine = world.my_lights_shine();
        let only_mine = shine && world.my_lights.lights.only_mine;
        let mut objects = if view.max_lights > 0 && !only_mine {
            self.light_objects.iter().copied().collect()
        } else {
            Vec::new()
        };
        let mut lights = Vec::new();
        self.light_candidates(world, &from, now, &mut objects, &mut lights);
        let mut mine = Vec::new();
        if view.world_lights && view.max_lights > 0 && shine {
            self.my_light_candidates(world, &from, now, &mut mine);
        }
        // (a cube looks everywhere)
        for c in &mut lights {
            c.in_view = true;
        }
        select_with_placed(
            &mut lights,
            &mut mine,
            view.max_lights.min(MAX_LIGHTS),
            from.aim,
            placed,
            false,
            &mut Order::default(),
        );
        lights
    }

    /// The lights of `objects` that may enter the frame's list, appended to
    /// `lights` (`objects` is left empty). An object that is not loaded
    /// (Advanced › Rendering types) gives no light: its drawing was taken
    /// away, and with it the centre the light would be placed at. Nor does
    /// one loaded again until the sync that draws it lists it
    /// (`ObjGpu::is_light`) and places it, which can come frames after the
    /// option is turned back on. None at all without the world's lights
    /// (`LightView::world_lights`).
    fn light_candidates(&self, world: &World, view: &LightView, now: Instant, objects: &mut Vec<usize>, lights: &mut Vec<Candidate>) {
        if !view.world_lights {
            objects.clear();
            return;
        }
        let eye = view.eye;
        for idx in objects.drain(..) {
            if !world.parcel_object_visible(idx) {
                continue;
            }
            let Some(o) = world.objects.get(idx) else {
                continue;
            };
            let Some(l) = o.extra.light else {
                continue;
            };
            let Some((center, hud, listed)) = self.gpu.get(idx).map(|g| (g.center, g.hud, g.is_light)) else {
                continue;
            };
            if hud || !listed || !gives_light(l.color, l.radius) || self.hidden_types.unloads_object(world, idx) {
                continue;
            }
            // the wearer is looked up only while a switch drops worn lights
            // (with both on, every light is kept: no walk up its links)
            // (the 360° snapshot's "Hide all avatars" also turns the worn
            // lights off, LLFloater360Capture's sRenderAttachedLights)
            let photo_attached = self.attached_lights && !world.photo_isolation.hide_avatars;
            let filtered = !photo_attached || !view.others_attached_lights;
            if filtered && !light_visible(worn(world, o), world.agent_id, photo_attached, view.others_attached_lights) {
                continue;
            }
            let dist = light_dist(center, l.radius, eye);
            // (the draw distance is the camera's, whatever the order)
            if dist >= view.range {
                continue;
            }
            // deferred SL lights reach 1.5x their radius with half the
            // falloff (pipeline.cpp: getLightRadius() * 1.5,
            // getLightFalloff(DEFERRED_LIGHT_FALLOFF = 0.5))
            let radius = (l.radius * 1.5).clamp(0.1, 30.0);
            let mut position = center;
            let mut projector = None;
            let mut texture = None;
            if let Some(image) = o.visual_light_image().filter(|i| !i.texture.is_nil())
                && let Some((pos, rot, _)) = Self::object_transform(world, idx, now, 0)
            {
                // the frustum leaves the prim itself, not its drawn bounds;
                // its texture slot is taken once the light is kept
                position = pos;
                texture = Some(image.texture);
                projector = Some(Projector::new(pos, rot, o.visual_scale(), radius, image.params, 0));
            }
            // the packed light color is already linear (LLLightParams::unpack ->
            // setLinearColor; pipeline.cpp sends getLightLinearColor() as is),
            // times 3.25 for the PBR punctual intensity (multiPointLightF)
            let color = Vec3::new(l.color[0], l.color[1], l.color[2]) * l.color[3] * 3.25;
            // (dark, not left out, in a strobe's picture without who wears it:
            // each of its frames has the same lights)
            let color = if self.replay_gone(world, idx) { Vec3::ZERO } else { color };
            lights.push(Candidate {
                worn: false,
                in_view: view.frustum.sphere_visible(position, radius),
                dist,
                aimed: view.aimed == Some(o.full_id),
                key: LightKey::Object(idx),
                light: PointLight {
                    position,
                    radius,
                    color,
                    falloff: l.falloff * 0.5,
                    projector,
                    source_radius: o.visual_scale().length() * 0.5,
                    source_id: u32::try_from(idx + 1).unwrap_or(0),
                    no_shadows: false,
                },
                texture,
            });
        }
    }

    /// What the studio light `key` shows while a worker makes its next gobo:
    /// the picture it had; None: its round beam.
    fn shown_instead(&self, key: LightKey) -> Option<Uuid> {
        self.light_textures.get(&key).map(|(shown, _)| *shown)
    }

    /// Texture table slot of the texture light `key` projects, held while
    /// the light stays in the light list.
    fn projected_texture(&mut self, renderer: &mut Renderer, key: LightKey, id: Uuid) -> u32 {
        let held = self.light_textures.get(&key).is_some_and(|(held, _)| *held == id);
        // (asked again each frame: a texture met with the table full gets its
        // slot later, a local image may change it)
        let slot = match self.textures.drawn_slot(&id).filter(|_| held) {
            Some(slot) => slot,
            None => self.textures.acquire(renderer, id, super::textures::TexSource::Asset),
        };
        if let Some((old, _)) = self.light_textures.insert(key, (id, slot))
            && old != id
        {
            self.textures.release(&old);
        }
        let pixels = if placed_key(key) { PLACED_PIXELS } else { PROJECTED_PIXELS };
        self.textures.note_usage(&id, pixels);
        slot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(n: usize) -> Option<LightKey> {
        Some(LightKey::Object(n))
    }

    fn object(key: LightKey) -> usize {
        match key {
            LightKey::Object(n) => n,
            LightKey::Mine(_) | LightKey::Placed(_) => usize::MAX,
        }
    }

    /// The list nearest first throughout.
    fn select(lights: &mut Vec<Candidate>, max: usize) {
        super::select(lights, max, None, None, &mut Order::default());
    }

    fn select_with_placed(lights: &mut Vec<Candidate>, max: usize, placed: &[FrameLight]) {
        super::select_with_placed(lights, &mut Vec::new(), max, None, placed, false, &mut Order::default());
    }

    fn select_with_mine(lights: &mut Vec<Candidate>, mine: &mut Vec<Candidate>, max: usize) {
        super::select_with_mine(lights, mine, max, None, None, &mut Order::default());
    }

    /// The list of "Put lights on the camera focus first".
    fn select_by_aim(lights: &mut Vec<Candidate>, max: usize, aim: Vec3) {
        super::select(lights, max, Some(aim), None, &mut Order::default());
    }

    #[test]
    fn other_avatar_lights_can_be_hidden_without_hiding_our_own() {
        let agent = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        // preference off: ours kept, others dropped, unworn kept
        assert!(light_visible(Some(agent), agent, true, false));
        assert!(!light_visible(Some(other), agent, true, false));
        assert!(light_visible(None, agent, true, false));
        assert!(light_visible(Some(other), agent, true, true));
        // photo switch off: every worn light dropped, whatever the preference
        for others in [true, false] {
            assert!(!light_visible(Some(agent), agent, false, others));
            assert!(!light_visible(Some(other), agent, false, others));
            assert!(light_visible(None, agent, false, others));
        }
    }

    /// #2474: the wearer is found from a child prim of an attachment, ours
    /// by the agent id; a seat's linkset is not worn by its sitter.
    #[test]
    fn the_wearer_of_a_light_is_the_avatar_above_its_linkset() {
        let mut w = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for ev in crate::demo::events().into_iter().chain(crate::demo::action_events()) {
            w.apply(ev);
        }
        let own = w.objects.index_of_uuid(&w.agent_id).expect("our avatar");
        let own_local = w.objects.get(own).unwrap().key.local_id;
        let (other, other_id) = w
            .objects
            .avatars()
            .find(|(_, o)| o.full_id != w.agent_id)
            .map(|(_, o)| (o.key.local_id, o.full_id))
            .expect("another demo resident");
        let root = w.objects.index_of_uuid(&crate::demo::action_id(971)).unwrap();
        let child = w.objects.index_of_uuid(&crate::demo::action_id(974)).unwrap();
        let wearer = |w: &World, idx| worn(w, w.objects.get(idx).unwrap());
        assert_eq!((wearer(&w, root), wearer(&w, child)), (None, None));
        // we sit on it: the avatar is the child, the prims stay unworn
        let root_local = w.objects.get(root).unwrap().key.local_id;
        w.objects.get_mut(own).unwrap().parent_id = root_local;
        assert_eq!((wearer(&w, root), wearer(&w, child)), (None, None));
        w.objects.get_mut(own).unwrap().parent_id = 0;
        w.objects.get_mut(root).unwrap().parent_id = other;
        assert_eq!((wearer(&w, root), wearer(&w, child)), (Some(other_id), Some(other_id)));
        w.objects.get_mut(root).unwrap().parent_id = own_local;
        assert_eq!(wearer(&w, child), Some(w.agent_id));
    }

    #[test]
    fn a_projector_keeps_its_shadow_map_while_it_is_a_target() {
        let mut slots = SpotShadowSlots::default();
        let eye = Vec3::ZERO;
        // two targets take the two maps, then fade in over a second
        slots.update(&[k(7), k(9)], eye, 0.1);
        assert_eq!(slots.lights, [k(7), k(9)]);
        assert_eq!(slots.fade, [0.0, 0.0]);
        for _ in 0..5 {
            slots.update(&[k(9), k(7)], eye, 0.1);
        }
        // (whatever their order among the targets)
        assert_eq!(slots.lights, [k(7), k(9)]);
        assert!((slots.fade[0] - 0.5).abs() < 1e-5 && (slots.fade[1] - 0.5).abs() < 1e-5);
        for _ in 0..10 {
            slots.update(&[k(7), k(9)], eye, 0.1);
        }
        assert_eq!(slots.fade, [1.0, 1.0]);
    }

    #[test]
    fn a_new_target_waits_for_the_fade_out_of_the_one_it_replaces() {
        let mut slots = SpotShadowSlots::default();
        let eye = Vec3::ZERO;
        for _ in 0..12 {
            slots.update(&[k(1), k(2)], eye, 0.1);
        }
        // 3 outranks 2: 1 keeps its map, 2 fades out before 3 takes its
        slots.update(&[k(1), k(3)], eye, 0.25);
        assert_eq!(slots.lights, [k(1), k(2)]);
        assert_eq!(slots.fade, [1.0, 0.75]);
        for _ in 0..3 {
            slots.update(&[k(1), k(3)], eye, 0.25);
        }
        assert_eq!(slots.lights, [k(1), k(3)]);
        assert_eq!(slots.fade, [1.0, 0.0]);
        slots.update(&[k(1), k(3)], eye, 0.25);
        assert_eq!(slots.fade, [1.0, 0.25]);
        // a moving camera shortens the fade (2 m in 0.25 s: 8 m/s)
        slots.update(&[k(1), k(3)], Vec3::new(2.0, 0.0, 0.0), 0.25);
        assert_eq!(slots.fade, [1.0, 1.0]);
        // a single target: the other map is given up
        for _ in 0..5 {
            slots.update(&[k(1), None], Vec3::new(2.0, 0.0, 0.0), 0.25);
        }
        assert_eq!(slots.lights, [k(1), None]);
    }

    #[test]
    fn a_camera_jump_cannot_remove_a_full_projector_shadow_in_one_frame() {
        let mut slots = SpotShadowSlots::default();
        for _ in 0..70 {
            slots.update(&[k(1), k(2)], Vec3::ZERO, 0.016);
        }
        assert_eq!(slots.fade, [1.0, 1.0]);
        slots.update(&[k(1), k(3)], Vec3::new(8.0, 0.0, 0.0), 0.016);
        assert_eq!(slots.lights, [k(1), k(2)]);
        assert!((slots.fade[1] - 0.936).abs() < 1e-5);
        // Normal stationary-camera fades still take one second.
        slots.update(&[k(1), k(3)], Vec3::new(8.0, 0.0, 0.0), 0.016);
        assert!((slots.fade[1] - 0.920).abs() < 1e-5);
    }

    #[test]
    fn nearby_projectors_keep_their_shadow_maps_until_a_clear_priority_change() {
        let slots = SpotShadowSlots {
            lights: vec![k(1), k(2)],
            fade: vec![1.0, 1.0],
            ..Default::default()
        };
        for incoming in [0.98, 1.01, 1.04, 1.01, 0.98] {
            let mut ranked = [
                (incoming, LightKey::Object(3)),
                (1.0, LightKey::Object(1)),
                (0.99, LightKey::Object(2)),
            ];
            let targets = slots.targets(&mut ranked, 2, 0);
            assert!(targets.contains(&k(1)) && targets.contains(&k(2)));
        }
        let mut ranked = [(1.11, LightKey::Object(3)), (1.0, LightKey::Object(1)), (0.99, LightKey::Object(2))];
        let targets = slots.targets(&mut ranked, 2, 0);
        assert!(targets.contains(&k(1)) && targets.contains(&k(3)));
    }

    #[test]
    fn projector_shadow_retention_never_keeps_a_missing_candidate() {
        let slots = SpotShadowSlots {
            lights: vec![k(1), k(2)],
            ..Default::default()
        };
        assert_eq!(slots.targets(&mut [(0.3, LightKey::Object(3))], 2, 0)[..2], [k(3), None]);
        assert_eq!(slots.targets(&mut [], 2, 0), [None; MAX_PROJECTOR_SHADOWS]);
    }

    #[test]
    fn ten_projector_shadows_keep_distinct_slots_and_follow_budget_changes() {
        let targets: Vec<_> = (0..10).map(k).collect();
        let mut slots = SpotShadowSlots::default();
        for _ in 0..12 {
            slots.update(&targets, Vec3::ZERO, 0.1);
        }
        assert_eq!(slots.lights, targets);
        assert!(slots.fade.iter().all(|&fade| fade == 1.0));
        let reversed: Vec<_> = targets.iter().rev().copied().collect();
        slots.update(&reversed, Vec3::ZERO, 0.1);
        assert_eq!(slots.lights, targets, "ranking changes cannot move retained maps");
        slots.update(&targets[..2], Vec3::ZERO, 0.1);
        assert_eq!(slots.lights, targets[..2]);
        slots.update(&targets, Vec3::ZERO, 0.1);
        assert_eq!(slots.lights, targets);
        assert_eq!(slots.fade[..2], [1.0, 1.0]);
        assert!(slots.fade[2..].iter().all(|&fade| fade == 0.0));
    }

    /// A camera at `eye` looking along `forward`, 60° of vertical field, 16:9.
    fn camera(eye: Vec3, forward: Vec3) -> LightView {
        let fov = 60f32.to_radians();
        let view = glam::camera::rh::view::look_to_mat4(eye, forward, Vec3::Z);
        let proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(fov, 16.0 / 9.0, 0.1);
        LightView {
            eye,
            forward,
            frustum: CullView::new(proj * view, eye, 900.0, fov),
            range: 128.0,
            dt: 0.016,
            projector_shadows: true,
            projector_shadow_limit: 2,
            painted_maps: 0,
            placed_shadows: true,
            world_lights: true,
            others_attached_lights: true,
            max_lights: MAX_LIGHTS,
            aim: None,
            aimed: None,
            photo: false,
            steady: false,
        }
    }

    /// The studio lights of a photographer at `view`'s camera, `spots` of
    /// them spots, as the app gives them to the frame.
    fn placed(view: &LightView, count: usize, spots: usize) -> Vec<FrameLight> {
        use crate::snapshot::placed_lights::{Kind, PlacedLights, Stage};
        let stage = Stage {
            origin: (0, 0),
            avatar: (view.eye, glam::Quat::IDENTITY),
            podium: None,
            near: view.eye,
            range: view.range,
        };
        let mut lights = PlacedLights::default();
        for _ in 0..count {
            lights.add(&stage, view.eye, view.eye + view.forward * 3.0).expect("room");
        }
        for l in &mut lights.lights[..spots] {
            l.kind = Kind::Spot;
        }
        lights.frame_lights(&stage, 0, false, &|_| None)
    }

    /// The studio lights are in the list whatever the user's maximum, before
    /// the world's, which keep theirs as far as the shaders' list allows.
    #[test]
    fn the_studio_lights_come_first_and_over_the_maximum() {
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let mut studio = placed(&view, 8, 2);
        let texture = Uuid::from_u128(5);
        studio[0].texture = Some(texture);
        for (max, world) in [(0, 0), (8, 8), (62, 56), (MAX_LIGHTS, 56)] {
            let mut lights: Vec<Candidate> = (0..80)
                .map(|i| candidate(&view, i, view.eye + Vec3::X * (1.0 + i as f32), 1.0))
                .collect();
            select_with_placed(&mut lights, max, &studio);
            assert_eq!(lights.len(), 8 + world, "at a maximum of {max}");
            assert!(lights[..8].iter().all(|c| is_placed(&c.light)));
            assert_eq!(lights[0].texture, Some(texture), "a slot is asked for it");
            assert!(lights[1..8].iter().all(|c| c.texture.is_none()));
            assert!(
                lights[8..].iter().enumerate().all(|(i, c)| c.key == LightKey::Object(i)),
                "the nearest kept"
            );
            // (each followed on its own from a frame to the next)
            let ids: std::collections::HashSet<LightKey> = lights.iter().map(|c| c.key).collect();
            assert_eq!(ids.len(), lights.len());
        }
        // with none, the list is as it was
        let world = |view: &LightView| vec![candidate(view, 1, view.eye + Vec3::X, 1.0), candidate(view, 0, view.eye, 1.0)];
        let (mut with, mut without) = (world(&view), world(&view));
        select_with_placed(&mut with, 1, &[]);
        select(&mut without, 1);
        assert_eq!(
            with.iter().map(|c| c.key).collect::<Vec<_>>(),
            without.iter().map(|c| c.key).collect::<Vec<_>>()
        );
    }

    /// The studio lights, then My Lights, then the world's; the studio's are
    /// over the maximum, My Lights are not. A My Light is never taken for a
    /// studio light: its spot follows the projectors' setting, and one set to
    /// cast no shadow asks for no map.
    #[test]
    fn studio_lights_then_my_lights_then_the_worlds() {
        // the light of a moment takes the place of a lamp of the world
        let list = |marks: &[u32]| -> Vec<PointLight> {
            let view = camera(Vec3::ZERO, Vec3::X);
            let light = |mark: &u32| PointLight {
                source_id: *mark,
                ..candidate(&view, 0, Vec3::X, 1.0).light
            };
            marks.iter().map(light).collect()
        };
        let mut marks: Vec<u32> = (1..=MAX_LIGHTS as u32).collect();
        marks[MAX_LIGHTS - 1] = MINE_SOURCE_ID;
        marks[MAX_LIGHTS - 2] = MINE_SOURCE_ID + 1;
        let shadow = |light: usize| {
            Some(SpotShadow {
                light: light as u32,
                fade: 1.0,
            })
        };
        let mut shadows = [shadow(0), shadow(MAX_LIGHTS - 3), shadow(MAX_LIGHTS - 1)];
        let mut lights = list(&marks);
        make_room(&mut lights, &mut shadows, &mut Vec::new());
        marks.remove(MAX_LIGHTS - 3);
        assert_eq!(lights.iter().map(|l| l.source_id).collect::<Vec<_>>(), marks);
        assert_eq!(shadows.map(|s| s.map(|s| s.light)), [Some(0), None, Some(MAX_LIGHTS as u32 - 2)]);
        // room already: nothing goes; none but mine: one of them has to
        make_room(&mut lights, &mut shadows, &mut Vec::new());
        assert_eq!(lights.len(), MAX_LIGHTS - 1);
        let mut mine = list(&[MINE_SOURCE_ID; MAX_LIGHTS]);
        make_room(&mut mine, &mut [], &mut Vec::new());
        assert_eq!(mine.len(), MAX_LIGHTS - 1);

        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let studio = placed(&view, 2, 1);
        let mut spot = candidate(&view, 0, view.eye + Vec3::X * 5.0, 5.0);
        spot.key = LightKey::Mine(0);
        spot.light.source_id = MINE_SOURCE_ID;
        spot.light.projector = Some(Projector::new(
            spot.light.position,
            glam::Quat::IDENTITY,
            Vec3::ONE,
            7.5,
            Vec3::new(1.5, 0.0, 0.0),
            0,
        ));
        for (max, world) in [(0, 0), (1, 0), (3, 2), (MAX_LIGHTS, MAX_LIGHTS - 3)] {
            let mut lights: Vec<Candidate> = (0..80)
                .map(|i| candidate(&view, i, view.eye + Vec3::X * (1.0 + i as f32), 1.0))
                .collect();
            super::select_with_placed(&mut lights, &mut vec![spot], max, None, &studio, false, &mut Order::default());
            let my = usize::from(max > 0);
            assert_eq!(lights.len(), 2 + my + world, "at a maximum of {max}");
            assert!(lights[..2].iter().all(|c| matches!(c.key, LightKey::Placed(_))));
            assert!(lights[2..2 + my].iter().all(|c| c.key == LightKey::Mine(0)));
            assert!(lights[2 + my..].iter().all(|c| matches!(c.key, LightKey::Object(_))));
        }
        assert!(!is_placed(&spot.light));
        let weight = shadow_weight(&spot.light, &view).expect("in front of the camera");
        assert!(weight < PLACED_PRIORITY);
        let off = LightView {
            projector_shadows: false,
            ..view
        };
        assert_eq!(shadow_weight(&spot.light, &off), None);
        spot.light.no_shadows = true;
        assert_eq!(shadow_weight(&spot.light, &view), None);
    }

    /// The projectors' shadows turned off while a studio light has its own:
    /// the world's go at once, the studio light's stays as it is.
    #[test]
    fn the_worlds_projectors_give_their_maps_back_at_once() {
        let view = camera(Vec3::ZERO, Vec3::X);
        let key = LightKey::Placed(placed(&view, 1, 1)[0].light.source_id);
        assert!(placed_key(key) && !placed_key(LightKey::Object(0)) && !placed_key(LightKey::Object(1 << 24)));
        assert!(!placed_key(LightKey::Mine(0)));
        let spot = Some(key);
        let mut slots = SpotShadowSlots {
            lights: vec![k(3), spot, None, Some(LightKey::Mine(9))],
            fade: vec![1.0, 0.6, 0.0, 0.3],
            ..Default::default()
        };
        slots.clear_world();
        assert_eq!(slots.lights, [None, spot, None, None]);
        assert_eq!(slots.fade, [0.0, 0.6, 0.0, 0.0]);
    }

    /// As many studio lights with a beam as there can be (spots here): each
    /// has a shadow map of its own.
    #[test]
    fn every_studio_spot_has_a_shadow_map() {
        use std::collections::HashSet;
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let mut lights = Vec::new();
        select_with_placed(&mut lights, MAX_LIGHTS, &placed(&view, 8, 8));
        let mut ranked: Vec<(f32, LightKey)> = lights
            .iter()
            .filter_map(|c| Some((shadow_weight(&c.light, &view)?, c.key)))
            .collect();
        let mut slots = SpotShadowSlots::default();
        let targets = slots.targets(&mut ranked, 8, 0);
        slots.update(&targets[..8], view.eye, view.dt);
        let held: HashSet<LightKey> = slots.lights.iter().copied().flatten().collect();
        assert_eq!(held.len(), 8);
        assert_eq!(held, lights.iter().map(|c| c.key).collect::<HashSet<_>>());
    }

    /// The frames of a light painting are compared: a shadow that fades in over
    /// them would differ from one to the next, and a torch there for one frame
    /// would never have its own.
    #[test]
    fn a_steady_frame_gives_its_shadow_at_once() {
        let mut slots = SpotShadowSlots {
            lights: vec![k(3), k(4), None],
            fade: vec![0.4, 1.0, 0.0],
            ..Default::default()
        };
        slots.at_once(&[k(4), k(7), None]);
        let held = |slots: &SpotShadowSlots, idx| slots.lights.iter().position(|l| *l == k(idx)).map(|k| slots.fade[k]);
        assert_eq!(held(&slots, 4), Some(1.0));
        assert_eq!(held(&slots, 7), Some(1.0));
        assert_eq!(held(&slots, 3), None, "the one it replaces goes at once");
        // (a map keeps its projector: the renderer draws it again otherwise)
        assert_eq!(slots.lights[1], k(4));
        slots.at_once(&[k(4), k(8), k(9)]);
        assert_eq!(slots.lights[1], k(4));
        assert!(held(&slots, 7).is_none() && slots.fade == [1.0; 3]);
    }

    /// A painted torch has a map while one is free, and never one a lamp of
    /// the scene holds.
    #[test]
    fn a_painted_torch_never_takes_a_lamps_map() {
        use crate::snapshot::painting::lamps::{Lamp, frame_light};
        use crate::snapshot::placed_lights::Space;
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let torch = Lamp {
            at: glam::DVec3::new(130.0, 128.0, 25.0),
            aim: glam::DVec3::new(132.0, 128.0, 25.0),
            color: Vec3::ONE,
            reach: 3.0,
            torch: true,
        };
        let torch = frame_light(&torch, 0, &Space::World { origin: (0, 0) }, 0);
        let mut lamps: Vec<Candidate> = (0..16)
            .map(|i| {
                let mut c = candidate(&view, i, view.eye + Vec3::X * (30.0 + i as f32), 1.0);
                c.light.projector = Some(Projector::new(
                    c.light.position,
                    glam::Quat::IDENTITY,
                    Vec3::ONE,
                    1.5,
                    Vec3::new(1.5, 0.0, 0.0),
                    0,
                ));
                c
            })
            .collect();
        select_with_placed(&mut lamps, MAX_LIGHTS, &[torch]);
        assert_eq!(lamps.len(), 17);
        let painted = LightKey::Placed(torch.light.source_id);
        let ranked = |lamps: &[Candidate]| -> Vec<(f32, LightKey)> {
            let weighed = lamps.iter().filter_map(|c| Some((shadow_weight(&c.light, &view)?, c.key)));
            weighed.collect()
        };
        let slots = SpotShadowSlots::default();
        let full = slots.targets(&mut ranked(&lamps), 16, 0);
        assert!(!full.contains(&Some(painted)), "{full:?}");
        // but one kept for it
        let kept = slots.targets(&mut ranked(&lamps), 16, 8);
        assert!(kept.contains(&Some(painted)), "{kept:?}");
        assert_eq!(kept.iter().flatten().count(), 9, "nor do the scene's lamps take those");
        let some = slots.targets(&mut ranked(&lamps[..14]), 16, 0);
        assert!(some.contains(&Some(painted)), "{some:?}");
        // and what is free is counted without the torches of the last frame
        let mut slots = SpotShadowSlots::default();
        slots.at_once(&some);
        assert_eq!(slots.lights.iter().flatten().count(), 14);
        assert_eq!(slots.free(16), 3);
        assert_eq!(slots.free(10), 0);
        assert_eq!(SpotShadowSlots::default().free(8), 8);
    }

    /// A studio light with a beam (a spot here) takes a shadow map before the
    /// world's projectors, from behind the camera too, and with their shadows
    /// off it is alone.
    #[test]
    fn a_studio_spot_takes_a_shadow_map_first() {
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let mut prim = candidate(&view, 3, view.eye + Vec3::X * 4.0, 10.0);
        prim.light.projector = Some(Projector::new(
            prim.light.position,
            glam::Quat::IDENTITY,
            Vec3::ONE,
            15.0,
            Vec3::new(1.5, 0.0, 0.0),
            0,
        ));
        let mut mine = placed(&view, 2, 1);
        mine[0].light.position = view.eye - Vec3::X * 40.0;
        let ranked = |view: &LightView| {
            let mut lights = vec![prim];
            select_with_placed(&mut lights, MAX_LIGHTS, &mine);
            let mut ranked: Vec<(f32, LightKey)> = lights
                .iter()
                .filter_map(|c| Some((shadow_weight(&c.light, view)?, c.key)))
                .collect();
            let slots = SpotShadowSlots {
                // (the prim's projector holds a map already: 20 % more for it)
                lights: vec![k(3)],
                fade: vec![1.0],
                ..Default::default()
            };
            slots.targets(&mut ranked, 2, 0)[..2].to_vec()
        };
        let spot = Some(LightKey::Placed(mine[0].light.source_id));
        assert_eq!(ranked(&view), [spot, k(3)], "the bulb asks for none");
        let off = LightView {
            projector_shadows: false,
            ..view
        };
        assert_eq!(ranked(&off), [spot, None], "the world's projectors stay without shadows");
        let unlit = LightView {
            placed_shadows: false,
            ..off
        };
        assert_eq!(ranked(&unlit), [None, None], "the photo's shadows off");
    }

    fn candidate(view: &LightView, idx: usize, position: Vec3, radius: f32) -> Candidate {
        Candidate {
            worn: false,
            in_view: view.frustum.sphere_visible(position, radius * 1.5),
            dist: light_dist(position, radius, view.eye),
            key: LightKey::Object(idx),
            aimed: false,
            light: PointLight {
                position,
                radius: radius * 1.5,
                color: Vec3::ONE,
                falloff: 0.0,
                projector: None,
                source_radius: 0.0,
                source_id: 0,
                no_shadows: false,
            },
            texture: None,
        }
    }

    /// #1032: a crowd's worn lights around and behind the camera no longer
    /// push out the lights it looks at, whichever way it turns.
    #[test]
    fn the_lights_in_view_come_before_nearer_ones_out_of_it() {
        for forward in [Vec3::X, Vec3::NEG_Y, Vec3::new(1.0, 0.0, -1.0).normalize()] {
            let view = camera(Vec3::new(128.0, 128.0, 25.0), forward);
            let side = forward.cross(Vec3::Z).normalize_or(Vec3::Y);
            let mut lights = Vec::new();
            // 80 small worn lights within 4 m behind the camera
            for i in 0..80 {
                let p = view.eye - forward * (3.0 + (i % 8) as f32 * 0.1) + side * ((i / 8) as f32 * 0.3 - 1.5);
                lights.push(candidate(&view, i, p, 0.5));
            }
            // 10 lights 5 to 20 m in front of it
            for i in 0..10 {
                let p = view.eye + forward * (5.0 + i as f32 * 1.5) + side * (i as f32 - 5.0) * 0.5;
                lights.push(candidate(&view, 100 + i, p, 3.0));
            }
            select(&mut lights, MAX_LIGHTS);
            assert_eq!(lights.len(), MAX_LIGHTS);
            let kept: Vec<usize> = lights.iter().map(|c| object(c.key)).collect();
            assert_eq!(kept[..10], (100..110).collect::<Vec<_>>(), "looking along {forward}");
            // the room left goes to the nearest of the others
            assert!(lights[10..].iter().all(|c| !c.in_view && c.key < LightKey::Object(100)));
            assert!(lights[10..].windows(2).all(|w| w[0].dist <= w[1].dist));
        }
    }

    /// My Lights come first and outlast a crowd of prim lights, at most
    /// `MAX_IN_FRAME` of them, and the light limit still holds.
    #[test]
    fn my_lights_survive_a_crowd_of_prim_lights_within_their_cap() {
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let crowd = || -> Vec<Candidate> {
            (0..80)
                .map(|i| candidate(&view, i, view.eye + Vec3::X * (2.0 + i as f32 * 0.1), 1.0))
                .collect()
        };
        let mine = |count: u16| -> Vec<Candidate> {
            (0..count)
                .map(|n| Candidate {
                    key: LightKey::Mine(n),
                    ..candidate(&view, 0, view.eye + Vec3::X * (30.0 + f32::from(n)), 1.0)
                })
                .collect()
        };
        let (mut lights, mut my) = (crowd(), mine(3));
        select_with_mine(&mut lights, &mut my, MAX_LIGHTS);
        assert_eq!(lights.len(), MAX_LIGHTS);
        assert_eq!(
            lights[..3].iter().map(|c| c.key).collect::<Vec<_>>(),
            (0..3).map(LightKey::Mine).collect::<Vec<_>>()
        );
        assert!(my.is_empty());
        // more than the cap: the first eight of the window's order
        let (mut lights, mut my) = (crowd(), mine(12));
        select_with_mine(&mut lights, &mut my, MAX_LIGHTS);
        let kept = lights.iter().filter(|c| matches!(c.key, LightKey::Mine(_))).count();
        assert_eq!(kept, crate::world::my_lights::MAX_IN_FRAME);
        assert_eq!(lights.len(), MAX_LIGHTS);
        // a small limit: My Lights first, then the prim lights
        let (mut lights, mut my) = (crowd(), mine(3));
        select_with_mine(&mut lights, &mut my, 4);
        assert_eq!(lights.len(), 4);
        assert_eq!(lights[3].key, LightKey::Object(0));
        let (mut lights, mut my) = (crowd(), mine(3));
        select_with_mine(&mut lights, &mut my, 0);
        assert!(lights.is_empty());
        // worn lights first: the farthest of twelve, out of view, still kept
        let (mut lights, mut my) = (crowd(), mine(12));
        my[11].worn = true;
        my[11].in_view = false;
        select_with_mine(&mut lights, &mut my, MAX_LIGHTS);
        assert_eq!(lights[0].key, LightKey::Mine(11));
    }

    /// "Put lights on the camera focus first": the lights that light the
    /// subject come first, however far the camera stands; studio lights keep
    /// their place before them, and take none of the user's maximum.
    #[test]
    fn by_the_aim_the_lights_on_the_subject_are_kept() {
        // the camera 60 m from the subject, looking at it along +X
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let aim = view.eye + Vec3::X * 60.0;
        // 20 lamps within 5 m of the subject (12 m of reach), and 10 nearer
        // the camera, whose small reach does not touch the subject
        let mut all: Vec<Candidate> = (0..20)
            .map(|i| candidate(&view, i, aim + Vec3::Y * (i as f32 - 10.0) * 0.5, 8.0))
            .collect();
        all.extend((0..10).map(|i| candidate(&view, 100 + i, view.eye + Vec3::X * (5.0 + i as f32), 1.0)));
        let mut lights = all.clone();
        select_by_aim(&mut lights, 20, aim);
        assert!(lights.iter().all(|c| object(c.key) < 20), "the subject's lights, not the camera's");
        assert_eq!(object(lights[0].key), 10, "the one at the subject before the others");
        let mut lights = all.clone();
        select(&mut lights, 10);
        assert!(lights.iter().all(|c| object(c.key) >= 100), "without an aim, the camera's");
        let mut lights = all;
        let mine = placed(&view, 2, 1);
        super::select_with_placed(&mut lights, &mut Vec::new(), 3, Some(aim), &mine, false, &mut Order::default());
        assert!(lights[..2].iter().all(|c| is_placed(&c.light)));
        assert_eq!(lights[2..].iter().map(|c| object(c.key)).collect::<Vec<_>>(), [10, 9, 11]);
    }

    #[test]
    fn influence_follows_brightness_and_reach_not_distance_alone() {
        let view = camera(Vec3::ZERO, Vec3::X);
        let aim = Vec3::new(20.0, 0.0, 0.0);
        let lamp = |position: Vec3, radius: f32, color: Vec3| {
            let mut c = candidate(&view, 0, position, radius);
            c.light.color = color;
            influence(&c.light, aim)
        };
        // a faint lamp 1 m away (3 m of reach), a bright one 10 m away (30 m)
        let near_faint = lamp(aim + Vec3::X, 2.0, Vec3::splat(0.1));
        let far_bright = lamp(aim + Vec3::X * 10.0, 20.0, Vec3::splat(3.0));
        assert!(far_bright > near_faint && near_faint > 0.0);
        // none beyond its reach
        assert_eq!(lamp(aim + Vec3::X * 31.0, 20.0, Vec3::splat(3.0)), 0.0);
        // the colour counts as the eye sees it: green outweighs blue
        assert!(lamp(aim, 5.0, Vec3::Y) > lamp(aim, 5.0, Vec3::Z));
        // a light on the subject beats the same one farther off
        assert!(lamp(aim, 5.0, Vec3::ONE) > lamp(aim + Vec3::X * 4.0, 5.0, Vec3::ONE));
    }

    /// A grid of 4 by 16 lamps 2 m apart seen from one end, as
    /// AURORA_DEMO_LIGHT_GRID: with a low limit the lamps kept are one group
    /// about the subject, none left lit beside the camera.
    #[test]
    fn by_the_aim_the_kept_lights_are_one_group_about_the_subject() {
        let aim = Vec3::new(2.0, 16.0, 0.0);
        let view = camera(Vec3::new(3.0, -12.0, 16.0), Vec3::new(0.0, 1.0, -0.6).normalize());
        let place = |i: usize| Vec3::new((i % 4) as f32 * 2.0, (i / 4) as f32 * 2.0, 0.0);
        for max in [1, 7, 16, 40] {
            let mut lights: Vec<Candidate> = (0..64).map(|i| candidate(&view, i, place(i), 2.0)).collect();
            select_by_aim(&mut lights, max, aim);
            let farthest_kept = lights.iter().map(|c| c.light.position.distance(aim)).fold(0.0, f32::max);
            // no lamp is left out that is well inside the group kept
            let kept: Vec<usize> = lights.iter().map(|c| object(c.key)).collect();
            for i in (0..64).filter(|i| !kept.contains(i)) {
                assert!(place(i).distance(aim) + 0.5 > farthest_kept, "{max}: lamp {i} left out");
            }
        }
    }

    /// With one light allowed, the lamp aimed at is the one lit, whatever its
    /// colour: the demo grid's four, side by side.
    #[test]
    fn the_light_aimed_at_is_kept_whatever_its_colour() {
        let colours = [Vec3::ONE, Vec3::X * 0.8, Vec3::Y * 0.8, Vec3::Z * 0.8];
        let place = |i: usize| Vec3::new(i as f32 * 2.0, 0.0, 0.0);
        let view = camera(Vec3::new(3.0, -12.0, 16.0), Vec3::new(0.0, 1.0, -0.6).normalize());
        for aimed in 0..4 {
            let mut lights: Vec<Candidate> = (0..4)
                .map(|i| {
                    let mut c = candidate(&view, i, place(i), 2.0);
                    c.light.color = colours[i] * 3.25;
                    c.light.falloff = 0.375;
                    c.aimed = i == aimed;
                    c
                })
                .collect();
            select_by_aim(&mut lights, 1, place(aimed));
            assert_eq!(object(lights[0].key), aimed);
        }
    }

    #[test]
    fn lights_that_miss_the_aim_follow_by_distance_from_it() {
        let view = camera(Vec3::ZERO, Vec3::X);
        let aim = Vec3::new(500.0, 0.0, 0.0);
        let lamp = |idx: usize, x: f32, radius: f32| candidate(&view, idx, Vec3::X * x, radius);
        // one far from the aim that does light it (a wide reach) comes first
        let mut lights = vec![lamp(0, -3.0, 1.0), lamp(1, 30.0, 1.0), lamp(2, 10.0, 1.0), lamp(3, -8.0, 400.0)];
        select_by_aim(&mut lights, 4, aim);
        assert_eq!(lights.iter().map(|c| object(c.key)).collect::<Vec<_>>(), [3, 1, 2, 0]);
    }

    /// A list past the uniform's 64: the aim says which lights are kept and
    /// which are the uniform's; the others stand in blocks from the camera, as
    /// without an aim.
    #[test]
    fn a_long_list_keeps_the_aims_lights_in_blocks_from_the_camera() {
        let view = camera(Vec3::ZERO, Vec3::X);
        let aim = Vec3::X * 60.0;
        // 200 lamps about the subject, and 200 beside the camera
        let about = |middle: Vec3, i: usize| middle + Vec3::new((i % 10) as f32, (i / 10) as f32 - 10.0, 0.0) * 0.5;
        let mut all: Vec<Candidate> = (0..200).map(|i| candidate(&view, i, about(aim, i), 2.0)).collect();
        all.extend((0..200).map(|i| candidate(&view, 1000 + i, about(Vec3::X * 5.0, i), 2.0)));
        let mut plain = all.clone();
        select_by_aim(&mut plain, 200, aim);
        let mut lights = all;
        super::select(&mut lights, 200, Some(aim), Some(MAX_LIGHTS), &mut Order::default());
        assert!(lights.iter().all(|c| object(c.key) < 200), "the subject's lights alone");
        let numbers = |lights: &[Candidate]| lights.iter().map(|c| object(c.key)).collect::<Vec<_>>();
        assert_eq!(
            numbers(&lights[..64]),
            numbers(&plain[..64]),
            "the uniform's: the most on the subject"
        );
        assert!(lights[64..].is_sorted_by_key(place), "the others: grouped from the camera");
        assert_ne!(numbers(&lights), numbers(&plain));
        let (mut kept, mut wanted) = (numbers(&lights), numbers(&plain));
        kept.sort_unstable();
        wanted.sort_unstable();
        assert_eq!(kept, wanted, "and none is lost");
    }

    /// Lamps at one spot that become one light count as all of them at the
    /// aim, and are the light aimed at when one of them is.
    #[test]
    fn a_merged_light_keeps_its_place_at_the_aim() {
        let view = camera(Vec3::ZERO, Vec3::X);
        let aim = Vec3::X * 20.0;
        let lamp = |idx: usize, y: f32, aimed: bool| {
            let mut c = candidate(&view, idx, aim + Vec3::Y * y, 4.0);
            c.aimed = aimed;
            c
        };
        // one lamp near the aim, three on a spot a little further
        let first = |aimed: bool, near: f32| {
            let mut lights = vec![
                lamp(0, near, false),
                lamp(1, -3.0, false),
                lamp(2, -3.0, aimed),
                lamp(3, -3.0, false),
            ];
            merge(&mut lights, &mut HashMap::new());
            assert_eq!(lights.len(), 2);
            select_by_aim(&mut lights, 1, aim);
            object(lights[0].key)
        };
        assert_eq!(first(false, 1.8), 1, "three lamps light it more than one a little nearer");
        assert_eq!(first(false, 0.0), 0, "one lamp at the aim more than three further off");
        assert_eq!(first(true, 0.0), 1, "the second of the three is aimed at");
    }

    /// My Lights keep their own in a list past the uniform's 64: they stand
    /// among its first lights after the studio's, those that cast no shadow
    /// too, and the grouped lamps start with the block after them.
    #[test]
    fn my_lights_stay_among_the_first_of_a_long_list() {
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let studio = placed(&view, 3, 0);
        let mut mine: Vec<Candidate> = (0..4u16)
            .map(|n| Candidate {
                key: LightKey::Mine(n),
                ..candidate(&view, 0, view.eye + Vec3::X * 30.0, 1.0)
            })
            .collect();
        mine[1].light.no_shadows = true;
        let mut lights: Vec<Candidate> = (0..300)
            .map(|i| candidate(&view, i, view.eye + Vec3::X * (2.0 + i as f32 * 0.1), 1.0))
            .collect();
        let world = lights.clone();
        let mut order = Order::default();
        super::select_with_placed(&mut lights, &mut mine, 200, None, &studio, true, &mut order);
        unshadowed_last(&mut lights);
        assert_eq!(lights.len(), 3 + 200);
        assert!(lights[..3].iter().all(|c| is_placed(&c.light)));
        let mine = |n: u16| LightKey::Mine(n);
        assert_eq!([lights[3].key, lights[4].key, lights[5].key], [mine(0), mine(2), mine(3)]);
        assert_eq!(lights[63].key, mine(1), "the last of the uniform's, not of the list");
        assert!(
            lights[6..63].iter().enumerate().all(|(i, c)| object(c.key) == i),
            "then the nearest"
        );
        assert!(lights[64..].is_sorted_by_key(place));
        let mut kept: Vec<usize> = lights[6..].iter().map(|c| object(c.key)).filter(|i| *i < 300).collect();
        kept.sort_unstable();
        assert!(kept.into_iter().eq(0..196), "the maximum counts My Lights");
        // a list that fits the uniform is as it was: they are its last
        let (mut lights, mut few) = (world, vec![lights[63], lights[3]]);
        super::select_with_placed(&mut lights, &mut few, 10, None, &studio, true, &mut order);
        unshadowed_last(&mut lights);
        assert_eq!((lights.len(), lights[3].key, lights[12].key), (13, mine(0), mine(1)));
    }

    /// What is kept by a light's place follows it when a light before it goes.
    #[test]
    fn a_merged_lamp_keeps_its_part_when_one_before_it_goes() {
        let view = camera(Vec3::ZERO, Vec3::X);
        for full in [MAX_LIGHTS, LIST] {
            let mut lights: Vec<PointLight> = (0..full).map(|i| candidate(&view, i, Vec3::X, 1.0).light).collect();
            // the last two are My Lights: the lamp before them goes
            for light in &mut lights[full - 2..] {
                light.source_id = MINE_SOURCE_ID;
            }
            let at = full as u32;
            let mut merged = vec![(3, 0.5), (at - 3, 0.25), (at - 1, 0.1)];
            make_room(&mut lights, &mut [], &mut merged);
            assert_eq!(lights.len(), full - 1);
            assert!(lights[full - 3..].iter().all(|l| l.source_id == MINE_SOURCE_ID));
            assert_eq!(merged, [(3, 0.5), (at - 2, 0.1)]);
        }
        let mut lights: Vec<PointLight> = (0..65).map(|i| candidate(&view, i, Vec3::X, 1.0).light).collect();
        make_room(&mut lights, &mut [], &mut Vec::new());
        assert_eq!(lights.len(), 65, "a long list has room");
    }

    /// Lamps of one hue at one spot are one light of all their colours, named by
    /// the first; whatever else differs keeps two lights apart.
    #[test]
    fn lamps_at_one_spot_become_one_light() {
        let view = camera(Vec3::ZERO, Vec3::X);
        let at = Vec3::new(5.0, 1.0, 2.0);
        let lamp = |idx: usize, change: &dyn Fn(&mut PointLight)| {
            let mut c = candidate(&view, idx, at, 3.0);
            c.light.color = Vec3::new(1.0, 2.0, 4.0);
            c.light.source_id = idx as u32 + 1;
            change(&mut c.light);
            c
        };
        let projector = Projector::new(at, glam::Quat::IDENTITY, Vec3::ONE, 4.5, Vec3::X, 0);
        let mut lights = vec![
            lamp(3, &|_| {}),
            lamp(4, &|l| l.radius += 0.5),
            lamp(5, &|l| l.position.x += 0.000_01),
            lamp(6, &|l| l.falloff = 0.5),
            lamp(7, &|l| l.source_radius = 0.1),
            lamp(8, &|l| l.position.x += 0.005),
            lamp(9, &|l| l.projector = Some(projector)),
            lamp(10, &|l| l.projector = Some(projector)),
            lamp(11, &|l| l.position.x = f32::NAN),
            lamp(12, &|l| l.position.x = f32::NAN),
            lamp(13, &|l| l.color = Vec3::X),
            lamp(14, &|l| l.color *= 0.3),
            lamp(15, &|l| l.color = Vec3::new(1.0, 1.0, 0.0)),
            lamp(16, &|l| l.color = Vec3::X * 0.7),
            lamp(17, &|l| l.color = Vec3::ZERO),
        ];
        let mut spots = HashMap::new();
        let merged = merge(&mut lights, &mut spots);
        let kept: Vec<usize> = lights.iter().map(|c| object(c.key)).collect();
        assert_eq!(kept, [3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 15, 17]);
        assert!(lights[0].light.color.abs_diff_eq(Vec3::new(1.0, 2.0, 4.0) * 2.3, 1e-5));
        assert_eq!((lights[0].light.position, lights[0].light.source_id), (at, 4));
        assert!(lights[1..9].iter().all(|c| c.light.color == Vec3::new(1.0, 2.0, 4.0)));
        // (a red one and a yellow one stay two: their highlights saturate apart)
        assert!(lights[9].light.color.abs_diff_eq(Vec3::X * 1.7, 1e-5));
        assert_eq!(lights[10].light.color, Vec3::new(1.0, 1.0, 0.0));
        assert!(spots.is_empty(), "the next frame starts anew");
        // the strongest of each: one of the three lamps (1, 1 and 0.3), one of two
        assert_eq!(merged.iter().map(|m| object(m.0)).collect::<Vec<_>>(), [3, 13]);
        for ((_, part), of) in merged.iter().zip([2.3, 1.7]) {
            assert!((part * of - 1.0).abs() < 1e-5, "{part}");
        }
        lights.swap(0, 11);
        let places: Vec<u32> = in_the_list(&merged, &lights).iter().map(|m| m.0).collect();
        assert_eq!(places, [9, 11], "by their places in the list");
        assert!(in_the_list(&merged, &lights[1..9]).is_empty(), "some are past its end");
    }

    /// The blocks of a list past the uniform's lights are small: a stack's
    /// a part of it, not a slice through the whole. The nearest step comes
    /// first, the lights out of view last, and none is lost.
    #[test]
    fn the_lights_of_a_block_stand_together() {
        let view = camera(Vec3::ZERO, Vec3::X);
        // 16 x 16 x 8 lamps in a cube of 2 m, a row 60 m on, some behind
        let mut lights: Vec<Candidate> = (0..2048usize)
            .map(|i| {
                let p = Vec3::new((i % 16) as f32, (i / 16 % 16) as f32, (i / 256) as f32 * 2.0) / 8.0;
                candidate(&view, i, p + Vec3::X * 2.0, 6.0)
            })
            .collect();
        lights.extend((0..64).map(|i| candidate(&view, 3000 + i, Vec3::new(60.0, i as f32 * 0.1, 0.0), 1.0)));
        lights.extend((0..64).map(|i| candidate(&view, 4000 + i, Vec3::new(-10.0, i as f32 * 0.1, 0.0), 1.0)));
        let mut near = lights.clone();
        select(&mut near, LIST);
        let spread = |lights: &[Candidate]| {
            let blocks = lights.chunks(32).map(|block| {
                let mean = block.iter().map(|c| c.light.position).sum::<Vec3>() / block.len() as f32;
                block.iter().map(|c| c.light.position.distance(mean)).fold(0.0, f32::max)
            });
            blocks.fold(0.0, f32::max)
        };
        let nearest = spread(&near[64..2048]);
        let mut order = Order::default();
        super::select(&mut lights, LIST, None, Some(MAX_LIGHTS), &mut order);
        let grouped = spread(&lights[64..2048]);
        assert!(grouped < 0.5 && nearest > 0.9, "{grouped} m, {nearest} m before");
        let first = |lights: &[Candidate]| lights[..64].iter().map(|c| object(c.key)).collect::<Vec<_>>();
        assert_eq!(first(&lights), first(&near), "the uniform's lights stay the nearest");
        assert!(lights[2048..2112].iter().all(|c| object(c.key) >= 3000 && object(c.key) < 4000));
        assert!(lights[2112..].iter().all(|c| object(c.key) >= 4000));
        let mut kept: Vec<usize> = lights.iter().map(|c| object(c.key)).collect();
        kept.sort_unstable();
        assert!(kept.into_iter().eq((0..2048).chain(3000..3064).chain(4000..4064)));
        assert!(order.keys.is_empty() && order.sorted.is_empty());
    }

    /// With a long list the studio lights push the world's on by their number,
    /// and the grouped ones still start with the block after the uniform's.
    #[test]
    fn the_studio_lights_of_a_long_list_count_in_its_blocks() {
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let mine = placed(&view, 5, 0);
        // two rows far apart, a lamp of each in turn as they get further
        let row = |i: usize| view.eye + Vec3::new(20.0 + i as f32 * 0.001, if i.is_multiple_of(2) { 8.0 } else { -8.0 }, 0.0);
        let all: Vec<Candidate> = (0..LIST).map(|i| candidate(&view, i, row(i), 1.0)).collect();
        for (max, world) in [(65, 65), (200, 200), (LIST - 5, LIST - 5), (LIST, LIST - 5)] {
            let mut lights = all.clone();
            super::select_with_placed(&mut lights, &mut Vec::new(), max, None, &mine, true, &mut Order::default());
            assert_eq!(lights.len(), 5 + world, "at a maximum of {max}");
            assert!(lights[..5].iter().all(|c| is_placed(&c.light)));
            assert!(
                lights[5..64].iter().enumerate().all(|(i, c)| object(c.key) == i),
                "the uniform's: the nearest"
            );
            let mut kept: Vec<usize> = lights[5..].iter().map(|c| object(c.key)).collect();
            kept.sort_unstable();
            assert!(kept.into_iter().eq(0..world), "each once, the nearest kept");
        }
        // 64 more: a block of each row
        let mut lights = all;
        super::select_with_placed(&mut lights, &mut Vec::new(), 59 + 64, None, &mine, true, &mut Order::default());
        for block in lights[64..].chunks(32) {
            let side = block[0].light.position.y > view.eye.y;
            assert!(
                block.iter().all(|c| (c.light.position.y > view.eye.y) == side),
                "one row in a block"
            );
        }
    }

    /// A lamp's highlight is held to 1 without the long list, and to its own
    /// colour with it (object.wgsl `highlight_most`): the 65th lamp on one spot,
    /// which makes one light of them all, must bring the list with it.
    #[test]
    fn one_lamp_more_on_a_spot_never_dims_its_highlight() {
        let view = camera(Vec3::ZERO, Vec3::X);
        let highlight = |lamps: usize| {
            let mut lights: Vec<Candidate> = (0..lamps).map(|i| candidate(&view, i, Vec3::X * 5.0, 3.0)).collect();
            for c in &mut lights {
                c.light.color = Vec3::splat(3.25);
            }
            let merged = merges(LIST, lights.len()) && !merge(&mut lights, &mut HashMap::new()).is_empty();
            let listed = aurora_render::light_list::used(lights.len(), merged);
            let most = |c: &Candidate| {
                if listed {
                    (c.light.color.max_element() / 3.25).max(1.0)
                } else {
                    1.0
                }
            };
            (listed, lights.iter().map(most).sum::<f32>())
        };
        assert_eq!(highlight(MAX_LIGHTS), (false, 64.0));
        assert_eq!(highlight(MAX_LIGHTS + 1), (true, 65.0));
        // (64 at one spot and one beside them: two lights)
        let mut lights: Vec<Candidate> = (0..65)
            .map(|i| candidate(&view, i, Vec3::X * (5.0 + (i / 64) as f32), 3.0))
            .collect();
        assert!(!merge(&mut lights, &mut HashMap::new()).is_empty() && lights.len() == 2);
        assert!(merge(&mut lights, &mut HashMap::new()).is_empty(), "nothing left to merge");
    }

    /// 64 lights or fewer are drawn as they always were, each apart.
    #[test]
    fn only_a_list_longer_than_the_uniforms_is_merged() {
        assert!(merges(LIST, MAX_LIGHTS + 1));
        assert!(!merges(LIST, MAX_LIGHTS));
        assert!(!merges(MAX_LIGHTS, LIST));
    }

    /// "Maximum nearby lights" (RenderLocalLightCount): the list stops at
    /// the limit, the lights in view and nearest kept, none at 0, and never
    /// more than the shaders hold.
    #[test]
    fn the_light_limit_keeps_the_nearest_lights_in_view() {
        // the most the list holds, past the 64 of the frame's uniform
        const MAX_LIGHTS: usize = LIST;
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let all = || {
            let mut lights: Vec<Candidate> = (0..10)
                .map(|i| candidate(&view, i, view.eye + Vec3::X * (20.0 - i as f32), 1.0))
                .collect();
            // a nearer light behind the camera, out of the view
            lights.push(candidate(&view, 50, view.eye - Vec3::X * 4.0, 0.5));
            // and more than the shaders hold beyond them
            lights.extend((0..MAX_LIGHTS + 16).map(|i| candidate(&view, 100 + i, view.eye + Vec3::X * (40.0 + i as f32), 1.0)));
            lights
        };
        let mut lights = all();
        select(&mut lights, 3);
        let kept: Vec<usize> = lights.iter().map(|c| object(c.key)).collect();
        assert_eq!(kept, [9, 8, 7], "the three nearest in view, not the one behind");
        let mut lights = all();
        select(&mut lights, 0);
        assert!(lights.is_empty());
        let mut lights = all();
        select(&mut lights, MAX_LIGHTS + 1000);
        assert_eq!(lights.len(), MAX_LIGHTS);
    }

    #[test]
    fn a_light_behind_the_camera_that_reaches_the_view_is_in_view() {
        let view = camera(Vec3::ZERO, Vec3::X);
        // 2 m behind, 3 m of reach: it lights what is just in front
        assert!(candidate(&view, 0, Vec3::new(-2.0, 0.0, 0.0), 2.0).in_view);
        assert!(!candidate(&view, 0, Vec3::new(-5.0, 0.0, 0.0), 2.0).in_view);
        // beside the field, its sphere crossing the side plane
        assert!(candidate(&view, 0, Vec3::new(4.0, 6.0, 0.0), 3.0).in_view);
    }

    #[test]
    fn distance_to_the_sphere_like_calc_light_dist() {
        assert_eq!(light_dist(Vec3::new(10.0, 0.0, 0.0), 4.0, Vec3::ZERO), 6.0);
        assert_eq!(light_dist(Vec3::new(1.0, 0.0, 0.0), 4.0, Vec3::ZERO), 0.0);
    }

    #[test]
    fn lights_that_give_no_light_are_left_out() {
        assert!(gives_light([1.0, 0.8, 0.5, 1.0], 5.0));
        // no intensity, black, or no reach: they took a place in the list
        assert!(!gives_light([1.0, 1.0, 1.0, 0.0], 5.0));
        assert!(!gives_light([0.0, 0.0, 0.0, 1.0], 5.0));
        assert!(!gives_light([0.01, 0.01, 0.01, 1.0], 5.0));
        assert!(!gives_light([1.0, 1.0, 1.0, 1.0], 0.0));
    }

    #[test]
    fn the_projector_that_weighs_most_on_screen_comes_first() {
        let view = camera(Vec3::ZERO, Vec3::X);
        let down = Vec3::NEG_Z;
        let near = spot_priority(Vec3::new(10.0, 0.0, 3.0), down, 10.0, &view);
        let far = spot_priority(Vec3::new(40.0, 0.0, 3.0), down, 10.0, &view);
        let small = spot_priority(Vec3::new(10.0, 0.0, 3.0), down, 2.0, &view);
        assert!(near > far && near > small, "{near} {far} {small}");
    }

    /// Advanced › Rendering types › "Load objects" off: an object that is
    /// not loaded gives no light. Its drawing was taken away, and with it
    /// the centre its light is placed at: the light went to the corner of
    /// the region. Loaded again, it gives its light where it is.
    #[test]
    fn an_object_that_is_not_loaded_gives_no_light() {
        use crate::scene::render_types::Hidden;
        let (mut world, mut scene, prim, _) = crate::scene::picking::tests::scene_with_two_objects();
        world.objects.get_mut_untracked(prim).unwrap().extra.light = Some(aurora_prim::extra::LightParams {
            color: [1.0, 0.8, 0.5, 1.0],
            radius: 5.0,
            cutoff: 0.0,
            falloff: 0.75,
        });
        // (as the sync leaves an object it draws: listed, and placed)
        let draw = |scene: &mut Scene, center| {
            scene.light_objects.insert(prim);
            (scene.gpu[prim].is_light, scene.gpu[prim].center) = (true, center);
        };
        let center = world.objects.get(prim).unwrap().position;
        draw(&mut scene, center);
        // near the corner of the region, where the light of an object not
        // loaded was placed
        let view = camera(Vec3::new(1.0, 1.0, 2.0), Vec3::X);
        let lit = |scene: &Scene| {
            let (mut objects, mut lights) = (scene.light_objects.iter().copied().collect(), Vec::new());
            scene.light_candidates(&world, &view, Instant::now(), &mut objects, &mut lights);
            lights.iter().map(|c| (c.key, c.light.position)).collect::<Vec<_>>()
        };

        assert_eq!(lit(&scene), [(LightKey::Object(prim), center)], "loaded");
        scene.hidden_types = Hidden {
            unloaded: true,
            ..Default::default()
        };
        // turned off, before the sync takes its drawing away: still listed
        // and placed, so only the option leaves it out
        let listed = lit(&scene);
        assert!(listed.is_empty(), "not loaded, still listed, yet lit at {listed:?}");
        // (as `stop_drawing` leaves it)
        scene.gpu[prim] = Default::default();
        let off = lit(&scene);
        assert!(off.is_empty(), "not loaded, yet lit at {off:?}");
        // loaded again, before the full sync reaches it (frames later in a
        // busy region): its centre is still zero
        scene.hidden_types = Hidden::default();
        let waiting = lit(&scene);
        assert!(waiting.is_empty(), "not drawn again yet, yet lit at {waiting:?}");
        draw(&mut scene, center);
        assert_eq!(lit(&scene), [(LightKey::Object(prim), center)], "loaded again");
    }

    /// A lamp worn by an avatar a strobe leaves out for a frame: as many lights
    /// as in the frames of its poses, but nothing on the floor.
    #[test]
    fn a_worn_light_is_dark_without_who_wears_it() {
        let (mut world, mut scene, prim, other) = crate::scene::picking::tests::scene_with_two_objects();
        let light = Some(aurora_prim::extra::LightParams {
            color: [1.0, 0.8, 0.5, 1.0],
            radius: 5.0,
            cutoff: 0.0,
            falloff: 0.75,
        });
        let center = world.objects.get(prim).unwrap().position;
        let id = world.objects.get(prim).unwrap().full_id;
        world.objects.get_mut_untracked(prim).unwrap().pcode = aurora_prim::params::LL_PCODE_LEGACY_AVATAR;
        for idx in [prim, other] {
            world.objects.get_mut_untracked(idx).unwrap().extra.light = light;
            scene.light_objects.insert(idx);
            (scene.gpu[idx].is_light, scene.gpu[idx].center) = (true, center);
        }
        let view = camera(center - Vec3::X * 3.0, Vec3::X);
        let lit = |scene: &Scene, world: &World| {
            let (mut objects, mut lights) = (vec![prim, other], Vec::new());
            scene.light_candidates(world, &view, Instant::now(), &mut objects, &mut lights);
            lights.iter().map(|c| (c.key, c.light.color != Vec3::ZERO)).collect::<Vec<_>>()
        };
        let [prim_key, other_key] = [prim, other].map(LightKey::Object);
        assert_eq!(lit(&scene, &world), [(prim_key, true), (other_key, true)]);
        let gone = crate::scene::replay::Replay {
            subjects: std::sync::Arc::from([id]),
            moment: None,
            stage: None,
        };
        scene.set_replay(&mut world, Some(gone));
        assert_eq!(lit(&scene, &world), [(prim_key, false), (other_key, true)]);
        scene.set_replay(&mut world, None);
        assert_eq!(lit(&scene, &world), [(prim_key, true), (other_key, true)]);
    }

    /// "Only studio lights": no lamp of the world is in the frame, and it is
    /// back once the switch is off.
    #[test]
    fn the_worlds_lights_can_be_left_out() {
        let (mut world, mut scene, prim, _) = crate::scene::picking::tests::scene_with_two_objects();
        world.objects.get_mut_untracked(prim).unwrap().extra.light = Some(aurora_prim::extra::LightParams {
            color: [1.0, 0.8, 0.5, 1.0],
            radius: 5.0,
            cutoff: 0.0,
            falloff: 0.75,
        });
        let center = world.objects.get(prim).unwrap().position;
        scene.light_objects.insert(prim);
        (scene.gpu[prim].is_light, scene.gpu[prim].center) = (true, center);
        let lit = |world_lights: bool| {
            let view = LightView {
                world_lights,
                ..camera(center - Vec3::X * 3.0, Vec3::X)
            };
            let (mut objects, mut lights) = (vec![prim], Vec::new());
            scene.light_candidates(&world, &view, Instant::now(), &mut objects, &mut lights);
            assert!(objects.is_empty(), "the list is used again at the next frame");
            lights.iter().map(|c| c.key).collect::<Vec<_>>()
        };
        assert_eq!(lit(true), [LightKey::Object(prim)]);
        assert!(lit(false).is_empty());
        assert_eq!(lit(true), [LightKey::Object(prim)], "back");
    }

    /// A probe is lit by the lights nearest to it, whichever way the camera
    /// looks and wherever it stands: the camera's own list follows its view,
    /// and the room's light jumped at each capture.
    #[test]
    fn a_probes_lights_do_not_follow_the_camera() {
        let (mut world, mut scene, near, far) = crate::scene::picking::tests::scene_with_two_objects();
        let places = [(near, Vec3::new(100.0, 100.0, 25.0)), (far, Vec3::new(112.0, 100.0, 25.0))];
        for (idx, at) in places {
            world.objects.get_mut_untracked(idx).unwrap().extra.light = Some(aurora_prim::extra::LightParams {
                color: [1.0, 0.8, 0.5, 1.0],
                radius: 2.0,
                cutoff: 0.0,
                falloff: 0.75,
            });
            scene.light_objects.insert(idx);
            (scene.gpu[idx].is_light, scene.gpu[idx].center) = (true, at);
        }
        let capture = |origin: Vec3, reach: f32| ProbeCapture {
            slot: 1,
            origin,
            near: 0.1,
            reach,
            face: 0,
            sky_only: false,
            finish: false,
            pass: aurora_render::CapturePass::Both,
            first: true,
            light_scale: 1.0,
        };
        let probe = |view: &LightView, reach: f32| {
            let c = capture(Vec3::new(103.0, 100.0, 25.0), reach);
            let lights = scene.probe_candidates(&world, view, &[], &c, Instant::now());
            lights.iter().map(|c| c.key).collect::<Vec<_>>()
        };
        let [near_key, far_key] = [near, far].map(LightKey::Object);
        // between the two, room for one of them
        let from = |forward: Vec3| LightView {
            max_lights: 1,
            ..camera(Vec3::new(106.0, 100.0, 25.0), forward)
        };
        let seen = |view: &LightView| {
            let (mut objects, mut lights) = (vec![near, far], Vec::new());
            scene.light_candidates(&world, view, Instant::now(), &mut objects, &mut lights);
            select(&mut lights, view.max_lights);
            lights.iter().map(|c| c.key).collect::<Vec<_>>()
        };
        let (west, east) = (from(-Vec3::X), from(Vec3::X));
        assert_eq!((seen(&west), seen(&east)), (vec![near_key], vec![far_key]), "the view's");
        assert_eq!(
            (probe(&west, 64.0), probe(&east, 64.0)),
            (vec![near_key], vec![near_key]),
            "the probe's"
        );
        let away = LightView {
            eye: Vec3::new(240.0, 100.0, 25.0),
            range: 64.0,
            ..east
        };
        assert_eq!(probe(&away, 64.0), [near_key], "the camera far from both");
        // nor do they go by the camera's subject
        let on_far = LightView {
            aim: Some(places[1].1),
            aimed: world.objects.get(far).map(|o| o.full_id),
            ..west
        };
        let mut lights = Vec::new();
        scene.light_candidates(&world, &on_far, Instant::now(), &mut vec![near, far], &mut lights);
        select_by_aim(&mut lights, 1, places[1].1);
        assert!(lights[0].aimed && lights[0].key == LightKey::Object(far), "the view's");
        assert_eq!(probe(&on_far, 64.0), [near_key], "the probe's");
        // what reaches nothing the probe draws, and the user's switch
        let all = LightView {
            max_lights: MAX_LIGHTS,
            ..east
        };
        assert_eq!(probe(&all, 64.0), [near_key, far_key]);
        assert_eq!(probe(&all, 5.0), [near_key]);
        assert!(probe(&LightView { max_lights: 0, ..all }, 64.0).is_empty());
    }

    /// The textures a probe projects stay until its next capture does without
    /// them, or its cube is given up.
    #[test]
    fn a_probe_holds_its_projected_textures_between_captures() {
        let [a, b, c] = [1, 2, 3].map(Uuid::from_u128);
        let mut lights = ProbeLights::default();
        let mut hold = |slot, textures: &[Uuid], shown: &[u32]| {
            let mut gone = Vec::new();
            lights.hold(slot, textures.to_vec(), |s| shown.contains(&s), |id| gone.push(id));
            gone.sort();
            gone
        };
        assert!(hold(1, &[a, b], &[]).is_empty());
        assert!(hold(2, &[a], &[1]).is_empty());
        // (its new references are taken before the old ones go)
        assert_eq!(hold(1, &[b, c], &[1, 2]), [a, b]);
        assert_eq!(hold(3, &[], &[1]), [a], "the cube of slot 2 is given up");
        let mut left: Vec<Uuid> = lights.take_textures().collect();
        left.sort();
        assert_eq!(left, [b, c]);
        assert_eq!(lights.take_textures().count(), 0);
    }

    /// A gobo that leaves its spot keeps its memory while something else
    /// draws with it: the faces left of a probe's capture, or the world's
    /// spots that wait for the Avatar Studio to close.
    #[test]
    fn a_gobo_stays_while_a_probe_or_the_worlds_spots_show_it() {
        let (_, mut scene, ..) = crate::scene::picking::tests::scene_with_two_objects();
        let [window, circle] = [gobos::Gobo::Window, gobos::Gobo::SharpCircle].map(gobos::Gobo::asset);
        let held = |scene: &Scene| {
            [window, circle].map(|id| gobo_held(&scene.light_textures, scene.world_lights.as_ref(), &scene.probe_lights, &id))
        };
        let [spot, other] = [1, 2].map(LightKey::Placed);
        assert_eq!(held(&scene), [false, false]);
        scene.light_textures.insert(spot, (window, 7));
        assert_eq!(held(&scene), [true, false]);
        assert_eq!(scene.shown_instead(spot), Some(window), "until the next one is made");
        assert_eq!(scene.shown_instead(other), None);
        // the Studio's own spot takes another
        scene.light_stage(true);
        assert_eq!(scene.shown_instead(spot), None, "a spot of another stage");
        scene.light_textures.insert(spot, (circle, 8));
        assert_eq!(held(&scene), [true, true]);
        scene.light_stage(false);
        assert_eq!(held(&scene), [true, false]);
        // the spot takes the circle in the middle of a capture
        scene.probe_lights.gobos = vec![window];
        scene.light_textures.insert(spot, (circle, 8));
        scene.probe_lights.face_given(false);
        assert_eq!(held(&scene), [true, true]);
        scene.probe_lights.face_given(true);
        assert_eq!(held(&scene), [false, true], "no face is left");
        // the logout ends a capture on its way
        scene.probe_lights.gobos = vec![window];
        assert_eq!(scene.probe_lights.take_textures().count(), 0);
        assert_eq!(held(&scene), [false, true]);
    }

    /// The world's projectors come back from the Avatar Studio with the shadow
    /// maps and the textures they had, whatever the stage's did meanwhile.
    #[test]
    fn the_worlds_projectors_wait_out_the_avatar_studio() {
        let (_, mut scene, prim, other) = crate::scene::picking::tests::scene_with_two_objects();
        let held = |scene: &Scene| {
            (
                scene.spot_shadows.lights.clone(),
                scene.spot_shadows.fade.clone(),
                scene.light_textures.clone(),
            )
        };
        scene.spot_shadows.lights = vec![k(prim), k(other)];
        scene.spot_shadows.fade = vec![1.0, 0.4];
        scene.light_textures.insert(LightKey::Object(prim), (Uuid::from_u128(5), 7));
        let world = held(&scene);
        scene.light_stage(false);
        assert_eq!(held(&scene), world, "not in the Studio: nothing to give back");
        scene.light_stage(true);
        assert_eq!(held(&scene), Default::default(), "the stage starts with none");
        scene.spot_shadows.lights = vec![k(usize::MAX - 1)];
        scene.spot_shadows.fade = vec![0.5];
        scene
            .light_textures
            .insert(LightKey::Object(usize::MAX - 1), (Uuid::from_u128(6), 8));
        let stage = held(&scene);
        scene.light_stage(true);
        assert_eq!(held(&scene), stage, "still open");
        scene.light_stage(false);
        assert_eq!(held(&scene), world);
        assert!(scene.world_lights.is_none());
    }

    /// A linked light that comes before its root has no place yet: listed,
    /// it lit the corner of the region until the root came.
    #[test]
    fn a_linked_light_gives_no_light_before_its_root_comes() {
        let (mut world, mut scene, prim, _) = crate::scene::picking::tests::scene_with_two_objects();
        let region = world.objects.get(prim).unwrap().key.region;
        let add = |world: &mut World, local_id: u32, parent_id: u32, position: Vec3| {
            let mut u = crate::demo::action_avatar(false);
            u.local_id = local_id;
            u.full_id = Uuid::from_u128(local_id.into());
            u.pcode = aurora_prim::params::LL_PCODE_VOLUME;
            u.name_values = String::new();
            u.state = 0;
            u.parent_id = parent_id;
            u.position = position;
            u.rotation = glam::Quat::IDENTITY;
            world.objects.upsert(region, u)
        };
        let lamp = add(&mut world, 9_501, 9_500, Vec3::X);
        world.objects.get_mut_untracked(lamp).unwrap().extra.light = Some(aurora_prim::extra::LightParams {
            color: [1.0, 0.8, 0.5, 1.0],
            radius: 5.0,
            cutoff: 0.0,
            falloff: 0.75,
        });
        scene.gpu.resize_with(world.objects.slots.len(), Default::default);
        // (as `sync_object`: placed only where it has a transform)
        let sync = |scene: &mut Scene, world: &World| {
            if let Some((pos, _, _)) = scene.sync_transform(world, lamp, Instant::now(), None) {
                scene.gpu[lamp].center = pos;
            }
        };
        let view = camera(Vec3::new(1.0, 1.0, 2.0), Vec3::X);
        let lit = |scene: &Scene, world: &World| {
            let (mut objects, mut lights) = (scene.light_objects.iter().copied().collect(), Vec::new());
            scene.light_candidates(world, &view, Instant::now(), &mut objects, &mut lights);
            lights.iter().map(|c| (c.key, c.light.position)).collect::<Vec<_>>()
        };

        sync(&mut scene, &world);
        let waiting = lit(&scene, &world);
        assert!(waiting.is_empty(), "its root is not known, yet lit at {waiting:?}");
        add(&mut world, 9_500, 0, Vec3::new(3.0, 0.0, 50.0));
        sync(&mut scene, &world);
        assert_eq!(
            lit(&scene, &world),
            [(LightKey::Object(lamp), Vec3::new(4.0, 0.0, 50.0))],
            "its root came"
        );
    }
}
