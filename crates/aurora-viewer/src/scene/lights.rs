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
//! (RenderLocalLightCount) and draws those in the camera's frustum. The
//! shaders here hold 64 (one bit each in the light sets of `light_tiles`):
//! the lights whose sphere reaches the frustum come first, nearest first,
//! then the others while room is left. Nearest by distance alone, the worn
//! lights of a crowd around and behind the camera filled the list and the
//! lights in front of it went out as it turned (#1032).

use super::{CullView, Scene};
use crate::world::World;
use aurora_render::projector_shadows::MAX_PROJECTOR_SHADOWS;
use aurora_render::{PointLight, Projector, Renderer, SpotShadow};
use glam::{Quat, Vec3};
use std::time::Instant;
use uuid::Uuid;

/// Size of the frame's light list (`MAX_LIGHTS` of the shaders), and the
/// top of Preferences › Graphics › "Maximum nearby lights".
pub(crate) const MAX_LIGHTS: usize = 64;
/// Pixels asked of a projected texture: LL keeps it at full size while its
/// light is drawn; the beam of a light spreads it over whole walls.
const PROJECTED_PIXELS: f32 = 512.0;
/// Retain a shadow map until a challenger covers 20% more screen area.
const SHADOW_AREA_RETENTION: f32 = 1.2;
/// A fast camera still leaves at least a quarter-second for each fade.
const MAX_SHADOW_FADE_SPEED: f32 = 4.0;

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
    /// Keep lights worn by other residents (Preferences › Graphics).
    pub others_attached_lights: bool,
    /// Lights the frame keeps at most (Preferences › Graphics, "Maximum
    /// nearby lights": RenderLocalLightCount); 0, none.
    pub max_lights: usize,
    /// The subject being observed (`Camera::focus_point`, else the point the
    /// camera looks at), when "Put lights on the camera focus first" is on:
    /// the list then keeps first the lights that light it most (`influence`),
    /// then those nearest to it, whatever the camera sees (see `select`).
    /// None keeps the Legacy Viewer's order.
    pub aim: Option<Vec3>,
    /// The object the aim was set on by an Alt-click
    /// (`Camera::look_at_focus_object_id`): when it is a light, the list
    /// keeps it first, however faint it looks beside its neighbours.
    pub aimed: Option<Uuid>,
}

/// What a light of the frame shines from, for what is kept for it between
/// frames (its shadow map, its projected texture): a prim's object index,
/// or one of My Lights (`world::my_lights`), which has no prim. Their own
/// kinds, so the two never share a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LightKey {
    Object(usize),
    Mine(u16),
}

/// The traced shadows' `source_id` of a My Light: its own range from 2^31,
/// past every object index plus one, so the history of its traced shadow
/// follows it as it moves (rt_shadows.rs `traced_lights`), and past the
/// 2^24 of `emitter_key`, so no face is taken for its prim.
const MINE_SOURCE_ID: u32 = 1 << 31;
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
    /// To its sphere (calc_light_dist): from the camera, or from the aim.
    dist: f32,
    /// It is the object aimed at (`LightView::aimed`).
    aimed: bool,
    /// What it lights at the aim (`influence`); 0 with no aim.
    influence: f32,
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

/// Whether a light gives any light: calc_light_dist leaves out an intensity
/// under 0.001, renderDeferredLighting a colour (times intensity) whose
/// squared length is under 0.001 and a reach of 1 mm or less.
fn gives_light(color: [f32; 4], radius: f32) -> bool {
    let linear = Vec3::new(color[0], color[1], color[2]) * color[3];
    color[3] >= 0.001 && linear.length_squared() >= 0.001 && radius * 1.5 > 0.001
}

/// Keep the frame's lights: those that reach the view first, then the
/// nearest (equal distances in object order, the order they came in), `max`
/// of them at most. The Legacy Viewer's RenderLocalLightCount stops
/// renderDeferredLighting after that many of mNearbyLights, nearest first
/// (indra/newview/pipeline.cpp, originally LGPL 2.1, Linden Research); the
/// list here keeps the lights in view first (#1032), so a small limit keeps
/// the nearest that are seen rather than one behind the camera. Worn My
/// Lights come before all of these.
///
/// `by_aim` (Preferences › Graphics › "Put lights on the camera focus
/// first"): the light aimed at comes first (a blue lamp adds less to what the
/// eye sees at its own place than the green one beside it), then the lights
/// that light the aim most (`influence`); the
/// others, which light it not at all, follow nearest to the aim first (their
/// `dist` is measured from it). The camera has no part: filling the room left
/// by nearness to the camera lit a second group of lights beside it, apart
/// from the subject's.
fn select(lights: &mut Vec<Candidate>, max: usize, by_aim: bool) {
    // (unstable: a stable sort allocates a buffer as long as the list)
    lights.sort_unstable_by(|a, b| {
        let ranked = if by_aim {
            b.aimed
                .cmp(&a.aimed)
                .then(b.influence.total_cmp(&a.influence))
                .then(a.dist.total_cmp(&b.dist))
        } else {
            b.in_view.cmp(&a.in_view).then(a.dist.total_cmp(&b.dist))
        };
        b.worn.cmp(&a.worn).then(ranked).then(a.key.cmp(&b.key))
    });
    lights.truncate(max.min(MAX_LIGHTS));
}

/// Put My Lights (`mine`) before the prim lights (`lights`), so the light
/// limit never drops them: at most `my_lights::MAX_IN_FRAME` of them, in
/// the My Lights window's order (worn first, then the order they were
/// added), so that the window can dim the ones left out; then the prim
/// lights in the room left. First in the list, they also come first for
/// the traced shadows.
fn select_with_mine(lights: &mut Vec<Candidate>, mine: &mut Vec<Candidate>, max: usize, by_aim: bool) {
    let max = max.min(MAX_LIGHTS);
    mine.sort_unstable_by(|a, b| b.worn.cmp(&a.worn).then(a.key.cmp(&b.key)));
    mine.truncate(max.min(crate::world::my_lights::MAX_IN_FRAME));
    select(lights, max - mine.len(), by_aim);
    lights.splice(0..0, mine.drain(..));
}

/// The light list's working buffers, kept between frames for their room.
#[derive(Default)]
pub struct Scratch {
    lights: Vec<Candidate>,
    /// My Lights of the frame, before they join `lights`.
    mine: Vec<Candidate>,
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
    fn targets(&self, ranked: &mut [(f32, LightKey)], limit: usize) -> [Option<LightKey>; MAX_PROJECTOR_SHADOWS] {
        let area = |(angle, idx): &(f32, LightKey)| {
            let retention = if self.lights.contains(&Some(*idx)) {
                SHADOW_AREA_RETENTION
            } else {
                1.0
            };
            angle * angle * retention
        };
        ranked.sort_by(|a, b| area(b).total_cmp(&area(a)).then(a.1.cmp(&b.1)));
        std::array::from_fn(|k| ranked.get(k).filter(|_| k < limit).map(|r| r.1))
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

/// The avatar that wears the light, if any: a parent up its link is one
/// (the attachment's root, or the prim itself; LLViewerObject::isAttachment).
/// A seat's linkset and animesh are not worn: their avatars are children of
/// the prims, not parents.
fn worn(world: &World, o: &crate::world::objects::Object) -> Option<Uuid> {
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

impl Scene {
    /// The lights that reach the view, nearest first, then the other
    /// nearest ones (`select`), and those of them that cast shadows.
    pub fn local_lights(
        &mut self,
        world: &World,
        renderer: &mut Renderer,
        view: &LightView,
    ) -> (Vec<PointLight>, [Option<SpotShadow>; MAX_PROJECTOR_SHADOWS]) {
        let eye = view.eye;
        let now = Instant::now();
        let Scratch {
            mut lights,
            mut mine,
            mut projecting,
            mut objects,
            shadow_map_count,
        } = std::mem::take(&mut self.light_scratch);
        let my_lights = &world.my_lights.lights;
        // with no local light allowed, none is even looked at (the Legacy
        // Viewer's calcNearbyLights and renderDeferredLighting skip them all
        // at RenderLocalLightCount 0); Only My Lights leaves every prim and
        // worn light out (KStorm's KSLightRigOnlyMyLights)
        if view.max_lights > 0 && !(my_lights.master_on() && my_lights.only_mine) {
            objects.extend(self.light_objects.iter().copied());
        }
        self.light_candidates(world, view, now, &mut objects, &mut lights);
        if view.max_lights > 0 && my_lights.master_on() {
            self.my_light_candidates(world, view, now, &mut mine);
        }
        select_with_mine(&mut lights, &mut mine, view.max_lights, view.aim.is_some());
        // the lights that cast no shadow last, the others in their order:
        // the traced shadows are of the list's first lights
        // (rt_shadows.rs `traced_of`)
        lights.sort_by_key(|c| c.light.no_shadows);
        for c in &mut lights {
            if let (Some(id), Some(p)) = (c.texture, c.light.projector.as_mut()) {
                p.texture = self.projected_texture(renderer, c.key, id);
                projecting.push(c.key);
            }
        }
        // textures of the projectors that left the list
        let textures = &mut self.textures;
        self.light_textures.retain(|idx, (id, _)| {
            let kept = projecting.contains(idx);
            if !kept {
                textures.release(id);
            }
            kept
        });
        // the projectors of the list that weigh most on screen, among
        // those that reach into the half-space in front of the camera
        if view.projector_shadows {
            let mut ranked: Vec<(f32, LightKey)> = lights
                .iter()
                .filter(|c| !c.light.no_shadows)
                .filter_map(|Candidate { key, light: l, .. }| {
                    let p = l.projector?;
                    let ahead = view.forward.dot(l.position - eye) > -l.radius;
                    ahead.then(|| (spot_priority(l.position, p.direction, l.radius / 1.5, view), *key))
                })
                .collect();
            let limit = usize::from(view.projector_shadow_limit).min(MAX_PROJECTOR_SHADOWS);
            let targets = self.spot_shadows.targets(&mut ranked, limit);
            self.spot_shadows.update(&targets[..limit], eye, view.dt);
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
            projecting,
            objects,
            shadow_map_count: active,
        };
        (list, shadows)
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
        let grid = world.main_region.and_then(|h| world.grid_of(h)).unwrap_or_default();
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
                Placement::Fixed {
                    region,
                    region_name,
                    grid: home_grid,
                    base,
                    offset,
                } => {
                    let loaded = world.regions.get(region).map(|r| r.name.as_str());
                    let Some(origin) = world
                        .main_origin()
                        .filter(|_| my_lights::home_loaded(region_name, home_grid, loaded, &grid))
                    else {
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
                texture = Some(spot.texture.unwrap_or(aurora_prim::te::BLANK_TEXTURE));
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
                influence: 0.0,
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

    /// The lights of `objects` that may enter the frame's list, appended to
    /// `lights` (`objects` is left empty). An object that is not loaded
    /// (Advanced › Rendering types) gives no light: its drawing was taken
    /// away, and with it the centre the light would be placed at. Nor does
    /// one loaded again until the sync that draws it lists it
    /// (`ObjGpu::is_light`) and places it, which can come frames after the
    /// option is turned back on.
    fn light_candidates(&self, world: &World, view: &LightView, now: Instant, objects: &mut Vec<usize>, lights: &mut Vec<Candidate>) {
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
            // (the draw distance is the camera's, whatever the ranking)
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
            let light = PointLight {
                position,
                radius,
                color,
                falloff: l.falloff * 0.5,
                projector,
                source_radius: o.visual_scale().length() * 0.5,
                source_id: u32::try_from(idx + 1).unwrap_or(0),
                no_shadows: false,
            };
            lights.push(Candidate {
                worn: false,
                in_view: view.frustum.sphere_visible(position, radius),
                dist: view.aim.map_or(dist, |aim| light_dist(center, l.radius, aim)),
                aimed: view.aimed == Some(o.full_id),
                influence: view.aim.map_or(0.0, |aim| influence(&light, aim)),
                key: LightKey::Object(idx),
                light,
                texture,
            });
        }
    }

    /// Texture table slot of the texture light `key` projects, held while
    /// the light stays in the light list.
    fn projected_texture(&mut self, renderer: &mut Renderer, key: LightKey, id: Uuid) -> u32 {
        let slot = match self.light_textures.get(&key) {
            Some((held, slot)) if *held == id => *slot,
            _ => {
                let slot = self.textures.acquire(renderer, id, super::textures::TexSource::Asset);
                if let Some((old, _)) = self.light_textures.insert(key, (id, slot)) {
                    self.textures.release(&old);
                }
                slot
            }
        };
        self.textures.note_usage(&id, PROJECTED_PIXELS);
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
            LightKey::Mine(_) => usize::MAX,
        }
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
            let targets = slots.targets(&mut ranked, 2);
            assert!(targets.contains(&k(1)) && targets.contains(&k(2)));
        }
        let mut ranked = [(1.11, LightKey::Object(3)), (1.0, LightKey::Object(1)), (0.99, LightKey::Object(2))];
        let targets = slots.targets(&mut ranked, 2);
        assert!(targets.contains(&k(1)) && targets.contains(&k(3)));
    }

    #[test]
    fn projector_shadow_retention_never_keeps_a_missing_candidate() {
        let slots = SpotShadowSlots {
            lights: vec![k(1), k(2)],
            ..Default::default()
        };
        assert_eq!(slots.targets(&mut [(0.3, LightKey::Object(3))], 2)[..2], [k(3), None]);
        assert_eq!(slots.targets(&mut [], 2), [None; MAX_PROJECTOR_SHADOWS]);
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
            others_attached_lights: true,
            max_lights: MAX_LIGHTS,
            aim: None,
            aimed: None,
        }
    }

    fn candidate(view: &LightView, idx: usize, position: Vec3, radius: f32) -> Candidate {
        Candidate {
            worn: false,
            in_view: view.frustum.sphere_visible(position, radius * 1.5),
            dist: light_dist(position, radius, view.eye),
            key: LightKey::Object(idx),
            aimed: false,
            influence: 0.0,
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
            select(&mut lights, MAX_LIGHTS, false);
            assert_eq!(lights.len(), MAX_LIGHTS);
            let kept: Vec<usize> = lights.iter().map(|c| object(c.key)).collect();
            assert_eq!(kept[..10], (100..110).collect::<Vec<_>>(), "looking along {forward}");
            // the room left goes to the nearest of the others
            assert!(lights[10..].iter().all(|c| !c.in_view && c.key < LightKey::Object(100)));
            assert!(lights[10..].windows(2).all(|w| w[0].dist <= w[1].dist));
        }
    }

    /// "Maximum nearby lights" (RenderLocalLightCount): the list stops at
    /// the limit, the lights in view and nearest kept, none at 0, and never
    /// more than the shaders hold.
    #[test]
    fn the_light_limit_keeps_the_nearest_lights_in_view() {
        let view = camera(Vec3::new(128.0, 128.0, 25.0), Vec3::X);
        let all = || {
            let mut lights: Vec<Candidate> = (0..10)
                .map(|i| candidate(&view, i, view.eye + Vec3::X * (20.0 - i as f32), 1.0))
                .collect();
            // a nearer light behind the camera, out of the view
            lights.push(candidate(&view, 50, view.eye - Vec3::X * 4.0, 0.5));
            // and more than the shaders hold beyond them
            lights.extend((0..80).map(|i| candidate(&view, 100 + i, view.eye + Vec3::X * (40.0 + i as f32), 1.0)));
            lights
        };
        let mut lights = all();
        select(&mut lights, 3, false);
        let kept: Vec<usize> = lights.iter().map(|c| object(c.key)).collect();
        assert_eq!(kept, [9, 8, 7], "the three nearest in view, not the one behind");
        let mut lights = all();
        select(&mut lights, 0, false);
        assert!(lights.is_empty());
        let mut lights = all();
        select(&mut lights, 1000, false);
        assert_eq!(lights.len(), MAX_LIGHTS);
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
        select_with_mine(&mut lights, &mut my, MAX_LIGHTS, false);
        assert_eq!(lights.len(), MAX_LIGHTS);
        assert_eq!(
            lights[..3].iter().map(|c| c.key).collect::<Vec<_>>(),
            (0..3).map(LightKey::Mine).collect::<Vec<_>>()
        );
        assert!(my.is_empty());
        // more than the cap: the first eight of the window's order
        let (mut lights, mut my) = (crowd(), mine(12));
        select_with_mine(&mut lights, &mut my, MAX_LIGHTS, false);
        let kept = lights.iter().filter(|c| matches!(c.key, LightKey::Mine(_))).count();
        assert_eq!(kept, crate::world::my_lights::MAX_IN_FRAME);
        assert_eq!(lights.len(), MAX_LIGHTS);
        // a small limit: My Lights first, then the prim lights
        let (mut lights, mut my) = (crowd(), mine(3));
        select_with_mine(&mut lights, &mut my, 4, false);
        assert_eq!(lights.len(), 4);
        assert_eq!(lights[3].key, LightKey::Object(0));
        let (mut lights, mut my) = (crowd(), mine(3));
        select_with_mine(&mut lights, &mut my, 0, false);
        assert!(lights.is_empty());
        // worn lights first: the farthest of twelve, out of view, still kept
        let (mut lights, mut my) = (crowd(), mine(12));
        my[11].worn = true;
        my[11].in_view = false;
        select_with_mine(&mut lights, &mut my, MAX_LIGHTS, false);
        assert_eq!(lights[0].key, LightKey::Mine(11));
    }

    /// "Put lights on the camera focus first": the lights that light the
    /// subject come first, however far the camera stands.
    #[test]
    fn by_the_aim_the_lights_on_the_subject_are_kept() {
        // the camera 60 m from the subject, looking at it along +X
        let eye = Vec3::new(128.0, 128.0, 25.0);
        let aim = eye + Vec3::X * 60.0;
        let view = LightView {
            aim: Some(aim),
            ..camera(eye, Vec3::X)
        };
        let lamp = |idx: usize, position: Vec3, radius: f32| {
            let mut c = candidate(&view, idx, position, radius);
            c.influence = influence(&c.light, aim);
            c
        };
        // 20 lamps within 5 m of the subject (12 m of reach), and 10 nearer
        // the camera, whose small reach does not touch the subject
        let all = || -> Vec<Candidate> {
            let mut lights: Vec<Candidate> = (0..20)
                .map(|i| lamp(i, aim + Vec3::new(0.0, (i as f32 - 10.0) * 0.5, 0.0), 8.0))
                .collect();
            lights.extend((0..10).map(|i| lamp(100 + i, eye + Vec3::X * (5.0 + i as f32), 1.0)));
            lights
        };
        let mut lights = all();
        for c in &mut lights {
            c.dist = light_dist(c.light.position, c.light.radius / 1.5, aim);
        }
        select(&mut lights, 20, true);
        assert!(lights.iter().all(|c| object(c.key) < 20), "the subject's lights, not the camera's");
        // from the camera, the order is the Legacy Viewer's: nearest first
        let mut lights = all();
        select(&mut lights, 10, false);
        assert!(lights.iter().all(|c| object(c.key) >= 100));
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
        let view = LightView {
            aim: Some(aim),
            ..camera(Vec3::new(3.0, -12.0, 16.0), Vec3::new(0.0, 1.0, -0.6).normalize())
        };
        for max in [1, 7, 16, 40] {
            let mut lights: Vec<Candidate> = (0..64)
                .map(|i| {
                    let position = Vec3::new((i % 4) as f32 * 2.0, (i / 4) as f32 * 2.0, 0.0);
                    let mut c = candidate(&view, i, position, 2.0);
                    c.dist = light_dist(position, 2.0, aim);
                    c.influence = influence(&c.light, aim);
                    c
                })
                .collect();
            select(&mut lights, max, true);
            let farthest_kept = lights.iter().map(|c| c.light.position.distance(aim)).fold(0.0, f32::max);
            // no lamp is left out that is well inside the group kept
            let kept: Vec<usize> = lights.iter().map(|c| object(c.key)).collect();
            for i in (0..64).filter(|i| !kept.contains(i)) {
                let position = Vec3::new((i % 4) as f32 * 2.0, (i / 4) as f32 * 2.0, 0.0);
                assert!(position.distance(aim) + 0.5 > farthest_kept, "{max}: lamp {i} left out");
            }
        }
    }

    /// With one light allowed, the lamp aimed at is the one lit, whatever its
    /// colour: the demo grid's four, side by side.
    #[test]
    fn the_light_aimed_at_is_kept_whatever_its_colour() {
        let colours = [Vec3::ONE, Vec3::X * 0.8, Vec3::Y * 0.8, Vec3::Z * 0.8];
        let place = |i: usize| Vec3::new(i as f32 * 2.0, 0.0, 0.0);
        for aimed in 0..4 {
            let view = camera(Vec3::new(3.0, -12.0, 16.0), Vec3::new(0.0, 1.0, -0.6).normalize());
            let mut lights: Vec<Candidate> = (0..4)
                .map(|i| {
                    let mut c = candidate(&view, i, place(i), 2.0);
                    c.light.color = colours[i] * 3.25;
                    c.light.falloff = 0.375;
                    c.aimed = i == aimed;
                    c.dist = light_dist(place(i), 2.0, place(aimed));
                    c.influence = influence(&c.light, place(aimed));
                    c
                })
                .collect();
            select(&mut lights, 1, true);
            assert_eq!(object(lights[0].key), aimed);
        }
    }

    #[test]
    fn lights_that_miss_the_aim_follow_by_distance_from_it() {
        let aim = Vec3::new(500.0, 0.0, 0.0);
        let view = LightView {
            aim: Some(aim),
            ..camera(Vec3::ZERO, Vec3::X)
        };
        let lamp = |idx: usize, position: Vec3| {
            let mut c = candidate(&view, idx, position, 1.0);
            c.dist = light_dist(position, 1.0, aim);
            c
        };
        let mut lights = vec![
            lamp(0, Vec3::new(-3.0, 0.0, 0.0)),
            lamp(1, Vec3::new(30.0, 0.0, 0.0)),
            lamp(2, Vec3::new(10.0, 0.0, 0.0)),
            lamp(3, Vec3::new(-8.0, 0.0, 0.0)),
        ];
        // one far from the aim that does light it (a wide reach) comes first
        lights[3].influence = 1.0;
        select(&mut lights, 4, true);
        assert_eq!(lights.iter().map(|c| object(c.key)).collect::<Vec<_>>(), [3, 1, 2, 0]);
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
