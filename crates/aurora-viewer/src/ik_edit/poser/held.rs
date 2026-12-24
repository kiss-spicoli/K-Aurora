//! Posing the user's local stand-ins: a pose the stand-in holds, drawn with the
//! poser closed, and loaded or held from its menu. On our screen only: nothing
//! is sent. Aurora's own.

use super::*;
use crate::{
    scene::anim::SkeletonBase,
    world::standins::held::{HeldJoint, HeldPose},
};

/// Below this a skeleton scale axis is flat (a shape slider at its zero), and a
/// ratio to it means nothing.
const FLAT: f32 = 1e-5;

/// What to keep of `pose`, drawn at `model` on the skeleton `base`.
pub(super) fn keep(rig: &Rig, pose: &SubjectPose, model: Mat4, base: &SkeletonBase) -> Option<HeldPose> {
    let pose = pose.snapshot(rig, model)?;
    if base.local_pos.len() < rig.len() || base.scale.len() < rig.len() {
        return None;
    }
    let joints = rig
        .canonical_names
        .iter()
        .enumerate()
        .map(|(bone, name)| {
            let (now, rest) = (pose.scales[bone], base.scale[bone]);
            let ratio = Vec3::select(rest.abs().cmpge(Vec3::splat(FLAT)), now / rest, Vec3::ONE);
            HeldJoint {
                name: name.clone(),
                rotation: pose.rotations[bone].to_array(),
                offset: (pose.positions[bone] - base.local_pos[bone]).to_array(),
                scale: ratio.to_array(),
            }
        })
        .collect();
    Some(HeldPose { joints })
}

/// The held pose on the skeleton `base`, every joint authored in full, so that
/// the poser's Save writes all of it. A joint the file lacks, or holds badly,
/// takes the skeleton's rest.
pub(super) fn drawn(rig: &Rig, held: &HeldPose, base: &SkeletonBase) -> Option<SubjectPose> {
    if base.local_pos.len() < rig.len() || base.scale.len() < rig.len() {
        return None;
    }
    let mut pose = SubjectPose {
        rotations: rig.local_rot.clone(),
        positions: base.local_pos[..rig.len()].to_vec(),
        scales: base.scale[..rig.len()].to_vec(),
        locks: HashMap::new(),
        origin: rig.local_rot.clone(),
        hold_rotation: vec![true; rig.len()],
    };
    for joint in &held.joints {
        let Some(&bone) = rig.names.get(&joint.name) else { continue };
        let rotation = Quat::from_array(joint.rotation);
        if rotation.is_finite() && (0.99..=1.01).contains(&rotation.length_squared()) {
            pose.rotations[bone] = rotation;
        }
        let offset = Vec3::from_array(joint.offset);
        if offset.is_finite() && offset.abs().max_element() <= 50.0 {
            pose.positions[bone] += offset;
        }
        let scale = base.scale[bone] * Vec3::from_array(joint.scale);
        if data::scale_valid(scale) {
            pose.scales[bone] = scale;
        }
    }
    pose.valid(rig).then_some(pose)
}

/// The poser's session on a stand-in: on what it holds, else on what it shows
/// (`shown`). Its positions and scales count from the skeleton, so that a
/// saved pose carries the pelvis's own offset.
pub(super) fn session(rig: &Rig, base: Arc<SkeletonBase>, held: Option<&HeldPose>, shown: Option<SubjectPose>) -> Option<data::Session> {
    let pose = match held {
        Some(held) => drawn(rig, held, &base)?,
        None => {
            let mut pose = shown?;
            whole(rig, &mut pose);
            pose
        }
    };
    if base.local_pos.len() < rig.len() || base.scale.len() < rig.len() {
        return None;
    }
    let mut from = pose.clone();
    from.positions = base.local_pos[..rig.len()].to_vec();
    from.scales = base.scale[..rig.len()].to_vec();
    let mut session = data::Session::new(pose);
    session.base = Arc::new(from);
    session.rest = base;
    session.rest_initialized = true;
    Some(session)
}

/// Every joint authored in full from the rest rotation.
fn whole(rig: &Rig, pose: &mut SubjectPose) {
    pose.origin.clone_from(&rig.local_rot);
    pose.hold_rotation = vec![true; rig.len()];
}

/// A file or an animation loaded onto a stand-in: its changes apply on the pose
/// it shows, and the result is held whole again.
pub(super) fn apply_on_shown(rig: &Rig, session: &mut data::Session, load: impl FnOnce(&mut data::Session) -> bool) -> bool {
    let before = session.pose.clone();
    {
        let pose = Arc::make_mut(&mut session.pose);
        pose.origin.clone_from(&pose.rotations);
        pose.hold_rotation = vec![false; rig.len()];
    }
    let done = load(session);
    if done {
        // the undo step is the pose as it was
        if let Some(step) = session.undo.last_mut() {
            *step = before;
        }
        whole(rig, Arc::make_mut(&mut session.pose));
    } else {
        session.pose = before;
    }
    done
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
    pub fn hold(world: &World, id: Uuid, base: &SkeletonBase) -> Option<HeldPose> {
        let frame = Frame::subject(world, id)?;
        let pose = SubjectPose::capture(&world.avatar_lib.rig, &frame)?;
        keep(&world.avatar_lib.rig, &pose, frame.model, base)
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
        let rig = &world.avatar_lib.rig;
        let mut held = Vec::new();
        for (id, loaded) in loaded {
            let (Some(frame), Some(base)) = (Frame::subject(world, id), base_for(id)) else {
                continue;
            };
            let now = world.standin_held(&id);
            let shown = SubjectPose::capture(rig, &frame);
            let Some(mut session) = session(rig, base.clone(), now.as_deref(), shown) else {
                continue;
            };
            if apply_on_shown(rig, &mut session, |session| {
                apply_loaded(rig, session, loaded, frame.model).is_some()
            }) && let Some(kept) = keep(rig, &session.pose, frame.model, &base)
            {
                held.push((id, kept));
            }
        }
        (held, self.storage.message.take())
    }
}
