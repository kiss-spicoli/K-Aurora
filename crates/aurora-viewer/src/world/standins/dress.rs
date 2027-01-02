//! "Dress like...": a stand-in keeps its body and its "Me" outfit's
//! attachments and puts on other things.

use std::collections::HashSet;

use aurora_net::NetCommand;

use super::pieces::{self, Layers, PieceStore, Row};
use super::*;
use crate::world::inventory::{FetchState, Folder};
use crate::world::{appearance, outfit, outfit_folders};

/// What a "Me" outfit's name begins with, until the user chooses a word.
pub const ME_WORD: &str = "me";

/// The demo's made-up pieces.
pub const DEMO_YELLOW: u128 = 0x57a9_f000;
pub const DEMO_BLUE: u128 = 0x57a9_f001;
pub const DEMO_RED: u128 = 0x57a9_f002;
/// The demo server's rez of the red hat: drawn, on the skull, so that a
/// picture shows who wears it. `None` for another item.
pub fn demo_rez(item: &aurora_net::AttachRequest) -> Option<Vec<aurora_net::objects::ObjectUpdate>> {
    (item.item_id == Uuid::from_u128(DEMO_RED)).then(|| {
        let mut item = item.clone();
        item.point = 2;
        vec![crate::demo::visible_attachment(&item, [0.9, 0.1, 0.1, 1.0])]
    })
}
/// A HUD of the "Me" outfit that we have off.
const DEMO_HUD: u128 = 0x57a9_f003;
/// A piece the "Me" outfit gets later, worn by neither.
const DEMO_OLD: u128 = 0x57a9_f004;
/// The cuff of the demo that locks itself.
pub const DEMO_CUFF: u128 = 0x57a9_e200;

/// How many outfits of the list are asked for at one look.
const ASK_OUTFITS: usize = 64;
/// From this many folders waiting to be read on,
/// `appearance::prepare_contents` asks for no more.
const ASK_QUEUE: usize = 16;

/// What the list of "Dress like..." has asked for.
#[derive(Default)]
pub struct Asking {
    /// Outfits that had failed to load, asked for once more.
    retried: HashSet<Uuid>,
    /// The row of the list the next look begins at. (A row, not a place among
    /// the unread ones: those get fewer between two looks.)
    next: usize,
}

/// What "What you wear now" asks before it dresses: the pieces that would be
/// gone from the stand-in without being asked for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DressQuestion {
    /// Listed in our outfit and not on us.
    pub unlisted: Vec<Uuid>,
    /// Of the "Me" outfit, on neither the stand-in nor us.
    pub me_missing: Vec<Uuid>,
    /// What the stand-in then loses that we do not wear.
    pub comes_off: Vec<Uuid>,
}

impl DressQuestion {
    /// The missing pieces: what an answer "Go on without them" accepts.
    pub fn pieces(&self) -> impl Iterator<Item = &Uuid> {
        self.unlisted.iter().chain(&self.me_missing)
    }
}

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

    /// An item known to be a HUD: worn by us on a HUD point, or last worn on
    /// one. A stand-in never wears it.
    fn is_hud_item(&self, item: Uuid) -> bool {
        self.is_hud_item_at(item, &self.outfit_attachment_points())
    }

    /// The same, with the points of what we wear read once for many items.
    fn is_hud_item_at(&self, item: Uuid, points: &std::collections::HashMap<Uuid, u8>) -> bool {
        let worn = points.get(&item).copied();
        let saved = self
            .inventory
            .items
            .get(&item)
            .filter(|i| i.asset_type == 6)
            .map(|i| (i.flags & 0xff) as u8);
        worn.or(saved).is_some_and(crate::scene::complexity::is_hud_point)
    }

    /// The attachments of an outfit a stand-in can wear.
    fn me_pieces(&self, outfit: Uuid) -> Vec<Uuid> {
        self.me_pieces_at(outfit, &self.outfit_attachment_points())
    }

    fn me_pieces_at(&self, outfit: Uuid, points: &std::collections::HashMap<Uuid, u8>) -> Vec<Uuid> {
        let mut pieces = outfit::cof_objects(&self.inventory, outfit);
        pieces.retain(|item| !self.is_hud_item_at(*item, points));
        pieces
    }

    /// The "Me" pieces dressing reckons with: those of `me_pieces` and those
    /// whose item is gone. One gone that the stand-in wears stays on it, like
    /// one in the Trash, and one it does not wear is named.
    fn me_pieces_to_dress(&self, outfit: Uuid) -> Vec<Uuid> {
        let (inv, points) = (&self.inventory, self.outfit_attachment_points());
        let mut pieces = Vec::new();
        for id in inv.folders.get(&outfit).map_or(&[][..], |f| &f.items) {
            if let Some(item) = inv.items.get(id).and_then(|link| outfit::linked_object(inv, link))
                && !self.is_hud_item_at(item, &points)
                && !pieces.contains(&item)
            {
                pieces.push(item);
            }
        }
        pieces
    }

    /// The "Me" outfits all of whose attachments are among `worn`: those
    /// worn with their HUDs, or else those worn but for HUDs.
    fn me_fits(&self, worn: &[Uuid]) -> Vec<Uuid> {
        let fits = |pieces: &dyn Fn(Uuid) -> Vec<Uuid>| {
            self.me_outfits()
                .filter(|f| {
                    let objects = pieces(f.info.id);
                    f.state == FetchState::Fetched && !objects.is_empty() && objects.iter().all(|item| worn.contains(item))
                })
                .map(|f| f.info.id)
                .collect::<Vec<_>>()
        };
        let strict = fits(&|id| outfit::cof_objects(&self.inventory, id));
        if strict.is_empty() {
            fits(&|id| self.me_pieces(id))
        } else {
            strict
        }
    }

    /// The one "Me" outfit that is worn in `worn`.
    fn only_me_outfit_in(&self, worn: &[Uuid]) -> Option<Uuid> {
        match self.me_fits(worn)[..] {
            [one] => Some(one),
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

    /// Demo only: a link in a made-up folder to a made-up item, which is
    /// made when it is not there. `kind` is 6 for an object (`flags`: where it
    /// is worn), 5 for clothing (`flags`: its layer).
    fn demo_link(&mut self, folder: Uuid, id: u128, name: &str, kind: i32, flags: u32) {
        let item = Uuid::from_u128(id);
        let (root, owner) = (self.inventory.root, self.agent_id);
        if !self.inventory.items.contains_key(&item) {
            let made = aurora_net::inventory::InvItem {
                id: item,
                parent: root,
                name: name.into(),
                asset_type: kind,
                inv_type: if kind == 6 { 6 } else { 18 },
                owner,
                flags,
                ..Default::default()
            };
            self.inventory.items.insert(item, made);
        }
        let Some(mut link) = self.inventory.items.get(&item).cloned() else {
            return;
        };
        (link.id, link.parent, link.asset_type, link.asset_id) = (Uuid::new_v4(), folder, 24, item);
        if let Some(f) = self.inventory.folders.get_mut(&folder) {
            f.items.push(link.id);
            self.inventory.items.insert(link.id, link);
        }
    }

    /// Demo only: a made-up folder, read already.
    fn demo_folder(&mut self, id: u128, parent: Uuid, name: &str, kind: i32) -> Uuid {
        let id = Uuid::from_u128(id);
        let folder = Folder {
            info: aurora_net::inventory::InvFolder {
                id,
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
        self.inventory.folders.insert(id, folder);
        id
    }

    /// Demo only: our "My Outfits", made when there is none.
    fn demo_my_outfits(&mut self) -> Uuid {
        let found = self
            .inventory
            .folders
            .values()
            .find(|f| f.info.type_default == appearance::FT_MY_OUTFITS && !f.library)
            .map(|f| f.info.id);
        found.unwrap_or_else(|| {
            let root = self.inventory.root;
            self.demo_folder(0x57a9_d000, root, "My Outfits", appearance::FT_MY_OUTFITS)
        })
    }

    /// Demo only: the Current Outfit folder lists what we wear now.
    fn demo_list_worn(&mut self) {
        let cof = Uuid::from_u128(0x57a9_d002);
        let worn = self.outfit_attachment_items();
        let mut links = Vec::new();
        for (n, target) in worn.into_iter().enumerate() {
            let Some(mut link) = self.inventory.items.get(&target).cloned() else {
                continue;
            };
            (link.id, link.parent, link.asset_type, link.asset_id) = (Uuid::from_u128(0x57a9_c000 + n as u128), cof, 24, target);
            links.push(link.id);
            self.inventory.items.insert(link.id, link);
        }
        let folder = Folder {
            info: aurora_net::inventory::InvFolder {
                id: cof,
                parent: self.inventory.root,
                name: "Current Outfit".into(),
                type_default: outfit::FT_CURRENT_OUTFIT,
                ..Default::default()
            },
            children: Vec::new(),
            items: links,
            state: FetchState::Fetched,
            library: false,
        };
        self.inventory.folders.insert(cof, folder);
    }

    /// Demo only: the blue piece comes off us and a red one goes on, and the
    /// "Me" outfit gets a piece neither of us wears.
    pub fn demo_change_worn(&mut self) {
        self.demo_take_off(DEMO_BLUE);
        self.demo_wear(DEMO_RED, "Demo red hat", 2, [0.9, 0.1, 0.1, 1.0]);
        self.demo_list_worn();
        self.demo_link(Uuid::from_u128(0x57a9_d001), DEMO_OLD, "Demo old head", 6, 2);
    }

    /// Demo only: an outfit "Me" under My Outfits, linking what we wear, and
    /// after it a blue piece that is not of it.
    pub fn demo_me_outfit(&mut self) {
        self.demo_wear(DEMO_YELLOW, "Demo yellow brooch", 1, [0.95, 0.8, 0.1, 1.0]);
        let worn = self.outfit_attachment_items();
        log::info!("demo standins: the Me outfit links {} worn items", worn.len());
        let my = self.demo_my_outfits();
        let me = self.demo_folder(0x57a9_d001, my, "Me", appearance::FT_OUTFIT);
        for target in worn {
            // (only what is in our inventory: it is linked, not made)
            if self.inventory.items.contains_key(&target) {
                self.demo_link(me, target.as_u128(), "", 6, 0);
            }
        }
        self.demo_link(me, DEMO_HUD, "Demo HUD", 6, 31);
        self.demo_wear(DEMO_BLUE, "Demo blue band", 5, [0.1, 0.3, 0.95, 1.0]);
        self.demo_list_worn();
    }

    /// Demo only: two painted layers in "Me", in an order, so that a run has
    /// an order of layers to put back.
    pub fn demo_me_layers(&mut self) {
        let me = Uuid::from_u128(0x57a9_d001);
        for (n, name) in ["Demo freckle layer", "Demo eyeliner layer"].into_iter().enumerate() {
            self.demo_link(me, 0x57a9_e100 + n as u128, name, 5, 14);
            let link = self.inventory.folders.get(&me).and_then(|f| f.items.last().copied());
            if let Some(link) = link.and_then(|id| self.inventory.items.get_mut(&id)) {
                link.desc = format!("@14{n:02}");
            }
        }
    }

    /// Demo only: "Demo autumn suit" gets a cuff, which the demo locks once it
    /// is on, and a link to a thing that is not in the inventory.
    pub fn demo_keep_faults(&mut self) {
        let suit = Uuid::from_u128(0x57a9_d102);
        self.demo_link(suit, DEMO_CUFF, "Demo locked cuff", 6, 3);
        let link = aurora_net::inventory::InvItem {
            id: Uuid::from_u128(0x57a9_e2fe),
            parent: suit,
            asset_id: Uuid::from_u128(0x57a9_e2ff),
            asset_type: 24,
            inv_type: 6,
            owner: self.agent_id,
            ..Default::default()
        };
        if let Some(f) = self.inventory.folders.get_mut(&suit) {
            f.items.push(link.id);
            self.inventory.items.insert(link.id, link);
        }
    }

    /// Demo only: what is on us, for the log: each attached object with its
    /// item's name and its point, and each layer and body part of the Current
    /// Outfit with its order.
    pub fn demo_worn_lines(&self) -> Vec<String> {
        let name = |id: &Uuid| self.inventory.items.get(id).map_or_else(|| id.to_string(), |i| i.name.clone());
        let mut lines = Vec::new();
        if let Some(own) = self.objects.index_of_uuid(&self.agent_id) {
            for o in self.objects.subtree(own).into_iter().filter_map(|i| self.objects.get(i)) {
                if let Some(item) = crate::world::objects::attachment_item_of(&o.name_values) {
                    lines.push(format!("attachment '{}' at point {}", name(&item), o.attachment_point()));
                }
            }
        }
        let cof = appearance::cof(&self.inventory).and_then(|c| self.inventory.folders.get(&c));
        for link in cof.into_iter().flat_map(|f| &f.items).filter_map(|id| self.inventory.items.get(id)) {
            let target = self.inventory.items.get(&link.asset_id);
            if let Some(it) = target.filter(|it| matches!(it.asset_type, 5 | 13)) {
                let (kind, order) = (it.flags & 0xff, &link.desc);
                lines.push(format!("wearable '{}' type {kind} order '{order}'", it.name));
            }
        }
        lines.sort();
        lines
    }

    /// Demo only: the object `item` is worn as.
    pub fn demo_attachment_object(&self, item: Uuid) -> Option<Uuid> {
        let own = self.objects.index_of_uuid(&self.agent_id)?;
        self.objects
            .subtree(own)
            .into_iter()
            .filter_map(|i| self.objects.get(i))
            .find(|o| crate::world::objects::attachment_item_of(&o.name_values) == Some(item))
            .map(|o| o.full_id)
    }

    /// Demo only: outfits of every kind the list of "Dress like..." shows,
    /// made up: the red piece and the blue one (worn or not), a painted
    /// layer, things never worn, nothing at all, one in a group, and a second
    /// "Me" outfit.
    pub fn demo_outfits(&mut self) {
        const TATTOO: u128 = 0x57a9_f010;
        const FAR: u128 = 0x57a9_f020;
        let my = self.demo_my_outfits();
        let group = self.demo_folder(0x57a9_d100, my, "Demo seaside", -1);
        let outfit = |w: &mut Self, n: u128, parent: Uuid, name: &str, pieces: &[(u128, &str, i32)]| {
            let folder = w.demo_folder(0x57a9_d101 + n, parent, name, appearance::FT_OUTFIT);
            for (id, piece, kind) in pieces {
                w.demo_link(folder, *id, piece, *kind, if *kind == 6 { 2 } else { 4 });
            }
        };
        let red = (DEMO_RED, "Demo red hat", 6);
        let ink = (TATTOO, "Demo ink sleeves", 5);
        outfit(self, 0, my, "Demo apple-red evening", &[red]);
        outfit(self, 1, my, "Demo autumn suit", &[red, ink]);
        outfit(self, 2, my, "Demo bare ink", &[ink]);
        outfit(
            self,
            3,
            my,
            "Demo cold harbour walk in the long winter",
            &[
                (FAR, "Demo extremely long woollen scarf with fringes (rigged, fitted)", 6),
                (FAR + 1, "Demo knee-high leather boots with silver buckles", 6),
                (FAR + 2, "Demo hooded travelling cloak in midnight green", 6),
            ],
        );
        outfit(self, 4, my, "Demo dawn in blue", &[(DEMO_BLUE, "Demo blue band", 6)]);
        outfit(self, 5, my, "Demo empty hanger", &[]);
        outfit(self, 6, group, "Demo straw hat day", &[(FAR + 3, "Demo straw hat", 6)]);
        outfit(self, 7, my, "Me winter", &[(FAR + 4, "Demo fur hat", 6)]);
    }

    /// Demo only: a piece comes off us, and the Current Outfit folder says so.
    pub fn demo_take_off(&mut self, item: u128) {
        let item = Uuid::from_u128(item);
        let found = self.objects.index_of_uuid(&self.agent_id).and_then(|own| {
            self.objects
                .subtree(own)
                .into_iter()
                .filter_map(|i| self.objects.get(i))
                .find(|o| crate::world::objects::attachment_item_of(&o.name_values) == Some(item))
                .map(|o| o.key.local_id)
        });
        if let (Some(local), Some(handle)) = (found, self.main_region) {
            self.kill_objects(handle, &[local]);
        }
        self.demo_list_worn();
    }

    /// The "Me" outfit to note on a stand-in made like us now, which had
    /// `old` noted. When we cannot tell (several fit, or `old` is not read),
    /// `old` stays.
    pub(super) fn me_note_made_like_us(&self, old: Option<Uuid>) -> Option<Uuid> {
        let worn: Vec<Uuid> = self.outfit_attachment_items().into_iter().collect();
        self.only_me_outfit_in(&worn).or_else(|| {
            old.filter(|id| {
                self.me_outfits().any(|f| {
                    let objects = self.me_pieces(f.info.id);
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
        let list = self
            .inventory
            .folders
            .values()
            .filter(|f| f.info.type_default == outfit::FT_CURRENT_OUTFIT && !f.library);
        let unread: Vec<Uuid> = self
            .me_outfits()
            .chain(list)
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
                if self.me_pieces(f.info.id).is_empty() {
                    return Err(Refusal::MeEmpty);
                }
                Ok((f.info.id, f.info.name.clone()))
            }
            None if self
                .me_outfits()
                .any(|f| f.state != FetchState::Fetched && (f.state == FetchState::Failed || failed.contains(&f.info.id))) =>
            {
                Err(Refusal::MeFailed)
            }
            None if self.me_fits(&outfit.parts.worn_items()).len() > 1
                || self.me_fits(&self.outfit_attachment_items().into_iter().collect::<Vec<_>>()).len() > 1 =>
            {
                Err(Refusal::MeTwoFit)
            }
            None => Err(Refusal::NoMeOutfit),
        }
    }

    /// The name of the "Me" outfit a refusal is about.
    pub fn standin_me_name(&self, number: u32) -> Option<String> {
        let standin = &self.standins.list[self.standins.position_of(number)?];
        let its = standin.outfit.as_ref().map(|o| o.parts.worn_items()).unwrap_or_default();
        let id = self.current_me_outfit(standin.me).or_else(|| self.only_me_outfit_in(&its))?;
        self.inventory.folders.get(&id).map(|f| f.info.name.clone())
    }

    /// What dressing the stand-in now has to ask about; all empty when
    /// nothing would be lost unasked. HUDs are left out.
    pub fn standin_dress_question(&self, number: u32) -> Result<DressQuestion, Refusal> {
        let (me, _) = self.standin_me_outfit(number)?;
        let listed = outfit::current_outfit_objects(&self.inventory).ok_or(Refusal::ListUnread)?;
        let its = self.standin_worn_items(number);
        let ours = self.outfit_attachment_items();
        let keep = self.me_pieces_to_dress(me);
        let me_missing: Vec<Uuid> = keep
            .iter()
            .copied()
            .filter(|item| !its.contains(item) && !ours.contains(item))
            .collect();
        let unlisted = listed
            .into_iter()
            .filter(|item| !self.is_hud_item(*item) && !ours.contains(item) && !me_missing.contains(item))
            .filter(|item| !(keep.contains(item) && its.contains(item)))
            .collect();
        let comes_off = if me_missing.is_empty() {
            Vec::new()
        } else {
            its.into_iter()
                .filter(|item| !item.is_nil() && !keep.contains(item) && !ours.contains(item))
                .collect()
        };
        Ok(DressQuestion {
            unlisted,
            me_missing,
            comes_off,
        })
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

    /// The name of a piece of the outfit `folder`: its item's, else that of
    /// the folder's link to it.
    pub fn standin_piece_name_in(&self, folder: Uuid, item: Uuid) -> Option<String> {
        self.standin_piece_name(item).or_else(|| {
            let inv = &self.inventory;
            inv.folders
                .get(&folder)?
                .items
                .iter()
                .filter_map(|id| inv.items.get(id))
                .find(|link| link.asset_type == 24 && link.asset_id == item)
                .map(|link| link.name.clone())
                .filter(|n| !n.is_empty())
        })
    }

    /// What a "Keep now" run calls a thing of the outfit `folder`: never
    /// nothing.
    pub fn standin_piece_label(&self, folder: Uuid, item: Uuid) -> String {
        self.standin_piece_name_in(folder, item)
            .unwrap_or_else(|| aurora_i18n::tr!("standin-keep-now-piece-gone").to_string())
    }

    /// Whether an item is in the inventory and not in the Trash: only then
    /// does a kept piece of it count.
    pub fn standin_has_item(&self, item: Uuid) -> bool {
        self.inventory.items.contains_key(&item) && !self.inventory.in_folder_type(item, FT_TRASH)
    }

    /// Why a row misses a piece.
    pub fn standin_lack(&self, item: Uuid) -> Lack {
        let inv = &self.inventory;
        if self.standin_has_item(item) {
            Lack::NotKept
        } else if inv.broken(&item) || inv.items.contains_key(&item) {
            // (here and not ours: in the Trash)
            Lack::Gone
        } else {
            Lack::Unread
        }
    }

    /// "Forget kept pieces": nothing is left that would not read.
    pub fn standin_pieces_forgotten(&mut self) {
        self.standins.unreadable.clear();
    }

    /// "What you wear now": it keeps its shape and its "Me" outfit's
    /// attachments, and puts on the rest of ours, with our skin. A missing
    /// piece not among `accepted` changes nothing and is returned to be asked.
    pub fn dress_standin_in_worn(&mut self, number: u32, accepted: &[Uuid]) -> Result<Option<DressQuestion>, Refusal> {
        let question = self.standin_dress_question(number)?;
        if question.pieces().any(|item| !accepted.contains(item)) {
            return Ok(Some(question));
        }
        let (me, _) = self.standin_me_outfit(number)?;
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        let old = self.standins.list[index].outfit.clone().ok_or(Refusal::OutfitLoading)?;
        let ours = self.capture_outfit(old.generation + 1).ok_or(Refusal::NotReady)?;
        let keep = self.me_pieces_to_dress(me).into_iter().collect();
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
        self.put_on(index, Arc::new(dressed)).map(|()| None)
    }
}

/// The inventory kind of the Trash, of a link to a wearable and of the
/// wearables: clothing, and a body part whose type 1 is the skin.
const FT_TRASH: i32 = 14;
const IT_WEARABLE: i32 = 18;
const AT_CLOTHING: i32 = 5;
const AT_BODYPART: i32 = 13;
const WT_SKIN: u32 = 1;

/// An outfit in the list of "Dress like...".
#[derive(Debug, Clone, PartialEq)]
pub struct OutfitRow {
    pub id: Uuid,
    pub name: String,
    /// The folder of My Outfits it is grouped in; empty at the top.
    pub group: String,
    pub row: Row,
}

impl OutfitRow {
    /// Whether every word typed is in its name or its folder's.
    pub fn matches(&self, find: &str) -> bool {
        let text = format!("{} {}", self.group, self.name).to_lowercase();
        find.split_whitespace().all(|word| text.contains(&word.to_lowercase()))
    }
}

/// The list of "Dress like..." being made: a few outfits a picture, so that
/// hundreds of them do not hold up the viewer.
pub struct RowsBuild {
    listing: pieces::Listing,
    /// The outfits still to look at.
    todo: Vec<Uuid>,
    rows: Vec<OutfitRow>,
    left_out: usize,
    /// Where what we wear is worn.
    points: std::collections::HashMap<Uuid, u8>,
    /// What stays on the stand-in and needs no copy.
    here: HashSet<Uuid>,
    /// Stored, but would not read.
    unreadable: HashSet<Uuid>,
    /// The pieces looked for, and those of them that are ready: the item is
    /// ours, and the piece is kept or stays on the stand-in. A piece is in
    /// many outfits.
    looked: HashSet<Uuid>,
    kept: HashSet<Uuid>,
}

/// Why a row misses a piece.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lack {
    /// Ours, and not kept.
    NotKept,
    /// In the Trash, or answered as not existing.
    Gone,
    /// Neither: it could not be read.
    Unread,
}

/// What an outfit has for a stand-in.
struct Contents {
    objects: Vec<Uuid>,
    layers: bool,
    read: bool,
}

impl World {
    fn all_outfits(&self) -> impl Iterator<Item = &Folder> {
        let inv = &self.inventory;
        inv.folders.values().filter(move |f| {
            !f.library
                && f.info.type_default == appearance::FT_OUTFIT
                && outfit_folders::container(inv, f.info.parent)
                && !inv.in_folder_type(f.info.id, FT_TRASH)
        })
    }

    /// The attachments of one of our outfits, HUDs left out; none while the
    /// outfit is not all read.
    pub fn standin_outfit_objects(&self, outfit: Uuid) -> Option<Vec<Uuid>> {
        let folder = self.inventory.folders.get(&outfit)?;
        let contents = self.outfit_contents(folder, &self.outfit_attachment_points());
        contents.read.then_some(contents.objects)
    }

    /// The shape and layers `outfit` puts on, the layers in the order they
    /// lie (a link's description, as the outfit editor writes it); none while
    /// that is not all known.
    pub fn standin_outfit_layers(&self, outfit: Uuid) -> Option<Layers> {
        const WEARABLES: [i32; 2] = [AT_CLOTHING, AT_BODYPART];
        let inv = &self.inventory;
        let folder = inv.folders.get(&outfit)?;
        if folder.state != FetchState::Fetched {
            return None;
        }
        let mut noted = Layers::default();
        let mut layers = Vec::new();
        for link in folder
            .items
            .iter()
            .filter_map(|id| inv.items.get(id))
            .filter(|it| it.parent == outfit)
        {
            let target = match link.asset_type {
                24 => link.asset_id,
                t if WEARABLES.contains(&t) => link.id,
                _ => continue,
            };
            match inv.items.get(&target) {
                Some(item) if WEARABLES.contains(&item.asset_type) => {
                    let kind = item.flags & 0xff;
                    if item.asset_type == AT_BODYPART && kind == 0 {
                        noted.shape = Some(target);
                    } else {
                        layers.push((kind, link.desc.as_str(), target));
                    }
                }
                Some(_) => {}
                None if link.inv_type == IT_WEARABLE && !target.is_nil() && self.original_coming(target) => return None,
                None => {}
            }
        }
        layers.sort_unstable();
        layers.dedup_by_key(|(_, _, item)| *item);
        noted.layers = layers.into_iter().map(|(_, _, item)| item).collect();
        Some(noted)
    }

    fn outfit_contents(&self, folder: &Folder, points: &std::collections::HashMap<Uuid, u8>) -> Contents {
        let inv = &self.inventory;
        let mut contents = Contents {
            objects: Vec::new(),
            layers: false,
            read: folder.state == FetchState::Fetched,
        };
        let mut seen = HashSet::new();
        // (not `appearance::folder_links`: it copies every name, too much for
        // hundreds of outfits at once)
        for link in folder
            .items
            .iter()
            .filter_map(|id| inv.items.get(id))
            .filter(|it| it.parent == folder.info.id)
        {
            // (one whose item is gone or in the Trash belongs to the outfit
            // all the same: the outfit lacks it)
            if let Some(object) = outfit::linked_object(inv, link)
                && !self.is_hud_item_at(object, points)
                && seen.insert(object)
            {
                contents.objects.push(object);
            }
            let (target, to_folder) = match link.asset_type {
                24 => (link.asset_id, false),
                25 => (link.asset_id, true),
                5 | 6 | 13 | 21 => (link.id, false),
                _ => continue,
            };
            match inv.items.get(&target) {
                Some(item) => {
                    contents.layers |= item.asset_type == AT_CLOTHING || item.asset_type == AT_BODYPART && item.flags & 0xff == WT_SKIN;
                }
                // (which layer it is, is not known before it has come)
                None => {
                    contents.read &= target.is_nil() || link.inv_type != IT_WEARABLE || to_folder || !self.original_coming(target);
                    // (given up: what it is stays unknown, and may be a layer)
                    contents.layers |= link.inv_type == IT_WEARABLE && !to_folder && inv.read_exhausted(&target);
                }
            }
        }
        contents
    }

    /// The original of a link that may still come: neither here, nor gone,
    /// nor given up.
    fn original_coming(&self, item: Uuid) -> bool {
        let inv = &self.inventory;
        !inv.items.contains_key(&item) && !inv.broken(&item) && !inv.read_exhausted(&item)
    }

    /// The "Me" pieces a stand-in wears: they stay on it, so dressing it
    /// needs no copy of them.
    fn me_pieces_on(&self, number: u32) -> HashSet<Uuid> {
        let Ok((me, _)) = self.standin_me_outfit(number) else {
            return HashSet::new();
        };
        let worn = self
            .standins
            .position_of(number)
            .and_then(|i| self.standins.list[i].outfit.as_ref());
        let Some(its) = worn.map(|outfit| outfit.parts.worn_items()) else {
            return HashSet::new();
        };
        self.me_pieces(me).into_iter().filter(|item| its.contains(item)).collect()
    }

    /// Begin the list of "Dress like..." for a stand-in.
    pub fn standin_rows_start(&mut self, store: &PieceStore, number: u32) -> RowsBuild {
        // (one that would not read may have been kept anew)
        self.standins.unreadable.retain(|item| store.read(*item).is_none());
        let here = self.me_pieces_on(number);
        let mut left_out = 0;
        let todo = self
            .all_outfits()
            .filter(|f| {
                let me = is_me_name(&f.info.name, &self.standins.me_word);
                left_out += usize::from(me);
                !me
            })
            .map(|f| f.info.id)
            .collect();
        RowsBuild {
            listing: store.listing(),
            todo,
            rows: Vec::new(),
            left_out,
            points: self.outfit_attachment_points(),
            here,
            unreadable: self.standins.unreadable.clone(),
            looked: HashSet::new(),
            kept: HashSet::new(),
        }
    }

    /// Go on with the list for about `time`. Once all are done: the outfits by
    /// name, each with what it lacks, and how many "Me" outfits are left out.
    pub fn standin_rows_step(
        &self,
        store: &PieceStore,
        build: &mut RowsBuild,
        time: std::time::Duration,
    ) -> Option<(Vec<OutfitRow>, usize)> {
        let inv = &self.inventory;
        let began = std::time::Instant::now();
        while let Some(id) = build.todo.pop() {
            // (one that has gone meanwhile is left out)
            let Some(f) = inv.folders.get(&id) else {
                continue;
            };
            let c = self.outfit_contents(f, &build.points);
            for item in &c.objects {
                if build.looked.insert(*item)
                    && self.standin_has_item(*item)
                    && (build.here.contains(item) || !build.unreadable.contains(item) && store.listed(&build.listing, *item))
                {
                    build.kept.insert(*item);
                }
            }
            // (one not come yet may be a HUD, or may not exist)
            let read = c.read && c.objects.iter().all(|item| !self.original_coming(*item));
            build.rows.push(OutfitRow {
                id,
                name: f.info.name.clone(),
                group: inv
                    .folders
                    .get(&f.info.parent)
                    .filter(|p| p.info.type_default != appearance::FT_MY_OUTFITS)
                    .map(|p| p.info.name.clone())
                    .unwrap_or_default(),
                row: pieces::row(&c.objects, c.layers, read, &build.kept),
            });
            if began.elapsed() >= time && !build.todo.is_empty() {
                return None;
            }
        }
        build.rows.sort_by_cached_key(|r| (r.name.to_lowercase(), r.id));
        Some((std::mem::take(&mut build.rows), build.left_out))
    }

    /// The whole list at once.
    #[cfg(test)]
    fn standin_outfit_rows(&mut self, store: &PieceStore, number: u32) -> (Vec<OutfitRow>, usize) {
        let mut build = self.standin_rows_start(store, number);
        loop {
            if let Some(done) = self.standin_rows_step(store, &mut build, std::time::Duration::MAX) {
                return done;
            }
        }
    }

    fn folder_failed(&self, id: Uuid) -> bool {
        self.inventory.folders.get(&id).is_some_and(|f| f.state == FetchState::Failed)
    }

    /// Ask for what the unread outfits of the list lack, some at a time and
    /// on from where the last look ended. A folder whose fetch has failed is
    /// asked for once more.
    pub fn fetch_outfits(&mut self, rows: &[OutfitRow], asking: &mut Asking) -> Vec<NetCommand> {
        let unread: Vec<(usize, Uuid)> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.row == Row::Unread)
            .map(|(at, r)| (at, r.id))
            .filter(|(_, id)| !(asking.retried.contains(id) && self.folder_failed(*id)))
            .collect();
        let mut from = unread.partition_point(|(at, _)| *at < asking.next);
        if from == unread.len() {
            from = 0;
        }
        let agent = self.agent_id;
        let mut commands = Vec::new();
        for &(at, id) in unread[from..].iter().take(ASK_OUTFITS) {
            let state = self.inventory.folders.get(&id).map(|f| f.state);
            // (its folder would not be read now: the next look begins here)
            if state != Some(FetchState::Fetched) && self.inventory.queue.len() >= ASK_QUEUE {
                break;
            }
            asking.next = at + 1;
            commands.extend(appearance::prepare_contents(&mut self.inventory, agent, id));
            if state == Some(FetchState::Failed) && !self.folder_failed(id) {
                asking.retried.insert(id);
            }
        }
        commands
    }

    /// "Dress like" an outfit we need not wear: it keeps its shape, its skin
    /// and its "Me" outfit's attachments, everything else comes off, and the
    /// outfit's kept pieces go on. A missing "Me" piece not among `accepted`
    /// changes nothing and is returned to be asked.
    pub fn dress_standin_in(
        &mut self,
        number: u32,
        picked: Uuid,
        accepted: &[Uuid],
        store: &PieceStore,
    ) -> Result<Option<DressQuestion>, Refusal> {
        let (me, _) = self.standin_me_outfit(number)?;
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        let old = self.standins.list[index].outfit.clone().ok_or(Refusal::OutfitLoading)?;
        let folder = self.all_outfits().find(|f| f.info.id == picked).ok_or(Refusal::OutfitUnread)?;
        let contents = self.outfit_contents(folder, &self.outfit_attachment_points());
        if !contents.read || contents.objects.iter().any(|item| self.original_coming(*item)) {
            return Err(Refusal::OutfitUnread);
        }
        if contents.objects.is_empty() {
            return Err(Refusal::NotKept);
        }
        let its = old.parts.worn_items();
        let keep = self.me_pieces_to_dress(me);
        let mut add = Vec::new();
        let (mut lacking, mut unreadable) = (false, Vec::new());
        for item in &contents.objects {
            if !self.standin_has_item(*item) {
                lacking = true;
            } else if !(keep.contains(item) && its.contains(item)) {
                match store.read(*item) {
                    Some(piece) => add.push(piece),
                    None => unreadable.push(*item),
                }
            }
        }
        // (an outfit goes on whole or not at all)
        if lacking || !unreadable.is_empty() {
            self.standins.unreadable.extend(unreadable);
            return Err(Refusal::NotKept);
        }
        let mut me_missing = Vec::new();
        for item in keep.iter().filter(|item| !its.contains(item) && !contents.objects.contains(item)) {
            let ours = self.standin_has_item(*item);
            match ours.then(|| store.read(*item)).flatten() {
                Some(piece) => add.push(piece),
                None => {
                    if ours {
                        self.standins.unreadable.insert(*item);
                    }
                    me_missing.push(*item);
                }
            }
        }
        if me_missing.iter().any(|item| !accepted.contains(item)) {
            let comes_off = its
                .into_iter()
                .filter(|item| !item.is_nil() && !keep.contains(item) && !contents.objects.contains(item))
                .collect();
            return Ok(Some(DressQuestion {
                unlisted: Vec::new(),
                me_missing,
                comes_off,
            }));
        }
        // (the "Me" things it has stay as they are)
        let keep = keep.into_iter().collect();
        let parts = old.parts.dressed_with(&keep, &old.parts.of_pieces(&add));
        if !parts.is_sound() {
            return Err(Refusal::TooMuch);
        }
        let dressed = Outfit {
            id: Uuid::new_v4(),
            parts,
            params: old.params.clone(),
            hover: old.hover,
            half: old.half,
            bakes: old.bakes.clone(),
            generation: old.generation + 1,
        };
        self.standins.list[index].me = Some(me);
        self.put_on(index, Arc::new(dressed)).map(|()| None)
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
    const COF: u128 = 40;
    const HUD_ITEM: u128 = 600;
    const NEW_HEAD: u128 = 601;

    /// Add to `folder` a link to an object item last worn on `point`.
    fn link_piece(w: &mut World, folder: Uuid, item: u128, point: u32) {
        let mut link = w.inventory.items[&w.inventory.folders[&folder].items[0]].clone();
        link.id = Uuid::from_u128(item + 1000);
        link.parent = folder;
        link.asset_id = Uuid::from_u128(item);
        let mut target = link.clone();
        target.id = link.asset_id;
        target.asset_type = 6;
        target.asset_id = Uuid::nil();
        target.flags = point;
        w.inventory.folders.get_mut(&folder).expect("folder").items.push(link.id);
        w.inventory.items.insert(link.id, link);
        w.inventory.items.insert(target.id, target);
    }

    #[test]
    fn a_hud_of_the_me_outfit_that_is_off_does_not_count() {
        // off when the stand-in was made, so that nothing was noted on it
        let mut w = crate::world::standins::tests::world();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, crate::world::standins::tests::HAT, HAT_ITEM);
        let me = me_outfit(&mut w, FetchState::Fetched);
        link_piece(&mut w, me, HUD_ITEM, 31);
        let n = w.new_standin(false).expect("made");
        wear(&mut w, SCARF, SCARF_ITEM);
        assert_eq!(w.dress_standin_in_worn(n, &[]), Ok(None));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM), Uuid::from_u128(SCARF_ITEM)]);
    }

    #[test]
    fn a_hud_added_to_the_me_outfit_later_does_not_count() {
        let (mut w, n, me) = made_as_me();
        link_piece(&mut w, me, HUD_ITEM, 38);
        wear(&mut w, SCARF, SCARF_ITEM);
        assert_eq!(w.dress_standin_in_worn(n, &[]), Ok(None));
        assert_eq!(items(&w, n).len(), 2);
    }

    #[test]
    fn an_old_head_on_the_stand_in_is_asked_about_not_refused() {
        let (mut w, n, me) = made_as_me();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, SCARF, SCARF_ITEM);
        link_piece(&mut w, me, NEW_HEAD, 2);
        // the new head stands in the outfit where the old one did
        w.inventory.folders.get_mut(&me).expect("me").items.remove(0);
        let asked = DressQuestion {
            unlisted: Vec::new(),
            me_missing: vec![Uuid::from_u128(NEW_HEAD)],
            comes_off: vec![Uuid::from_u128(HAT_ITEM)],
        };
        assert_eq!(w.dress_standin_in_worn(n, &[]), Ok(Some(asked)));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)], "nothing changed before the answer");
        assert_eq!(w.dress_standin_in_worn(n, &[Uuid::from_u128(NEW_HEAD)]), Ok(None));
        assert_eq!(items(&w, n), [Uuid::from_u128(SCARF_ITEM)]);
    }

    #[test]
    fn an_unread_current_outfit_changes_nothing() {
        let (mut w, n, _) = made_as_me();
        wear(&mut w, SCARF, SCARF_ITEM);
        w.inventory.folders.get_mut(&Uuid::from_u128(COF)).expect("cof").state = FetchState::Unknown;
        assert_eq!(w.dress_standin_in_worn(n, &[]), Err(Refusal::ListUnread));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
    }

    fn wardrobe() -> (std::path::PathBuf, PieceStore) {
        let account = std::env::temp_dir().join(format!("standin-wardrobe-{}", Uuid::new_v4()));
        let key = aurora_assets::sealed::Key::from_bytes([1; 32]);
        let store = PieceStore::new(pieces::folder(&account, "agni"), key, true);
        pieces::set_on(&account, true).expect("switched on");
        (account, store)
    }

    #[test]
    fn an_outfits_layers_are_in_the_order_they_lie_and_the_shape_apart() {
        let mut w = crate::world::standins::tests::world();
        let me = me_outfit(&mut w, FetchState::Fetched);
        // (shirt over shirt by the description, whatever the order in the folder)
        for (item, asset_type, kind, desc) in [(700, 5, 4, "@0401"), (701, 13, 0, ""), (702, 5, 4, "@0400"), (703, 13, 1, "")] {
            link_piece(&mut w, me, item, kind);
            w.inventory.items.get_mut(&Uuid::from_u128(item)).expect("item").asset_type = asset_type;
            let link = w.inventory.items.get_mut(&Uuid::from_u128(item + 1000)).expect("link");
            link.asset_type = 24;
            link.desc = desc.into();
        }
        let ids = |ids: &[u128]| ids.iter().copied().map(Uuid::from_u128).collect::<Vec<_>>();
        let noted = w.standin_outfit_layers(me).expect("read");
        assert_eq!(noted.shape, Some(Uuid::from_u128(701)));
        assert_eq!(noted.layers, ids(&[703, 702, 700]));
        w.inventory.folders.get_mut(&me).expect("me").state = FetchState::Unknown;
        assert_eq!(w.standin_outfit_layers(me), None);
    }

    fn keep_worn(w: &World, store: &PieceStore) {
        for piece in w.capture_own_avatar(false).expect("us").pieces() {
            store.keep(&piece).expect("kept");
        }
    }

    fn row_of(w: &mut World, number: u32, store: &PieceStore, id: Uuid) -> Row {
        let (rows, _) = w.standin_outfit_rows(store, number);
        rows.into_iter().find(|r| r.id == id).expect("listed").row
    }

    #[test]
    fn a_stand_in_is_dressed_in_a_kept_outfit_we_do_not_wear() {
        let (mut w, n, me) = made_as_me();
        let (account, store) = wardrobe();
        let gala = named_me_outfit(&mut w, FetchState::Fetched, "Gala night", 6);
        link_piece(&mut w, gala, SCARF_ITEM, 2);
        let plain = named_me_outfit(&mut w, FetchState::Fetched, "Plain", 8);
        // (the hat of the "Me" outfit is on the stand-in: not missed)
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Missing(vec![Uuid::from_u128(SCARF_ITEM)]));
        // a HUD is never kept and never missed, worn or not
        link_piece(&mut w, gala, HUD_ITEM, 31);
        wear(&mut w, SCARF, SCARF_ITEM);
        keep_worn(&w, &store);
        take_off(&mut w, SCARF);
        let (rows, left_out) = w.standin_outfit_rows(&store, n);
        assert_eq!(left_out, 1, "the Me outfit");
        assert!(rows.iter().all(|r| r.id != me));
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [gala, plain]);
        assert!(rows[0].matches("NIGHT gala") && !rows[1].matches("gala"));
        assert_eq!(rows[0].row, Row::Ready { layers: false });
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Ok(None));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM), Uuid::from_u128(SCARF_ITEM)]);
        assert_eq!(w.dress_standin_in(n, plain, &[], &store), Ok(None));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)], "what is not Me comes off");
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_missing_me_piece_comes_from_what_is_kept_or_is_asked_about() {
        let (mut w, n, me) = made_as_me();
        let (account, store) = wardrobe();
        let plain = named_me_outfit(&mut w, FetchState::Fetched, "Plain", 8);
        link_piece(&mut w, me, NEW_HEAD, 2);
        let asked = w.dress_standin_in(n, plain, &[], &store).expect("asks").expect("a question");
        assert_eq!(asked.me_missing, [Uuid::from_u128(NEW_HEAD)]);
        wear(&mut w, SCARF, NEW_HEAD);
        keep_worn(&w, &store);
        take_off(&mut w, SCARF);
        assert_eq!(w.dress_standin_in(n, plain, &[], &store), Ok(None));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM), Uuid::from_u128(NEW_HEAD)]);
        let _ = std::fs::remove_dir_all(account);
    }

    /// The thing of `item` no longer exists: the server has answered so.
    fn gone(w: &mut World, item: u128) {
        let id = Uuid::from_u128(item);
        w.inventory.items.remove(&id);
        w.inventory.items_missing(vec![id]);
    }

    /// Add to the outfit a head, its link named as the thing was.
    fn link_head(w: &mut World, outfit: Uuid) {
        link_piece(w, outfit, NEW_HEAD, 2);
        let link = Uuid::from_u128(NEW_HEAD + 1000);
        w.inventory.items.get_mut(&link).expect("link").name = "Demo head".into();
    }

    #[test]
    fn a_me_piece_gone_stays_on_the_stand_in_that_wears_it() {
        let mut w = crate::world::standins::tests::world();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, crate::world::standins::tests::HAT, HAT_ITEM);
        let me = me_outfit(&mut w, FetchState::Fetched);
        link_head(&mut w, me);
        // (an object of its own: the scarf worn below is another one)
        wear(&mut w, 9102, NEW_HEAD);
        let n = w.new_standin(false).expect("made");
        take_off(&mut w, 9102);
        gone(&mut w, NEW_HEAD);
        let (hat, head) = (Uuid::from_u128(HAT_ITEM), Uuid::from_u128(NEW_HEAD));
        assert_eq!(items(&w, n), [hat, head]);
        assert_eq!(w.standin_me_outfit(n).map(|(id, _)| id), Ok(me), "still the Me outfit");
        let (account, store) = wardrobe();
        let plain = named_me_outfit(&mut w, FetchState::Fetched, "Plain", 8);
        keep_worn(&w, &store);
        assert_eq!(w.dress_standin_in(n, plain, &[], &store), Ok(None));
        assert_eq!(items(&w, n), [hat, head], "dressed like an outfit");
        wear(&mut w, SCARF, SCARF_ITEM);
        assert_eq!(w.dress_standin_in_worn(n, &[]), Ok(None));
        assert_eq!(items(&w, n), [hat, Uuid::from_u128(SCARF_ITEM), head], "what you wear now");
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_me_piece_gone_that_the_stand_in_lacks_is_named() {
        let (mut w, n, me) = made_as_me();
        link_head(&mut w, me);
        gone(&mut w, NEW_HEAD);
        let head = Uuid::from_u128(NEW_HEAD);
        let asked = DressQuestion {
            unlisted: Vec::new(),
            me_missing: vec![head],
            comes_off: Vec::new(),
        };
        assert_eq!(w.dress_standin_in_worn(n, &[]), Ok(Some(asked.clone())), "what you wear now");
        let (account, store) = wardrobe();
        let plain = named_me_outfit(&mut w, FetchState::Fetched, "Plain", 8);
        keep_worn(&w, &store);
        assert_eq!(w.dress_standin_in(n, plain, &[], &store), Ok(Some(asked)), "dressed like an outfit");
        assert_eq!(w.standin_piece_name_in(me, head).as_deref(), Some("Demo head"));
        assert_eq!(w.dress_standin_in(n, plain, &[head], &store), Ok(None));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
        let _ = std::fs::remove_dir_all(account);
    }

    /// A stand-in takes no HUD in, so it holds one only when the thing was
    /// an ordinary attachment then and has been worn as a HUD since.
    #[test]
    fn what_you_wear_now_keeps_no_hud_of_the_me_outfit() {
        let mut w = crate::world::standins::tests::world();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, crate::world::standins::tests::HAT, HAT_ITEM);
        let me = me_outfit(&mut w, FetchState::Fetched);
        link_head(&mut w, me);
        wear(&mut w, 9102, NEW_HEAD);
        let n = w.new_standin(false).expect("made");
        take_off(&mut w, 9102);
        let (hat, head) = (Uuid::from_u128(HAT_ITEM), Uuid::from_u128(NEW_HEAD));
        assert_eq!(items(&w, n), [hat, head]);
        w.inventory.items.get_mut(&head).expect("item").flags = 31;
        assert_eq!(w.dress_standin_in_worn(n, &[]), Ok(None), "and it is not asked about");
        assert_eq!(items(&w, n), [hat]);
    }

    #[test]
    fn an_outfit_not_kept_unread_or_of_layers_changes_nothing() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        let gala = named_me_outfit(&mut w, FetchState::Fetched, "Gala", 6);
        link_piece(&mut w, gala, SCARF_ITEM, 2);
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Err(Refusal::NotKept));
        let unread = named_me_outfit(&mut w, FetchState::Unknown, "Unread", 8);
        assert_eq!(row_of(&mut w, n, &store, unread), Row::Unread);
        assert_eq!(w.dress_standin_in(n, unread, &[], &store), Err(Refusal::OutfitUnread));
        let layers = named_me_outfit(&mut w, FetchState::Fetched, "Ink", 10);
        let link = w.inventory.folders[&layers].items[0];
        let tattoo = Uuid::from_u128(900);
        w.inventory.items.get_mut(&link).expect("link").asset_id = tattoo;
        w.inventory.items.get_mut(&link).expect("link").inv_type = 18;
        assert_eq!(row_of(&mut w, n, &store, layers), Row::Unread, "the layer has not come");
        let entry = InvItem {
            id: tattoo,
            asset_type: 5,
            ..Default::default()
        };
        w.inventory.items.insert(tattoo, entry);
        assert_eq!(row_of(&mut w, n, &store, layers), Row::LayersOnly);
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_piece_not_yet_come_is_asked_for_before_it_is_missed() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        let gala = named_me_outfit(&mut w, FetchState::Fetched, "Gala", 6);
        link_piece(&mut w, gala, HUD_ITEM, 31);
        let hud = w.inventory.items.remove(&Uuid::from_u128(HUD_ITEM)).expect("entry");
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Unread, "it may be a HUD");
        let (rows, _) = w.standin_outfit_rows(&store, n);
        let asked = w.fetch_outfits(&rows, &mut Asking::default());
        assert!(matches!(&asked[..], [NetCommand::FetchItems { items, .. }] if items.contains(&hud.id)));
        w.inventory.items.insert(hud.id, hud);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Ready { layers: false }, "a HUD is not missed");
        // one that cannot be read is missed, not waited for without end
        link_piece(&mut w, gala, SCARF_ITEM, 2);
        let scarf = Uuid::from_u128(SCARF_ITEM);
        w.inventory.items.remove(&scarf);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Unread);
        for _ in 0..crate::world::inventory::ITEM_FETCH_ATTEMPTS {
            w.inventory.items_failed(&[scarf]);
        }
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Missing(vec![scarf]));
        // which is not to say that it is gone
        assert_eq!(w.standin_lack(scarf), Lack::Unread);
        assert_eq!(w.standin_lack(Uuid::from_u128(HAT_ITEM)), Lack::NotKept);
        w.inventory.items_missing(vec![Uuid::from_u128(5)]);
        assert_eq!(w.standin_lack(Uuid::from_u128(5)), Lack::Gone);
        trash(&mut w, HAT_ITEM);
        assert_eq!(w.standin_lack(Uuid::from_u128(HAT_ITEM)), Lack::Gone);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_me_piece_the_stand_in_wears_is_not_missed_by_an_outfit() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        // the hat of the "Me" outfit is in this one too, and nothing is kept
        let gala = named_me_outfit(&mut w, FetchState::Fetched, "Gala", 6);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Ready { layers: false });
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Ok(None));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn an_outfit_that_failed_to_load_is_not_asked_for_over_and_over() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        let gala = named_me_outfit(&mut w, FetchState::Failed, "Gala", 6);
        let (rows, _) = w.standin_outfit_rows(&store, n);
        w.inventory.queue.clear();
        let mut asking = Asking::default();
        let _ = w.fetch_outfits(&rows, &mut asking);
        assert!(w.inventory.queue.iter().any(|(id, _)| *id == gala), "asked for once more");
        w.inventory.queue.clear();
        w.inventory.folders.get_mut(&gala).expect("gala").state = FetchState::Failed;
        let _ = w.fetch_outfits(&rows, &mut asking);
        assert!(w.inventory.queue.is_empty());
        assert_eq!(w.inventory.folders[&gala].state, FetchState::Failed);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn more_failed_outfits_than_are_read_at_once_are_all_asked_for_again() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        for i in 0..20u128 {
            named_me_outfit(&mut w, FetchState::Failed, &format!("Gala {i:02}"), 100 + i * 2);
        }
        let (rows, _) = w.standin_outfit_rows(&store, n);
        w.inventory.queue.clear();
        let mut asking = Asking::default();
        let mut asked = HashSet::new();
        for _ in 0..3 {
            let _ = w.fetch_outfits(&rows, &mut asking);
            for (id, _) in std::mem::take(&mut w.inventory.queue) {
                assert!(asked.insert(id), "once only");
                w.inventory.folders.get_mut(&id).expect("folder").state = FetchState::Failed;
            }
        }
        assert_eq!(asked.len(), 20);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn outfits_read_between_two_looks_make_none_be_passed_over() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        for i in 0..200u128 {
            let outfit = named_me_outfit(&mut w, FetchState::Fetched, &format!("Gala {i:03}"), 1000 + i * 2);
            link_piece(&mut w, outfit, 10_000 + i, 2);
            w.inventory.items.remove(&Uuid::from_u128(10_000 + i));
        }
        let (mut rows, _) = w.standin_outfit_rows(&store, n);
        let mut asking = Asking::default();
        let mut look = |w: &mut World, rows: &[OutfitRow]| -> std::collections::BTreeSet<u128> {
            w.fetch_outfits(rows, &mut asking)
                .into_iter()
                .flat_map(|command| match command {
                    NetCommand::FetchItems { items, .. } => items,
                    _ => Vec::new(),
                })
                .map(|item| item.as_u128())
                // (the hat that every outfit links to is asked for too)
                .filter(|item| *item >= 10_000)
                .collect()
        };
        assert_eq!(look(&mut w, &rows), (10_000..10_064).collect());
        // those have come before the next look
        for row in &mut rows[..64] {
            row.row = Row::Ready { layers: false };
        }
        assert_eq!(look(&mut w, &rows), (10_064..10_128).collect());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_wearable_given_up_counts_as_a_layer_that_is_not_shown() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        let ink = named_me_outfit(&mut w, FetchState::Fetched, "Ink", 6);
        let link = w.inventory.folders[&ink].items[0];
        let tattoo = Uuid::from_u128(900);
        w.inventory.items.get_mut(&link).expect("link").asset_id = tattoo;
        w.inventory.items.get_mut(&link).expect("link").inv_type = 18;
        assert_eq!(row_of(&mut w, n, &store, ink), Row::Unread);
        for _ in 0..crate::world::inventory::ITEM_FETCH_ATTEMPTS {
            w.inventory.items_failed(&[tattoo]);
        }
        assert_eq!(row_of(&mut w, n, &store, ink), Row::LayersOnly);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_list_made_a_few_outfits_at_a_time_is_the_same_list() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        for (i, name) in ["Gala", "Plain", "Sunday", "me again"].into_iter().enumerate() {
            let outfit = named_me_outfit(&mut w, FetchState::Fetched, name, 6 + i as u128 * 2);
            link_piece(&mut w, outfit, SCARF_ITEM, 2);
        }
        wear(&mut w, SCARF, SCARF_ITEM);
        keep_worn(&w, &store);
        let whole = w.standin_outfit_rows(&store, n);
        assert_eq!((whole.0.len(), whole.1), (3, 2), "the two Me outfits are left out");
        let mut build = w.standin_rows_start(&store, n);
        let mut steps = 1;
        let slow = loop {
            match w.standin_rows_step(&store, &mut build, std::time::Duration::ZERO) {
                Some(done) => break done,
                None => steps += 1,
            }
        };
        assert_eq!(steps, 3, "one outfit a step when there is no time");
        assert_eq!(slow, whole);
        let _ = std::fs::remove_dir_all(account);
    }

    /// What the window does every two seconds, on a made-up wardrobe.
    #[test]
    #[ignore = "measures: cargo test ... -- --ignored --nocapture"]
    fn the_list_of_700_outfits_of_60_links_is_timed() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        for local in 0..38 {
            wear(&mut w, 20_000 + local, 700_000 + u128::from(local));
        }
        keep_worn(&w, &store);
        for i in 0..700u128 {
            let outfit = named_me_outfit(&mut w, FetchState::Fetched, &format!("Outfit {i}"), 10_000 + i * 10);
            for k in 0..59u128 {
                link_piece(&mut w, outfit, 1_000_000_000 + (i * 100 + k + 1) * 10_000, 2);
            }
        }
        // (as the window does it: a slice of each picture)
        let start = std::time::Instant::now();
        let mut build = w.standin_rows_start(&store, n);
        let mut longest = start.elapsed();
        let mut steps = 0;
        let rows = loop {
            let step = std::time::Instant::now();
            let done = w.standin_rows_step(&store, &mut build, std::time::Duration::from_millis(3));
            longest = longest.max(step.elapsed());
            steps += 1;
            if let Some((rows, _)) = done {
                break rows;
            }
        };
        let listed = start.elapsed();
        let _ = w.fetch_outfits(&rows, &mut Asking::default());
        eprintln!(
            "700 outfits: {listed:?} in {steps} pictures, the longest {longest:?}; then fetch {:?}",
            start.elapsed() - listed
        );
        assert_eq!(rows.len(), 700);
        let _ = std::fs::remove_dir_all(account);
    }

    /// A Trash folder, and the item moved into it.
    fn trash(w: &mut World, item: u128) {
        let id = Uuid::from_u128(77);
        let folder = Folder {
            info: InvFolder {
                id,
                parent: w.inventory.root,
                name: "Trash".into(),
                type_default: FT_TRASH,
                ..Default::default()
            },
            children: Vec::new(),
            items: Vec::new(),
            state: FetchState::Fetched,
            library: false,
        };
        w.inventory.folders.insert(id, folder);
        w.inventory.items.get_mut(&Uuid::from_u128(item)).expect("entry").parent = id;
    }

    /// Made as "Me", with the outfit "Gala" of the hat and a scarf, and both
    /// kept.
    fn made_with_a_kept_gala() -> (World, u32, Uuid, std::path::PathBuf, PieceStore) {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        let gala = named_me_outfit(&mut w, FetchState::Fetched, "Gala", 6);
        link_piece(&mut w, gala, SCARF_ITEM, 2);
        wear(&mut w, SCARF, SCARF_ITEM);
        keep_worn(&w, &store);
        take_off(&mut w, SCARF);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Ready { layers: false });
        (w, n, gala, account, store)
    }

    #[test]
    fn a_kept_piece_whose_item_is_in_the_trash_is_missed() {
        let (mut w, n, gala, account, store) = made_with_a_kept_gala();
        trash(&mut w, SCARF_ITEM);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Missing(vec![Uuid::from_u128(SCARF_ITEM)]));
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Err(Refusal::NotKept));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_kept_piece_whose_item_is_gone_is_missed() {
        let (mut w, n, gala, account, store) = made_with_a_kept_gala();
        let scarf = Uuid::from_u128(SCARF_ITEM);
        w.inventory.items.remove(&scarf);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Unread, "not known yet: it is asked for");
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Err(Refusal::OutfitUnread));
        w.inventory.items_missing(vec![scarf]);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Missing(vec![scarf]));
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Err(Refusal::NotKept));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_link_to_a_thing_gone_leaves_its_outfit_missing_it() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        let gala = named_me_outfit(&mut w, FetchState::Fetched, "Gala", 6);
        link_piece(&mut w, gala, SCARF_ITEM, 2);
        let scarf = Uuid::from_u128(SCARF_ITEM);
        w.inventory.items.remove(&scarf);
        w.inventory.items_missing(vec![scarf]);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Missing(vec![scarf]));
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Err(Refusal::NotKept));
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_link_to_a_thing_in_the_trash_leaves_its_outfit_missing_it() {
        let (mut w, n, _) = made_as_me();
        let (account, store) = wardrobe();
        let gala = named_me_outfit(&mut w, FetchState::Fetched, "Gala", 6);
        link_piece(&mut w, gala, SCARF_ITEM, 2);
        trash(&mut w, SCARF_ITEM);
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Missing(vec![Uuid::from_u128(SCARF_ITEM)]));
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_piece_that_cannot_be_read_is_missing_from_the_first_failed_reading() {
        let (mut w, n, gala, account, store) = made_with_a_kept_gala();
        let grid = pieces::folder(&account, "agni");
        for file in std::fs::read_dir(&grid).expect("kept").flatten() {
            std::fs::write(file.path(), b"damaged").expect("written");
        }
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Err(Refusal::NotKept));
        assert_eq!(row_of(&mut w, n, &store, gala), Row::Missing(vec![Uuid::from_u128(SCARF_ITEM)]));
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_piece_of_an_older_format_is_missing() {
        let (mut w, n, gala, account, store) = made_with_a_kept_gala();
        let grid = pieces::folder(&account, "agni");
        for file in std::fs::read_dir(&grid).expect("kept").flatten() {
            std::fs::rename(file.path(), file.path().with_extension("piece")).expect("renamed");
        }
        assert!(matches!(row_of(&mut w, n, &store, gala), Row::Missing(_)));
        let _ = std::fs::remove_dir_all(account);
    }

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
        let hat = Uuid::from_u128(HAT_ITEM);
        if !w.inventory.items.contains_key(&hat) {
            let entry = InvItem {
                id: hat,
                name: "hat".into(),
                asset_type: 6,
                ..Default::default()
            };
            w.inventory.items.insert(hat, entry);
        }
        let cof = Uuid::from_u128(COF);
        w.inventory.folders.entry(cof).or_insert_with(|| Folder {
            info: InvFolder {
                id: cof,
                parent: root,
                name: "Current Outfit".into(),
                type_default: outfit::FT_CURRENT_OUTFIT,
                ..Default::default()
            },
            children: Vec::new(),
            items: Vec::new(),
            state: FetchState::Fetched,
            library: false,
        });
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
        w.dress_standin_in_worn(n, &[]).expect("dressed");
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM), Uuid::from_u128(SCARF_ITEM)]);
        // twice over wears each thing once
        w.dress_standin_in_worn(n, &[]).expect("dressed again");
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM), Uuid::from_u128(SCARF_ITEM)]);
    }

    #[test]
    fn what_is_not_of_the_me_outfit_comes_off() {
        let (mut w, n, _) = made_as_me();
        wear(&mut w, SCARF, SCARF_ITEM);
        w.dress_standin_in_worn(n, &[]).expect("dressed");
        take_off(&mut w, SCARF);
        w.dress_standin_in_worn(n, &[]).expect("dressed");
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
    }

    #[test]
    fn without_a_me_outfit_worn_or_noted_nothing_changes() {
        let mut w = crate::world::standins::tests::world();
        let n = w.new_standin(false).expect("made");
        let before = items(&w, n);
        assert_eq!(w.dress_standin_in_worn(n, &[]), Err(Refusal::NoMeOutfit));
        me_outfit(&mut w, FetchState::Fetched);
        assert_eq!(w.dress_standin_in_worn(n, &[]), Err(Refusal::NoMeOutfit), "not worn");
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
        assert_eq!(w.dress_standin_in_worn(n, &[]), Err(Refusal::NoMeOutfit));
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
        w.dress_standin_in_worn(n, &[]).expect("dressed");
        assert_eq!(items(&w, n).len(), 3);
    }

    #[test]
    fn its_body_stays_its_own() {
        let (mut w, n, _) = made_as_me();
        let index = w.standins.position_of(n).expect("listed");
        let before = w.standins.list[index].outfit.clone().expect("dressed");
        wear(&mut w, SCARF, SCARF_ITEM);
        w.dress_standin_in_worn(n, &[]).expect("dressed");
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
        assert_eq!(w.dress_standin_in_worn(n, &[]), Err(Refusal::MeEmpty));
        assert_eq!(items(&w, n), [Uuid::from_u128(HAT_ITEM)]);
    }

    #[test]
    fn a_me_piece_on_neither_of_the_two_is_asked_about() {
        let (mut w, n, me) = made_as_me();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, SCARF, SCARF_ITEM);
        // the outfit got another head since: its link points elsewhere
        let link = w.inventory.folders.get(&me).expect("me").items[0];
        w.inventory.items.get_mut(&link).expect("link").asset_id = Uuid::from_u128(777);
        let asked = w.dress_standin_in_worn(n, &[]).expect("asked").expect("a question");
        assert_eq!(asked.me_missing, [Uuid::from_u128(777)]);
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
        w.dress_standin_in_worn(n, &[]).expect("dressed");
        assert_eq!(us(&w), before);
    }

    #[test]
    fn picking_a_kept_outfit_leaves_our_avatar_as_it_was() {
        let (mut w, n, gala, account, store) = made_with_a_kept_gala();
        let us = |w: &World| {
            let parts = w.capture_own_avatar(false).expect("us");
            let mut worn: Vec<Uuid> = w.outfit_attachment_items().into_iter().collect();
            worn.sort();
            (serde_json::to_value(&parts).expect("written"), worn, w.inventory.items.len())
        };
        let before = us(&w);
        assert_eq!(w.dress_standin_in(n, gala, &[], &store), Ok(None));
        assert!(items(&w, n).contains(&Uuid::from_u128(SCARF_ITEM)), "it was dressed");
        assert_eq!(us(&w), before);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_listed_piece_that_is_not_here_is_told() {
        let (mut w, n, _) = made_as_me();
        assert_eq!(w.standin_dress_question(n), Ok(DressQuestion::default()));
        let (cof, link, target) = (Uuid::from_u128(COF), Uuid::from_u128(41), Uuid::from_u128(42));
        w.inventory.folders.get_mut(&cof).expect("cof").items = vec![link];
        let mut entry = w.inventory.items.values().find(|i| i.asset_type == 24).expect("a link").clone();
        entry.id = link;
        entry.parent = cof;
        entry.asset_id = target;
        w.inventory.items.insert(link, entry);
        assert_eq!(w.standin_dress_question(n).expect("asked").unlisted, [target]);
    }

    #[test]
    fn a_me_outfit_not_read_yet_is_said_to_be_read_not_missing() {
        let (mut w, n, me) = made_as_me();
        w.inventory.folders.get_mut(&me).expect("me").state = FetchState::Unknown;
        assert_eq!(w.dress_standin_in_worn(n, &[]), Err(Refusal::MeReading));
    }

    /// Shape, skin, hair and eyes: the shape is the stand-in's own values,
    /// the rest is painted as on us. Both bodies differ here, so that the
    /// source of each is told apart.
    #[test]
    fn shape_skin_hair_and_eyes_come_from_where_they_did() {
        let (mut w, n, _) = made_as_me();
        let index = w.standins.position_of(n).expect("listed");
        let of = |w: &World| {
            let o = w.standins.list[index].outfit.clone().expect("dressed");
            let body = o.parts.clone();
            let body = serde_json::to_value(&body).expect("written")[0]["update"]["texture_entry"].clone();
            (o.params.clone(), o.bakes.clone(), body)
        };
        let before = of(&w);
        // we become another body: another shape, skin and bake
        let me = w.agent_id;
        let painted = Uuid::from_u128(0xB0D7);
        w.appearances.insert(me, crate::world::standins::tests::appearance(vec![9, 9]));
        w.local_bakes.insert(8, painted);
        let own = w.objects.index_of_uuid(&me).expect("us");
        let mut te = aurora_prim::te::TextureEntry::default();
        te.faces[0].texture = painted;
        w.objects.get_mut(own).expect("us").te = Some(Arc::new(te.clone()));
        wear(&mut w, SCARF, SCARF_ITEM);
        assert_eq!(w.dress_standin_in_worn(n, &[]), Ok(None));
        let after = of(&w);
        assert_eq!(after.0, before.0, "the shape stays the stand-in's");
        assert_eq!(after.1[8], Some(painted), "the bakes are ours now");
        assert_ne!(after.1, before.1);
        assert_eq!(after.2, serde_json::to_value(Some(te)).expect("written"), "and so is the skin");
    }

    #[test]
    fn two_me_outfits_that_fit_are_said_to_be_two() {
        let mut w = crate::world::standins::tests::world();
        take_off(&mut w, crate::world::standins::tests::HAT);
        wear(&mut w, crate::world::standins::tests::HAT, HAT_ITEM);
        me_outfit(&mut w, FetchState::Fetched);
        named_me_outfit(&mut w, FetchState::Fetched, "me - again", 13);
        let n = w.new_standin(false).expect("made");
        assert_eq!(w.standin_me_outfit(n), Err(Refusal::MeTwoFit));
    }

    #[test]
    fn a_me_outfit_of_huds_alone_keeps_nothing() {
        let (mut w, n, me) = made_as_me();
        link_piece(&mut w, me, HUD_ITEM, 31);
        w.inventory.folders.get_mut(&me).expect("me").items.remove(0);
        assert_eq!(w.dress_standin_in_worn(n, &[]), Err(Refusal::MeEmpty));
    }
}
