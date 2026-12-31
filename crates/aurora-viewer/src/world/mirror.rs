//! The animation editor's stand-in partner: a mirror of our own avatar as
//! Person B, to make a couple animation alone. It is a client-only copy
//! (`objects::PREVIEW_REGION`, like Blender Live's previews) of our avatar
//! and of what it wears in the world (not the HUDs), under ids of its own,
//! so that the scene gives it its own skeleton and pose. Its shape and bakes
//! are read from ours (`appearance_of`), so it looks like us as we change.
//! Nothing about it is sent to the region, and no one else sees it.

use super::*;
use aurora_net::objects::ObjectUpdate;
use objects::PREVIEW_REGION;

/// The local ids of the mirror's objects, far above Blender Live's.
const FIRST_LOCAL: u32 = 0xFFF0_0000;
/// Where it appears: in front of us, facing us (metres).
const DISTANCE: f32 = 1.0;

/// An avatar and what it wears, as it was when taken: the objects, each
/// with the place in the list of its parent, and its material overrides.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct AvatarParts(Vec<Part>);

impl AvatarParts {
    /// An avatar first, and each worn thing after its parent: what placing
    /// it relies on (a list read from disk is checked).
    pub(super) fn is_sound(&self) -> bool {
        self.0.first().is_some_and(|root| root.parent.is_none() && root.update.is_avatar())
            && self.0.len() < super::standins::LOCALS_EACH as usize
            && self
                .0
                .iter()
                .enumerate()
                .skip(1)
                .all(|(i, part)| part.parent.is_some_and(|p| p < i))
    }

    /// The height of the avatar object (what the region places it by): its
    /// root stands half of it above the floor.
    pub(super) fn body_height(&self) -> f32 {
        self.0.first().map_or(0.0, |root| root.update.scale.z)
    }

    /// The inventory items its worn things come from.
    pub(super) fn worn_items(&self) -> Vec<Uuid> {
        self.0
            .iter()
            .filter_map(|part| objects::attachment_item_of(&part.update.name_values))
            .collect()
    }

    /// This avatar in other clothes: its body, of what it wears only the
    /// things worn from an item of `keep`, and then `other`'s things, one
    /// there already not twice. The skin painted on the body is `other`'s.
    pub(super) fn dressed_with(&self, keep: &std::collections::HashSet<Uuid>, other: &AvatarParts) -> AvatarParts {
        let mut parts: Vec<Part> = self.0.first().cloned().into_iter().collect();
        if let (Some(body), Some(theirs)) = (parts.first_mut(), other.0.first()) {
            body.update.texture_entry = theirs.update.texture_entry.clone();
            body.still = theirs.still.clone();
        }
        let mut items = std::collections::HashSet::new();
        let mut sources = std::collections::HashSet::new();
        self.add_worn(&mut parts, |part| {
            let item = objects::attachment_item_of(&part.update.name_values);
            item.is_some_and(|item| !item.is_nil() && keep.contains(&item) && items.insert(item)) && sources.insert(part.source)
        });
        other.add_worn(&mut parts, |part| {
            // (one worn from no item has only its own id to be known by)
            let item = objects::attachment_item_of(&part.update.name_values);
            item.is_none_or(|item| item.is_nil() || items.insert(item)) && sources.insert(part.source)
        });
        AvatarParts(parts)
    }

    /// Each worn thing by itself, with all of it: those that come from an
    /// inventory item.
    pub(super) fn pieces(&self) -> Vec<Piece> {
        let mut pieces: Vec<Piece> = Vec::new();
        // the piece and the place in it of each of ours
        let mut places: HashMap<usize, (usize, usize)> = HashMap::new();
        for (i, part) in self.0.iter().enumerate().skip(1) {
            let (piece, parent) = match part.parent {
                Some(0) => (pieces.len(), None),
                Some(p) => match places.get(&p) {
                    Some(&(piece, place)) => (piece, Some(place)),
                    None => continue,
                },
                None => continue,
            };
            if parent.is_none() {
                pieces.push(Piece(Vec::new()));
            }
            places.insert(i, (piece, pieces[piece].0.len()));
            pieces[piece].0.push(Part { parent, ..part.clone() });
        }
        pieces.retain(Piece::is_sound);
        pieces
    }

    /// This avatar's body wearing `pieces` and nothing else.
    pub(super) fn of_pieces(&self, pieces: &[Piece]) -> AvatarParts {
        let mut parts: Vec<Part> = self.0.first().cloned().into_iter().collect();
        for piece in pieces {
            let first = parts.len();
            parts.extend(piece.0.iter().map(|part| Part {
                parent: Some(part.parent.map_or(0, |p| first + p)),
                ..part.clone()
            }));
        }
        AvatarParts(parts)
    }

    /// Put onto `parts` the worn things `take` wants, each with all of it.
    fn add_worn(&self, parts: &mut Vec<Part>, mut take: impl FnMut(&Part) -> bool) {
        // the place each of ours has in `parts`
        let mut places = HashMap::from([(0, 0)]);
        for (i, part) in self.0.iter().enumerate().skip(1) {
            let Some(parent) = part.parent else { continue };
            if parent == 0 && !take(part) {
                continue;
            }
            let Some(&place) = places.get(&parent) else { continue };
            places.insert(i, parts.len());
            parts.push(Part {
                parent: Some(place),
                ..part.clone()
            });
        }
    }
}

/// One worn thing with all of it, its root first: what is kept of it so
/// that a stand-in can be dressed in it while we do not wear it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Piece(Vec<Part>);

impl Piece {
    /// How many prims it has.
    pub(super) fn part_count(&self) -> usize {
        self.0.len()
    }

    /// The inventory item it is worn from.
    pub(super) fn item(&self) -> Option<Uuid> {
        let root = self.0.first()?;
        objects::attachment_item_of(&root.update.name_values).filter(|item| !item.is_nil())
    }

    /// A thing worn on the body (not a HUD) from an item, each part after
    /// its parent, and no avatar (a piece read from disk is checked).
    pub(super) fn is_sound(&self) -> bool {
        // (the state holds the attachment point with its nibbles swapped)
        let on_body = self
            .0
            .first()
            .is_some_and(|root| !(31..=38).contains(&root.update.state.rotate_left(4)));
        on_body
            && self.item().is_some()
            && self.0.len() < super::standins::LOCALS_EACH as usize
            && self.0.iter().enumerate().all(|(i, part)| {
                !part.update.is_avatar()
                    && if i == 0 {
                        part.parent.is_none()
                    } else {
                        part.parent.is_some_and(|p| p < i)
                    }
            })
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Part {
    parent: Option<usize>,
    update: ObjectUpdate,
    /// The id it had.
    source: Uuid,
    material: Option<Arc<[(u8, aurora_assets::material::PbrOverride)]>>,
    /// Its still frame, for a copy made at once. Not kept on disk: the
    /// texture entry taken already shows it.
    #[serde(skip)]
    still: Option<objects::StillFrame>,
}

/// The mirror's objects.
#[derive(Debug, Clone, PartialEq)]
pub struct Mirror {
    pub id: Uuid,
    root: ObjKey,
}

/// The mirror's avatar id for `agent`: fixed, so that a mirror made again
/// finds the scene's state of the last one gone.
pub fn mirror_id(agent: Uuid) -> Uuid {
    Uuid::from_u128(agent.as_u128() ^ 0x6d69_7272_6f72_0000_0000_0000_0000_0001)
}

/// A full update that makes `object` again, as a client-only copy.
pub(super) fn copy_of(object: &objects::Object, full_id: Uuid, local_id: u32, parent_id: u32) -> ObjectUpdate {
    ObjectUpdate {
        local_id,
        full_id,
        parent_id,
        pcode: object.pcode,
        state: object.state,
        crc: 0,
        material: object.prim_material,
        click_action: 0,
        scale: object.scale,
        position: object.position,
        rotation: object.rotation,
        velocity: Vec3::ZERO,
        acceleration: Vec3::ZERO,
        angular_velocity: Vec3::ZERO,
        update_flags: 0,
        owner_id: object.owner_id,
        volume: object.volume,
        texture_entry: object.te.clone(),
        extra: object.extra.clone(),
        name_values: object.name_values.clone(),
        text: String::new(),
        text_color: [0; 4],
        media_url: String::new(),
        tree_species: object.tree_species,
        texture_anim: object.copied_tex_anim(),
        foot_plane: None,
        particles: aurora_net::objects::ParticleUpdate::Keep,
        sound: Default::default(),
    }
}

impl World {
    /// The mirror's avatar id, while there is one.
    pub fn mirror(&self) -> Option<Uuid> {
        self.mirror.as_ref().map(|mirror| mirror.id)
    }

    pub fn is_mirror(&self, id: &Uuid) -> bool {
        self.mirror.as_ref().is_some_and(|mirror| mirror.id == *id)
    }

    /// Whose appearance `avatar` shows: ours for the mirror.
    pub(crate) fn appearance_of(&self, avatar: &Uuid) -> Uuid {
        if self.is_local_copy(avatar) { self.agent_id } else { *avatar }
    }

    /// Make the mirror (or keep the one there): a copy of our avatar and
    /// what it wears, standing `DISTANCE` in front of us and facing us.
    /// None while our avatar is not in the world.
    pub fn spawn_mirror(&mut self) -> Option<Uuid> {
        if let Some(id) = self.mirror()
            && self.objects.index_of_uuid(&id).is_some()
        {
            return Some(id);
        }
        self.remove_mirror();
        let id = mirror_id(self.agent_id);
        let facing = self.agent.body_rotation();
        let position = self.agent.position + facing * Vec3::new(DISTANCE, 0.0, 0.0);
        let rotation = facing * glam::Quat::from_rotation_z(std::f32::consts::PI);
        let root = self.copy_own_avatar(id, FIRST_LOCAL, position, rotation, true)?;
        self.mirror = Some(Mirror { id, root });
        log::info!("animation editor: a mirror of our avatar stands in as Person B");
        Some(id)
    }

    /// Make a client-only copy of our avatar and of what it wears (not the
    /// HUDs), as avatar `id` with local ids from `first_local`, its root at
    /// `position` turned by `rotation`; without their lights, projectors and
    /// reflection probes unless `lights`. Shared by the mirror and the AO
    /// window's preview skeleton (ao_preview.rs), whose worn copies give it
    /// our rigged meshes' joint positions. None while our avatar is not in
    /// the world.
    pub(super) fn copy_own_avatar(
        &mut self,
        id: Uuid,
        first_local: u32,
        position: Vec3,
        rotation: glam::Quat,
        lights: bool,
    ) -> Option<ObjKey> {
        let parts = self.capture_own_avatar(lights)?;
        Some(self.place_avatar(&parts, id, first_local, position, rotation))
    }

    /// What our avatar wears now, to be put down as a copy at once or later
    /// (a stand-in keeps it): the avatar and its worn objects (not the
    /// HUDs), parents before their children.
    pub(super) fn capture_own_avatar(&self, lights: bool) -> Option<AvatarParts> {
        let own = self.objects.index_of_uuid(&self.agent_id)?;
        let avatar = self.objects.get(own)?;
        let mut parts = vec![Part {
            parent: None,
            update: copy_of(avatar, Uuid::nil(), 0, 0),
            source: avatar.full_id,
            material: self.gltf_overrides.get(&avatar.key).cloned(),
            still: avatar.still_frame(),
        }];
        let mut index_of = HashMap::new();
        index_of.insert(avatar.key, 0usize);
        // what we wear, parents before their children; not the HUDs, which
        // would show twice on the screen
        for idx in self.objects.subtree(own).into_iter().skip(1) {
            // (not the copies drawn from the cache, which go when the
            // region's objects come: the copy would keep them)
            let Some(object) = self.objects.get(idx).filter(|o| !super::avatar_cache::is_copy(o.key)) else {
                continue;
            };
            let Some(&parent) = object.parent_key().and_then(|key| index_of.get(&key)) else {
                continue;
            };
            // not the HUDs, which would show twice on the screen
            if parent == 0 && (object.is_avatar() || (31..=38).contains(&object.attachment_point())) {
                continue;
            }
            let mut update = copy_of(object, Uuid::nil(), 0, 0);
            if !lights {
                update.extra.light = None;
                update.extra.light_image = None;
                update.extra.reflection_probe = None;
            }
            index_of.insert(object.key, parts.len());
            parts.push(Part {
                parent: Some(parent),
                update,
                source: object.full_id,
                material: self.gltf_overrides.get(&object.key).cloned(),
                still: object.still_frame(),
            });
        }
        Some(AvatarParts(parts))
    }

    /// Put `parts` down as avatar `id` (local ids from `first_local`), its
    /// root at `position` turned by `rotation`.
    pub(super) fn place_avatar(&mut self, parts: &AvatarParts, id: Uuid, first_local: u32, position: Vec3, rotation: glam::Quat) -> ObjKey {
        for (i, part) in parts.0.iter().enumerate() {
            let local = first_local + i as u32;
            let mut update = part.update.clone();
            update.local_id = local;
            // (nothing read from disk makes a copy one to edit)
            update.update_flags = 0;
            let parent = part.parent.map(|p| first_local + p as u32);
            update.parent_id = parent.unwrap_or(0);
            update.full_id = if i == 0 {
                id
            } else {
                Uuid::from_u128(id.as_u128() ^ part.source.as_u128().rotate_left(1))
            };
            if i == 0 {
                // a root of its own, even when we sit
                update.position = position;
                update.rotation = rotation;
            }
            let parent_key = parent.map(|local_id| ObjKey {
                region: PREVIEW_REGION,
                local_id,
            });
            self.objects.upsert_preview_copy(parent_key, update, part.still.clone());
            // (PBR material overrides are held apart from the objects)
            let key = ObjKey {
                region: PREVIEW_REGION,
                local_id: local,
            };
            match part.material.clone() {
                Some(sides) => self.gltf_overrides.insert(key, sides),
                None => self.gltf_overrides.remove(&key),
            };
        }
        ObjKey {
            region: PREVIEW_REGION,
            local_id: first_local,
        }
    }

    /// Take the mirror away, with what it wears.
    pub fn remove_mirror(&mut self) {
        if let Some(mirror) = self.mirror.take() {
            self.kill_objects(mirror.root.region, &[mirror.root.local_id]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_with_avatar() -> World {
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        let me = Uuid::from_u128(0xA0E0_A6E1_0000_0000_0000_0000_0000_0001);
        world.agent_id = me;
        let (handle, avatar) = crate::demo::events()
            .into_iter()
            .find_map(|ev| match ev {
                aurora_net::NetEvent::ObjectUpdates { handle, objects } => {
                    objects.into_iter().find(|o| o.full_id == me).map(|o| (handle, o))
                }
                _ => None,
            })
            .expect("demo contains our avatar");
        world.main_region = Some(handle);
        world.ensure_region(handle, (256, 256));
        // a hat on the skull (2) and a HUD at the centre (35)
        let worn = |local_id: u32, point: u8| {
            let mut prim = avatar.clone();
            prim.pcode = 9;
            prim.local_id = local_id;
            prim.full_id = Uuid::from_u128(local_id as u128);
            prim.parent_id = avatar.local_id;
            prim.state = (point & 0x0F) << 4 | (point >> 4);
            prim.position = Vec3::ZERO;
            prim
        };
        let objects = vec![avatar.clone(), worn(70_001, 2), worn(70_002, 35)];
        world.apply(aurora_net::NetEvent::ObjectUpdates { handle, objects });
        world
    }

    #[test]
    fn the_mirror_copies_us_and_what_we_wear_but_not_the_huds() {
        let mut world = world_with_avatar();
        // a texture animation at rate 0 on the hat, which its script has
        // moved since: the copy has both
        let still = aurora_net::objects::TextureAnim {
            mode: aurora_net::objects::TextureAnim::ON,
            face: -1,
            ..Default::default()
        };
        let own = world.objects.index_of_uuid(&world.agent_id).expect("us");
        let hat = (world.objects.subtree(own).into_iter())
            .find(|&i| world.objects.get(i).is_some_and(|o| !o.is_avatar() && o.attachment_point() == 2))
            .expect("the hat");
        let te = {
            let hat = world.objects.get_mut(hat).expect("the hat");
            hat.tex_anim = Some(still);
            let te = std::sync::Arc::make_mut(hat.te.get_or_insert_with(Default::default));
            te.faces[0].offset_s = 0.375;
            hat.te.clone()
        };
        let id = world.spawn_mirror().expect("a mirror");
        assert_ne!(id, world.agent_id);
        assert_eq!(world.spawn_mirror(), Some(id), "the same one again");
        let idx = world.objects.index_of_uuid(&id).expect("drawn");
        let mirror = world.objects.get(idx).expect("mirror");
        assert!(mirror.is_avatar() && mirror.is_client_preview() && mirror.parent_id == 0);
        let worn: Vec<_> = world
            .objects
            .children_of(&mirror.key)
            .iter()
            .filter_map(|&i| world.objects.get(i))
            .map(|o| o.attachment_point())
            .collect();
        assert_eq!(worn, vec![2], "the hat, not the HUD");
        let copy = world.objects.children_of(&mirror.key)[0];
        let copy = world.objects.get(copy).expect("the hat's copy");
        assert_eq!((copy.tex_anim, &copy.te), (Some(still), &te));
        assert_eq!(world.appearance_of(&id), world.agent_id);
        world.remove_mirror();
        assert!(world.objects.index_of_uuid(&id).is_none());
        assert_eq!(world.objects.avatars().count(), 1);
        assert!(world.mirror().is_none());
    }
}
