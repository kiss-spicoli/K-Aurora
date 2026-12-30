//! "Dress like...": a stand-in keeps its body and its "Me" outfit's
//! attachments and puts on other things.

use aurora_net::NetCommand;

use super::*;
use crate::world::inventory::{FetchState, Folder};
use crate::world::{appearance, outfit, outfit_folders};

/// What a "Me" outfit's name begins with, until the user chooses a word.
pub const ME_WORD: &str = "me";

/// The demo's made-up pieces.
pub const DEMO_YELLOW: u128 = 0x57a9_f000;
pub const DEMO_BLUE: u128 = 0x57a9_f001;
pub const DEMO_RED: u128 = 0x57a9_f002;

/// "me" and "Me - summer" begin with the word; "Medieval gown" does not.
fn is_me_name(name: &str, word: &str) -> bool {
    let word = word.trim().to_lowercase();
    let word = if word.is_empty() { ME_WORD } else { &word };
    let name = name.trim().to_lowercase();
    name.strip_prefix(word)
        .is_some_and(|rest| !rest.chars().next().is_some_and(char::is_alphanumeric))
}

impl World {
    pub fn set_me_word(&mut self, word: &str) {
        if self.standins.me_word != word {
            self.standins.me_word = word.to_owned();
        }
    }

    fn me_outfits(&self) -> impl Iterator<Item = &Folder> {
        let inv = &self.inventory;
        inv.folders.values().filter(move |f| {
            !f.library
                && f.info.type_default == appearance::FT_OUTFIT
                && outfit_folders::container(inv, f.info.parent)
                && is_me_name(&f.info.name, &self.standins.me_word)
        })
    }

    /// The "Me" outfit all of whose attachments we wear; when several or
    /// none fit, the one `noted`.
    fn current_me_outfit(&self, noted: Option<Uuid>) -> Option<Uuid> {
        let worn: Vec<Uuid> = self.outfit_attachment_items().into_iter().collect();
        self.only_me_outfit_in(&worn)
            .or_else(|| noted.filter(|id| self.me_outfits().any(|f| f.info.id == *id)))
    }

    /// The one "Me" outfit all of whose attachments are among `worn`.
    fn only_me_outfit_in(&self, worn: &[Uuid]) -> Option<Uuid> {
        let mut fits = self.me_outfits().filter(|f| {
            let objects = outfit::cof_objects(&self.inventory, f.info.id);
            f.state == FetchState::Fetched && !objects.is_empty() && objects.iter().all(|item| worn.contains(item))
        });
        match (fits.next(), fits.next()) {
            (Some(one), None) => Some(one.info.id),
            _ => None,
        }
    }

    /// Demo only: put on us a made-up piece that can be seen.
    fn demo_wear(&mut self, id: u128, name: &str, point: u8, color: [f32; 4]) {
        let item = Uuid::from_u128(id);
        let (owner, root) = (self.agent_id, self.inventory.root);
        self.inventory.items.insert(
            item,
            aurora_net::inventory::InvItem {
                id: item,
                parent: root,
                name: name.into(),
                asset_type: 6,
                inv_type: 6,
                owner,
                ..Default::default()
            },
        );
        let request = aurora_net::AttachRequest {
            item_id: item,
            owner_id: owner,
            point,
            add: true,
            flags: 0,
            group_mask: 0,
            everyone_mask: 0,
            next_owner_mask: 0,
            name: name.into(),
            desc: String::new(),
        };
        self.apply(aurora_net::NetEvent::ObjectUpdates {
            handle: self.main_region.unwrap_or_default(),
            objects: vec![crate::demo::visible_attachment(&request, color)],
        });
    }

    /// Demo only: the blue piece comes off us and a red one goes on.
    pub fn demo_change_worn(&mut self) {
        let blue = Uuid::from_u128(DEMO_BLUE);
        let found = self.objects.index_of_uuid(&self.agent_id).and_then(|own| {
            self.objects
                .subtree(own)
                .into_iter()
                .filter_map(|i| self.objects.get(i))
                .find(|o| crate::world::objects::attachment_item_of(&o.name_values) == Some(blue))
                .map(|o| o.key.local_id)
        });
        if let (Some(local), Some(handle)) = (found, self.main_region) {
            self.kill_objects(handle, &[local]);
        }
        self.demo_wear(DEMO_RED, "Demo red hat", 2, [0.9, 0.1, 0.1, 1.0]);
    }

    /// Demo only: an outfit "Me" under My Outfits, linking what we wear, and
    /// after it a blue piece that is not of it.
    pub fn demo_me_outfit(&mut self) {
        self.demo_wear(DEMO_YELLOW, "Demo yellow brooch", 1, [0.95, 0.8, 0.1, 1.0]);
        let worn = self.outfit_attachment_items();
        log::info!("demo standins: the Me outfit links {} worn items", worn.len());
        let inv = &mut self.inventory;
        let folder = |id: u128, parent: Uuid, name: &str, kind| Folder {
            info: aurora_net::inventory::InvFolder {
                id: Uuid::from_u128(id),
                parent,
                name: name.into(),
                type_default: kind,
                ..Default::default()
            },
            children: Vec::new(),
            items: Vec::new(),
            state: FetchState::Fetched,
            library: false,
        };
        let my = match inv
            .folders
            .values()
            .find(|f| f.info.type_default == appearance::FT_MY_OUTFITS && !f.library)
        {
            Some(f) => f.info.id,
            None => {
                let id = Uuid::from_u128(0x57a9_d000);
                inv.folders
                    .insert(id, folder(id.as_u128(), inv.root, "My Outfits", appearance::FT_MY_OUTFITS));
                id
            }
        };
        let mut me = folder(0x57a9_d001, my, "Me", appearance::FT_OUTFIT);
        for (n, target) in worn.into_iter().enumerate() {
            let Some(mut link) = inv.items.get(&target).cloned() else {
                continue;
            };
            link.id = Uuid::from_u128(0x57a9_e000 + n as u128);
            link.parent = me.info.id;
            link.asset_type = 24;
            link.asset_id = target;
            me.items.push(link.id);
            inv.items.insert(link.id, link);
        }
        inv.folders.insert(me.info.id, me);
        self.demo_wear(DEMO_BLUE, "Demo blue band", 5, [0.1, 0.3, 0.95, 1.0]);
    }

    /// The "Me" outfit to note on a stand-in made like us now, which had
    /// `old` noted. When we cannot tell (several fit, or `old` is not read),
    /// `old` stays.
    pub(super) fn me_note_made_like_us(&self, old: Option<Uuid>) -> Option<Uuid> {
        let worn: Vec<Uuid> = self.outfit_attachment_items().into_iter().collect();
        self.only_me_outfit_in(&worn).or_else(|| {
            old.filter(|id| {
                self.me_outfits().any(|f| {
                    let objects = outfit::cof_objects(&self.inventory, f.info.id);
                    f.info.id == *id
                        && (f.state != FetchState::Fetched || !objects.is_empty() && objects.iter().all(|item| worn.contains(item)))
                })
            })
        })
    }

    /// The "Me" outfit to note on a new stand-in.
    pub(super) fn worn_me_outfit(&self) -> Option<Uuid> {
        self.current_me_outfit(None)
    }

    /// Ask for the "Me" outfits not read yet.
    pub fn fetch_me_outfits(&mut self) -> Vec<NetCommand> {
        let unread: Vec<Uuid> = self
            .me_outfits()
            .filter(|f| f.state != FetchState::Fetched)
            .map(|f| f.info.id)
            .collect();
        let failed: Vec<Uuid> = self
            .me_outfits()
            .filter(|f| f.state == FetchState::Failed)
            .map(|f| f.info.id)
            .collect();
        let inventory = &self.inventory;
        self.standins
            .me_failed
            .retain(|id| inventory.folders.get(id).is_some_and(|f| f.state != FetchState::Fetched));
        self.standins.me_failed.extend(failed);
        let agent = self.agent_id;
        unread
            .into_iter()
            .flat_map(|id| appearance::prepare_contents(&mut self.inventory, agent, id))
            .collect()
    }

    /// The "Me" outfit whose attachments the stand-in would keep, and its
    /// name.
    pub fn standin_me_outfit(&self, number: u32) -> Result<(Uuid, String), Refusal> {
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        let standin = &self.standins.list[index];
        if standin.locked.is_some() {
            return Err(Refusal::OutfitShut);
        }
        let Some(outfit) = standin.outfit.as_ref().filter(|_| self.own_outfit_whole()) else {
            return Err(Refusal::OutfitLoading);
        };
        // one that failed to be read does not stand in the way of another,
        // unless it is the one noted and is being asked again
        let failed = &self.standins.me_failed;
        if self.me_outfits().any(|f| {
            matches!(f.state, FetchState::Unknown | FetchState::Fetching) && (!failed.contains(&f.info.id) || standin.me == Some(f.info.id))
        }) {
            return Err(Refusal::MeReading);
        }
        // (no note: it may have been made before the folders were read)
        let read = |id: Uuid| self.inventory.folders.get(&id).filter(|f| f.state == FetchState::Fetched);
        let found = self
            .current_me_outfit(standin.me)
            .and_then(read)
            .or_else(|| self.only_me_outfit_in(&outfit.parts.worn_items()).and_then(read));
        match found {
            // what it is said to keep has to be there to be kept
            Some(f) => {
                let keep = outfit::cof_objects(&self.inventory, f.info.id);
                if keep.is_empty() {
                    return Err(Refusal::MeEmpty);
                }
                let (its, ours) = (outfit.parts.worn_items(), self.outfit_attachment_items());
                if keep.iter().any(|item| !its.contains(item) && !ours.contains(item)) {
                    return Err(Refusal::MePiece);
                }
                Ok((f.info.id, f.info.name.clone()))
            }
            None if self
                .me_outfits()
                .any(|f| f.state != FetchState::Fetched && (f.state == FetchState::Failed || failed.contains(&f.info.id))) =>
            {
                Err(Refusal::MeFailed)
            }
            None => Err(Refusal::NoMeOutfit),
        }
    }

    /// The attachments our outfit lists that are not on us, so that dressing
    /// the stand-in now would leave them out; what it keeps of its own is not
    /// counted.
    pub fn standin_dress_missing(&self, number: u32) -> Vec<Uuid> {
        let Some(listed) = outfit::current_outfit_objects(&self.inventory) else {
            return Vec::new();
        };
        let kept: Vec<Uuid> = match (self.standin_me_outfit(number), self.standins.position_of(number)) {
            (Ok((me, _)), Some(index)) => {
                let keep = outfit::cof_objects(&self.inventory, me);
                let its = self.standins.list[index].outfit.as_ref().map(|o| o.parts.worn_items());
                its.unwrap_or_default().into_iter().filter(|item| keep.contains(item)).collect()
            }
            _ => Vec::new(),
        };
        let ours = self.outfit_attachment_items();
        listed
            .into_iter()
            .filter(|item| !ours.contains(item) && !kept.contains(item))
            .collect()
    }

    /// The inventory items a stand-in wears.
    pub fn standin_worn_items(&self, number: u32) -> Vec<Uuid> {
        let index = self.standins.position_of(number);
        let outfit = index.and_then(|i| self.standins.list[i].outfit.as_ref());
        outfit.map(|o| o.parts.worn_items()).unwrap_or_default()
    }

    /// The name of an inventory item, when we know it.
    pub fn standin_piece_name(&self, item: Uuid) -> Option<String> {
        self.inventory.items.get(&item).map(|i| i.name.clone()).filter(|n| !n.is_empty())
    }

    /// "What you wear now": it keeps its shape and its "Me" outfit's
    /// attachments, and puts on the rest of ours, with our skin.
    pub fn dress_standin_in_worn(&mut self, number: u32) -> Result<(), Refusal> {
        let (me, _) = self.standin_me_outfit(number)?;
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        let old = self.standins.list[index].outfit.clone().ok_or(Refusal::OutfitLoading)?;
        let ours = self.capture_outfit(old.generation + 1).ok_or(Refusal::NotReady)?;
        let keep = outfit::cof_objects(&self.inventory, me).into_iter().collect();
        let parts = old.parts.dressed_with(&keep, &ours.parts);
        if !parts.is_sound() {
            return Err(Refusal::TooMuch);
        }
        let dressed = Outfit {
            id: ours.id,
            parts,
            params: old.params.clone(),
            hover: old.hover,
            half: old.half,
            bakes: ours.bakes.clone(),
            generation: ours.generation,
        };
        // (kept with the outfit, which is on even when it cannot be drawn here)
        self.standins.list[index].me = Some(me);
        self.put_on(index, Arc::new(dressed))
    }
}

#[cfg(test)]
mod tests {
    use aurora_net::inventory::{InvFolder, InvItem};

    use super::*;

    #[test]
    fn a_me_outfit_is_one_whose_name_begins_with_the_word() {
        for name in ["me", "Me", "ME - summer", " me (old)", "Me_2"] {
            assert!(is_me_name(name, ""), "{name}");
        }
        for name in ["Medieval gown", "Mesh", "Summer me", ""] {
            assert!(!is_me_name(name, ""), "{name}");
        }
        assert!(is_me_name("Moi été", "moi"));
        assert!(!is_me_name("me", "moi"));
    }

    const HAT_ITEM: u128 = 500;
    const SCARF_ITEM: u128 = 501;
    const SCARF: u32 = 9101;

    /// Put `item` on us as object `local`.
    fn wear(w: &mut World, local: u32, item: u128) {
        let me = w.objects.index_of_uuid(&w.agent_id).expect("us");
        let (handle, avatar) = (w.main_region.expect("region"), w.objects.get(me).expect("us").key.local_id);
        let mut update = crate::world::mirror::copy_of(w.objects.get(me).expect("us"), Uuid::from_u128(u128::from(local)), local, avatar);
        update.pcode = 9;
        update.state = 2 << 4;
        update.name_values = format!("AttachItemID STRING RW SV {}", Uuid::from_u128(item));
        w.apply(aurora_net::NetEvent::ObjectUpdates {
            handle,
            objects: vec![update],
        });
    }

    fn take_off(w: &mut World, local: u32) {
        let handle = w.main_region.expect("region");
        w.kill_objects(handle, &[local]);
    }

    /// A "Me" outfit under My Outfits holding a link to the hat.
    fn me_outfit(w: &mut World, state: FetchState) -> Uuid {
        named_me_outfit(w, state, "Me", 3)
    }

    fn named_me_outfit(w: &mut World, state: FetchState, name: &str, at: u128) -> Uuid {
        let (root, my) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let (me, link) = (Uuid::from_u128(at), Uuid::from_u128(at + 1));
        w.inventory.root = root;
        for (id, parent, name, kind) in [
            (root, Uuid::nil(), "My Inventory", 8),
            (my, root, "My Outfits", appearance::FT_MY_OUTFITS),
            (me, my, name, appearance::FT_OUTFIT),
        ] {
            w.inventory.folders.insert(
                id,
                Folder {
                    info: InvFolder {
                        id,
                        parent,
                        name: name.into(),
                        type_default: kind,
                        ..Default::default()
                    },
                    children: Vec::new(),
                    items: Vec::new(),
                    state: if id == me { state } else { FetchState::Fetched },
                    library: false,
                },
            );
        }
        w.inventory.items.insert(
            link,
            InvItem {
                id: link,
                parent: me,
                name: "hat".into(),
                desc: String::new(),
                asset_type: 24,
                inv_type: 6,
                asset_id: Uuid::from_u128(HAT_ITEM),
                flags: 0,
                favorite: false,
                favorite_known: false,
                creator: Uuid::nil(),
                created_at: 0,
                owner: Uuid::nil(),
                group_mask: 0,
                everyone_mask: 0,
                next_owner_mask: 0,
                thumbnail: Uuid::nil(),
                thumbnail_known: false,
                base_mask: 0x7fff_ffff,
                owner_mask: 0x7fff_ffff,
                last_owner: Uuid::nil(),
                group_id: Uuid::nil(),
                group_owned: false,
                sale_type: 0,
                sale_price: 0,
            },
        );
        w.inventory.folders.get_mut(&me).expect("me").items.push(link);
        me
    }

    /// The items a stand-in wears, from its outfit.
    fn items(w: &World, number: u32) -> Vec<Uuid> {
        let index = w.standins.position_of(number).expect("listed");
        let worn = w.standins.list[index].outfit.as_ref().expect("dressed");
        let mut items = worn.parts.worn_items();
        items.sort();
        items
    }

    /// Us wearing the "Me" hat, and a stand-in made then.
    fn made_as_me() -> (World, u32, Uuid) {
        let mut w = crate::world::standins::tests::world();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, crate::world::standins::tests::HAT, HAT_ITEM);
        let me = me_outfit(&mut w, FetchState::Fetched);
        let n = w.new_standin(false).expect("made");
        (w, n, me)
    }

    #[test]
    fn it_keeps_its_me_attachments_and_puts_on_the_rest_of_ours() {
        let (mut w, n, me) = made_as_me();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, SCARF, SCARF_ITEM);
        assert_eq!(w.standin_me_outfit(n).map(|(id, _)| id), Ok(me), "the one noted");
        w.dress_standin_in_worn(n).expect("dressed");
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM), Uuid::from_u128(SCARF_ITEM)]);
        // twice over wears each thing once
        w.dress_standin_in_worn(n).expect("dressed again");
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM), Uuid::from_u128(SCARF_ITEM)]);
    }

    #[test]
    fn what_is_not_of_the_me_outfit_comes_off() {
        let (mut w, n, _) = made_as_me();
        wear(&mut w, SCARF, SCARF_ITEM);
        w.dress_standin_in_worn(n).expect("dressed");
        take_off(&mut w, SCARF);
        w.dress_standin_in_worn(n).expect("dressed");
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
    }

    #[test]
    fn without_a_me_outfit_worn_or_noted_nothing_changes() {
        let mut w = crate::world::standins::tests::world();
        let n = w.new_standin(false).expect("made");
        let before = items(&w, n);
        assert_eq!(w.dress_standin_in_worn(n), Err(Refusal::NoMeOutfit));
        me_outfit(&mut w, FetchState::Fetched);
        assert_eq!(w.dress_standin_in_worn(n), Err(Refusal::NoMeOutfit), "not worn");
        assert_eq!(items(&w, n), before);
    }

    #[test]
    fn two_me_outfits_that_fit_leave_it_to_the_noted_one() {
        let (mut w, n, me) = made_as_me();
        named_me_outfit(&mut w, FetchState::Fetched, "me - again", 13);
        assert_eq!(w.standin_me_outfit(n).map(|(id, _)| id), Ok(me));
    }

    #[test]
    fn one_that_failed_to_be_read_does_not_stand_in_the_way() {
        let (mut w, n, me) = made_as_me();
        let other = named_me_outfit(&mut w, FetchState::Failed, "me - other", 13);
        assert_eq!(w.standin_me_outfit(n).map(|(id, _)| id), Ok(me));
        w.inventory.folders.get_mut(&me).expect("me").state = FetchState::Failed;
        assert_eq!(w.standin_me_outfit(n), Err(Refusal::MeFailed));
        w.inventory.folders.get_mut(&other).expect("other").state = FetchState::Fetching;
        assert_eq!(w.standin_me_outfit(n), Err(Refusal::MeReading));
    }

    #[test]
    fn a_failed_one_asked_again_does_not_hold_up_the_others() {
        let (mut w, n, me) = made_as_me();
        let other = named_me_outfit(&mut w, FetchState::Failed, "me - other", 13);
        w.fetch_me_outfits();
        w.inventory.folders.get_mut(&other).expect("other").state = FetchState::Fetching;
        assert_eq!(w.standin_me_outfit(n).map(|(id, _)| id), Ok(me));
    }

    #[test]
    fn one_with_no_note_keeps_the_me_outfit_it_wears() {
        let (mut w, n, me) = made_as_me();
        let index = w.standins.position_of(n).expect("listed");
        w.standins.list[index].me = None;
        take_off(&mut w, crate::world::standins::tests::HAT);
        assert_eq!(w.standin_me_outfit(n).map(|(id, _)| id), Ok(me));
    }

    #[test]
    fn made_like_us_without_a_me_outfit_loses_the_note() {
        let (mut w, n, _) = made_as_me();
        take_off(&mut w, crate::world::standins::tests::HAT);
        w.dress_standin_as_me(n).expect("made like us");
        assert_eq!(w.dress_standin_in_worn(n), Err(Refusal::NoMeOutfit));
    }

    #[test]
    fn made_like_us_keeps_the_note_when_we_cannot_tell() {
        let (mut w, n, me) = made_as_me();
        named_me_outfit(&mut w, FetchState::Fetched, "me - again", 13);
        w.dress_standin_as_me(n).expect("made like us");
        assert_eq!(w.standin_me_outfit(n).map(|(id, _)| id), Ok(me), "two fit");
        w.inventory.folders.get_mut(&me).expect("me").state = FetchState::Unknown;
        take_off(&mut w, crate::world::standins::tests::HAT);
        w.dress_standin_as_me(n).expect("made like us");
        let index = w.standins.position_of(n).expect("listed");
        assert_eq!(w.standins.list[index].me, Some(me), "not read yet");
    }

    #[test]
    fn the_noted_one_asked_again_is_waited_for() {
        let (mut w, n, me) = made_as_me();
        named_me_outfit(&mut w, FetchState::Fetched, "me - other", 13);
        w.inventory.folders.get_mut(&me).expect("me").state = FetchState::Failed;
        w.fetch_me_outfits();
        w.inventory.folders.get_mut(&me).expect("me").state = FetchState::Fetching;
        assert_eq!(w.standin_me_outfit(n), Err(Refusal::MeReading));
    }

    #[test]
    fn a_noted_one_that_failed_leaves_it_to_the_one_the_stand_in_wears() {
        let (mut w, n, me) = made_as_me();
        let other = named_me_outfit(&mut w, FetchState::Fetched, "me - other", 13);
        take_off(&mut w, crate::world::standins::tests::HAT);
        w.inventory.folders.get_mut(&me).expect("me").state = FetchState::Failed;
        assert_eq!(w.standin_me_outfit(n).map(|(id, _)| id), Ok(other));
    }

    #[test]
    fn things_worn_from_no_item_are_not_taken_for_one() {
        let (mut w, n, _) = made_as_me();
        wear(&mut w, SCARF, 0);
        wear(&mut w, SCARF + 1, 0);
        w.dress_standin_in_worn(n).expect("dressed");
        assert_eq!(items(&w, n).len(), 3);
    }

    #[test]
    fn its_body_stays_its_own() {
        let (mut w, n, _) = made_as_me();
        let index = w.standins.position_of(n).expect("listed");
        let before = w.standins.list[index].outfit.clone().expect("dressed");
        wear(&mut w, SCARF, SCARF_ITEM);
        w.dress_standin_in_worn(n).expect("dressed");
        let after = w.standins.list[index].outfit.clone().expect("dressed");
        assert_eq!(
            (&after.params, after.half, after.hover),
            (&before.params, before.half, before.hover)
        );
        assert_eq!(after.generation, before.generation + 1);
        assert_ne!(after.id, before.id);
    }

    #[test]
    fn a_new_one_made_while_adopted_takes_the_adopted_ones_note() {
        let (mut w, n, me) = made_as_me();
        take_off(&mut w, crate::world::standins::tests::HAT);
        w.adopt_standin(n).expect("adopted");
        let new = w.new_standin(false).expect("made");
        let index = w.standins.position_of(new).expect("listed");
        assert_eq!(w.standins.list[index].me, Some(me));
    }

    #[test]
    fn the_note_is_kept_with_the_stand_in() {
        let (w, _, me) = made_as_me();
        let saved = w.saved_standins();
        assert_eq!(saved.standins[0].me, Some(me));
        let mut old = serde_json::to_value(&saved).expect("written");
        old["standins"][0].as_object_mut().expect("entry").remove("me");
        let old: store::Saved = serde_json::from_value(old).expect("read");
        assert_eq!(old.standins[0].me, None);
    }

    #[test]
    fn an_emptied_me_outfit_takes_nothing_off() {
        let (mut w, n, me) = made_as_me();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, SCARF, SCARF_ITEM);
        w.inventory.folders.get_mut(&me).expect("me").items.clear();
        assert_eq!(w.dress_standin_in_worn(n), Err(Refusal::MeEmpty));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
    }

    #[test]
    fn a_me_piece_on_neither_of_the_two_takes_nothing_off() {
        let (mut w, n, me) = made_as_me();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, SCARF, SCARF_ITEM);
        // the outfit got another head since: its link points elsewhere
        let link = w.inventory.folders.get(&me).expect("me").items[0];
        w.inventory.items.get_mut(&link).expect("link").asset_id = Uuid::from_u128(777);
        assert_eq!(w.dress_standin_in_worn(n), Err(Refusal::MePiece));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
    }

    #[test]
    fn dressing_a_stand_in_leaves_our_avatar_as_it_was() {
        let (mut w, n, _) = made_as_me();
        wear(&mut w, SCARF, SCARF_ITEM);
        let us = |w: &World| {
            let parts = w.capture_own_avatar(false).expect("us");
            let mut worn: Vec<Uuid> = w.outfit_attachment_items().into_iter().collect();
            worn.sort();
            (serde_json::to_value(&parts).expect("written"), worn, w.inventory.items.len())
        };
        let before = us(&w);
        w.dress_standin_in_worn(n).expect("dressed");
        assert_eq!(us(&w), before);
    }

    #[test]
    fn a_listed_piece_that_is_not_here_is_told() {
        let (mut w, n, _) = made_as_me();
        assert!(w.standin_dress_missing(n).is_empty());
        let (cof, link, target) = (Uuid::from_u128(40), Uuid::from_u128(41), Uuid::from_u128(42));
        let root = w.inventory.root;
        let mut listed = w.inventory.folders.get(&root).expect("root").clone();
        listed.info.id = cof;
        listed.info.parent = root;
        listed.info.type_default = outfit::FT_CURRENT_OUTFIT;
        listed.items = vec![link];
        w.inventory.folders.insert(cof, listed);
        let mut entry = w.inventory.items.values().next().expect("a link").clone();
        entry.id = link;
        entry.parent = cof;
        entry.asset_id = target;
        w.inventory.items.insert(link, entry);
        assert_eq!(w.standin_dress_missing(n), [target]);
    }

    #[test]
    fn a_me_outfit_not_read_yet_is_said_to_be_read_not_missing() {
        let (mut w, n, me) = made_as_me();
        w.inventory.folders.get_mut(&me).expect("me").state = FetchState::Unknown;
        assert_eq!(w.dress_standin_in_worn(n), Err(Refusal::MeReading));
    }
}
