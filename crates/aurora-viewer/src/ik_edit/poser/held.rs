//! Posing the user's local stand-ins: a pose the stand-in holds, drawn with the
//! poser closed, and loaded or held from its menu. On our screen only: nothing
//! is sent. Aurora's own.

use super::*;
use crate::{
    scene::anim::SkeletonBase,
    world::standins::{
        Source,
        held::{HeldFrom, HeldJoint, HeldPose, Rights},
    },
};

/// Below this a skeleton scale axis is flat (a shape slider at its zero), and a
/// ratio to it means nothing.
const FLAT: f32 = 1e-5;

/// What to keep of a stand-in's session, drawn at `model`. Each joint the
/// user posed or loaded is kept with what it showed before, so that a session
/// made from it again exports the user's changes and nothing of the captured
/// animation.
pub(super) fn keep(rig: &Rig, session: &data::Session, model: Mat4) -> Option<HeldPose> {
    let pose = session.pose.snapshot(rig, model)?;
    let (from, base) = (&session.base, &session.rest);
    if base.local_pos.len() < rig.len() || base.scale.len() < rig.len() || !from.valid(rig) {
        return None;
    }
    let offset = |p: &SubjectPose, bone: usize| p.positions[bone] - base.local_pos[bone];
    let ratio = |p: &SubjectPose, bone: usize| {
        let rest = base.scale[bone];
        Vec3::select(rest.abs().cmpge(Vec3::splat(FLAT)), p.scales[bone] / rest, Vec3::ONE)
    };
    let joints = rig
        .canonical_names
        .iter()
        .enumerate()
        .map(|(bone, name)| {
            let (rotation, origin) = (pose.rotations[bone], pose.origin[bone]);
            let posed = pose.hold_rotation[bone]
                || data::apart(rotation, from.rotations[bone])
                || data::apart(origin, from.rotations[bone])
                || pose.positions[bone].distance_squared(from.positions[bone]) > 1e-10
                || pose.scales[bone].distance_squared(from.scales[bone]) > 1e-10;
            HeldJoint {
                name: name.clone(),
                locked: session.pose.locks.contains_key(&bone),
                rotation: rotation.to_array(),
                offset: offset(&pose, bone).to_array(),
                scale: ratio(&pose, bone).to_array(),
                from: posed.then(|| HeldFrom {
                    rotation: from.rotations[bone].to_array(),
                    offset: offset(from, bone).to_array(),
                    scale: ratio(from, bone).to_array(),
                    origin: origin.to_array(),
                    hold: pose.hold_rotation[bone],
                }),
            }
        })
        .collect();
    let rights = session.rights.clone().unwrap_or_default();
    Some(HeldPose { joints, rights })
}

/// The rights of what `id` shows: of every animation it has been made of. The
/// stand, hover and walks are the viewer's own.
fn rights(world: &World, id: Uuid) -> Rights {
    world.standin_sources(&id).into_iter().fold(Rights::Free, |all, source| {
        all.and(match source {
            Source::Animation(asset) => animation_rights(world, asset),
            Source::Pose(rights) => rights,
        })
    })
}

/// Free when an item of ours, or of the Library, holding the animation may be
/// copied, changed and passed on: the rule the texture picker follows before
/// it lets a texture be taken from its item (`build::texture_copy`,
/// set_item_availability).
fn animation_rights(world: &World, asset: Uuid) -> Rights {
    use crate::world::inventory::actions;
    let inv = &world.inventory;
    let mut items: Vec<_> = inv.items.values().filter(|i| i.asset_id == asset).collect();
    items.sort_by_key(|i| i.id);
    let free = items.iter().any(|i| {
        actions::library(inv, i.id)
            || !inv.lib_root.is_nil() && actions::under(inv, i.id, inv.lib_root)
            || actions::agent_mask(i, world.agent_id) & actions::FULL == actions::FULL
    });
    match items.first() {
        _ if free => Rights::Free,
        Some(item) => Rights::Refused(item.name.clone()),
        None => Rights::Unknown,
    }
}

/// Why a pose with these rights is not saved, in words. None when it is.
pub(crate) fn refusal(rights: &Rights) -> Option<String> {
    match rights {
        Rights::Free => None,
        Rights::Refused(name) => Some(aurora_i18n::tr!("standin-pose-no-rights", name = name.as_str()).to_string()),
        Rights::Unknown => Some(aurora_i18n::tr!("standin-pose-unknown-rights").to_string()),
    }
}

/// What to say when a stand-in is about to play `asset`, one of its rights
/// bound: afterwards its poses are not saved. None when nothing changes.
pub(crate) fn play_warning(world: &World, asset: Uuid) -> Option<String> {
    if crate::world::standins::built_in(asset) {
        return None;
    }
    match animation_rights(world, asset) {
        Rights::Free => None,
        Rights::Refused(name) => Some(aurora_i18n::tr!("standin-play-warn-no-rights", name = name.as_str()).to_string()),
        Rights::Unknown => Some(aurora_i18n::tr!("standin-play-warn-unknown-rights").to_string()),
    }
}

/// A play that would end the adopted stand-in's saves is only told of the
/// first time: what to say instead of playing. None: play it. `choice` is
/// the same for animations chosen at once.
pub(crate) fn play_held_back(world: &mut World, asset: Uuid, choice: u64) -> Option<String> {
    let warned = world.standin_asked(choice).before.contains(&asset);
    let id = world.adopted_standin().and_then(|n| world.standin_id(n))?;
    if warned || rights(world, id) != Rights::Free {
        return None;
    }
    let warning = play_warning(world, asset)?;
    world.standin_asked(choice).now.push(asset);
    Some(warning)
}

/// A scale the poser keeps, as `rebase_pose` holds one: a shape slider can
/// flatten a skeleton axis to zero (#1249), which would refuse the whole pose.
fn held_scale(scale: Vec3) -> Vec3 {
    scale.signum() * scale.abs().clamp(Vec3::splat(1e-5), Vec3::splat(100.0))
}

fn rotation(value: [f32; 4]) -> Option<Quat> {
    let q = Quat::from_array(value);
    (q.is_finite() && (0.99..=1.01).contains(&q.length_squared())).then_some(q)
}

/// The held pose on the skeleton `base`: what it shows, and what it showed
/// when captured. A joint the file lacks, or holds badly, takes the
/// skeleton's rest.
fn restore(rig: &Rig, held: &HeldPose, base: &SkeletonBase) -> Option<(SubjectPose, SubjectPose)> {
    if base.local_pos.len() < rig.len() || base.scale.len() < rig.len() {
        return None;
    }
    let mut pose = SubjectPose {
        rotations: rig.local_rot.clone(),
        positions: base.local_pos[..rig.len()].to_vec(),
        scales: base.scale[..rig.len()].iter().map(|s| held_scale(*s)).collect(),
        locks: HashMap::new(),
        origin: rig.local_rot.clone(),
        hold_rotation: vec![false; rig.len()],
    };
    let mut from = pose.clone();
    let place = |into: &mut SubjectPose, bone: usize, turn: [f32; 4], offset: [f32; 3], scale: [f32; 3]| {
        if let Some(turn) = rotation(turn) {
            into.rotations[bone] = turn;
            into.origin[bone] = turn;
        }
        let offset = Vec3::from_array(offset);
        if offset.is_finite() && offset.abs().max_element() <= 50.0 {
            into.positions[bone] = base.local_pos[bone] + offset;
        }
        let scale = base.scale[bone] * Vec3::from_array(scale);
        if scale.is_finite() {
            into.scales[bone] = held_scale(scale);
        }
    };
    for joint in &held.joints {
        let Some(&bone) = rig.names.get(&joint.name) else { continue };
        place(&mut pose, bone, joint.rotation, joint.offset, joint.scale);
        match &joint.from {
            Some(was) => {
                place(&mut from, bone, was.rotation, was.offset, was.scale);
                if let Some(origin) = rotation(was.origin) {
                    pose.origin[bone] = origin;
                }
                pose.hold_rotation[bone] = was.hold;
            }
            None => place(&mut from, bone, joint.rotation, joint.offset, joint.scale),
        }
    }
    (pose.valid(rig) && from.valid(rig)).then_some((pose, from))
}

/// The held pose as drawn on the skeleton `base`.
pub(super) fn drawn(rig: &Rig, held: &HeldPose, base: &SkeletonBase) -> Option<SubjectPose> {
    restore(rig, held, base).map(|(pose, _)| pose)
}

/// What a stand-in shows, captured in its own space: far from the region's
/// origin, world places cost the last digits, and every joint would differ
/// from what it was.
pub(super) fn shown(world: &World, id: Uuid) -> Option<SubjectPose> {
    let rig = &world.avatar_lib.rig;
    let mut frame = Frame::subject(world, id)?;
    frame.joints = world
        .avatar_poses
        .get(&id)?
        .iter()
        .zip(&rig.default_world_inv)
        .map(|(p, inverse)| *p * inverse.inverse())
        .collect();
    frame.model = Mat4::IDENTITY;
    SubjectPose::capture(rig, &frame)
}

/// The poser's session on a stand-in: on what it holds, else on what it shows
/// (`shown`), with the rights `of_shown`. The joints it holds locked are locked
/// again where the pose puts them on a stand-in drawn at `model`.
pub(super) fn session(
    rig: &Rig,
    base: Arc<SkeletonBase>,
    held: Option<&HeldPose>,
    shown: Option<SubjectPose>,
    of_shown: Rights,
    model: Mat4,
) -> Option<data::Session> {
    let (pose, from) = match held {
        Some(held) => restore(rig, held, &base)?,
        None => {
            let pose = shown?;
            (pose.clone(), pose)
        }
    };
    let mut session = data::Session::new(pose);
    session.rights = Some(held.map_or(of_shown, |h| h.rights.clone()));
    session.base = Arc::new(from);
    session.rest = base;
    session.rest_initialized = true;
    let locked: Vec<usize> = held
        .iter()
        .flat_map(|h| &h.joints)
        .filter(|j| j.locked)
        .filter_map(|j| rig.names.get(&j.name).copied())
        .collect();
    if !locked.is_empty() {
        let pose = Arc::make_mut(&mut session.pose);
        let world = rig.world_with(&pose.rotations, Vec3::ZERO, &pose.positions, &pose.scales);
        pose.locks.extend(locked.into_iter().map(|bone| (bone, model * world[bone])));
    }
    Some(session)
}

/// The rights a stand-in's picture has now, for a session opened on it.
pub(super) fn shown_rights(world: &World, id: Uuid) -> Rights {
    rights(world, id)
}

/// Loads poses onto stand-ins from their menu, with the poser closed or open,
/// and keeps what each held pose draws.
#[derive(Default)]
pub struct StandInPoses {
    storage: storage::Service,
    drawn: HashMap<Uuid, (Arc<HeldPose>, Arc<SkeletonBase>, Arc<SubjectPose>)>,
}

impl StandInPoses {
    /// The pose each held stand-in here shows, but for those on the move.
    pub fn layers(&mut self, world: &World, mut base_for: impl FnMut(Uuid) -> Option<Arc<SkeletonBase>>) -> Vec<(Uuid, Arc<SubjectPose>)> {
        let mut layers = Vec::new();
        for (id, held) in world.held_standins() {
            if world.standin_moving(&id) {
                continue;
            }
            let Some(base) = base_for(id) else { continue };
            let pose = match self.drawn.get(&id) {
                Some((was, on, pose)) if Arc::ptr_eq(was, &held) && Arc::ptr_eq(on, &base) => pose.clone(),
                _ => {
                    let Some(pose) = drawn(&world.avatar_lib.rig, &held, &base) else {
                        continue;
                    };
                    let pose = Arc::new(pose);
                    self.drawn.insert(id, (held, base, pose.clone()));
                    pose
                }
            };
            layers.push((id, pose));
        }
        layers
    }

    /// What `id` shows now, to hold. None while it is not drawn.
    pub fn hold(world: &World, id: Uuid, base: Arc<SkeletonBase>) -> Option<HeldPose> {
        let rig = &world.avatar_lib.rig;
        let session = session(rig, base, None, shown(world, id), rights(world, id), Mat4::IDENTITY)?;
        keep(rig, &session, Mat4::IDENTITY)
    }

    /// Ask for a file (a saved pose, a classic one, an animation) for `id`.
    pub fn choose_file(&mut self, id: Uuid) {
        self.storage.job = Some(storage::Job::Load(None, document::LoadMode::All, id));
        // only the file asked for: the library is the poser's to list
        self.storage.ready = true;
    }

    /// The file chosen, once read: the pose each stand-in is to hold, and what
    /// there is to say.
    pub fn tick(
        &mut self,
        jobs: &Jobs,
        ctx: &egui::Context,
        world: &World,
        mut base_for: impl FnMut(Uuid) -> Option<Arc<SkeletonBase>>,
    ) -> (Vec<(Uuid, HeldPose)>, Option<String>) {
        if self.storage.job.is_none() && !self.storage.busy {
            return (Vec::new(), self.storage.message.take());
        }
        let loaded = self.storage.tick(
            jobs,
            ctx,
            world.agent_id,
            world.avatar_lib.rig.clone(),
            world.avatar_lib.skeleton.as_ref(),
        );
        let mut held = Vec::new();
        let mut failed = false;
        for (id, loaded) in loaded {
            match base_for(id).and_then(|base| loaded_onto(world, id, loaded, base)) {
                Some(kept) => held.push((id, kept)),
                None => failed = true,
            }
        }
        let said = self.storage.message.take();
        let said = if failed {
            Some(aurora_i18n::tr!("standin-pose-failed").to_string())
        } else {
            said
        };
        (held, said)
    }
}

/// A file or an animation loaded onto what `id` holds or shows: what it is
/// then to hold. None when it cannot be.
pub(super) fn loaded_onto(world: &World, id: Uuid, loaded: storage::Loaded, base: Arc<SkeletonBase>) -> Option<HeldPose> {
    let rig = &world.avatar_lib.rig;
    let model = Frame::subject(world, id)?.model;
    let now = world.standin_held(&id);
    // with nothing held, the joints a file leaves alone come from what it
    // shows: not from a stride
    if now.is_none() && !world.standin_settled(&id) {
        return None;
    }
    let mut session = session(rig, base, now.as_deref(), shown(world, id), rights(world, id), model)?;
    apply_loaded(rig, &mut session, loaded, model)?;
    keep(rig, &session, model)
}
