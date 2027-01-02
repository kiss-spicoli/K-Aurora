//! Local stand-ins: client-only copies of our avatar that the user can
//! "adopt", after which the movement keys and the camera act on the copy.
//! Aurora's own.
//!
//! A stand-in is made like a Fit lab mannequin (`mannequins.rs`): a copy in
//! `objects::PREVIEW_REGION` of our avatar and of what it wears at that
//! moment, with our shape and bakes. Nothing about it is sent to the region.
//!
//! Adopting swaps its movement state into `World::agent`, so that the input,
//! camera and interface drive it with their ordinary code. The logged-in
//! avatar's state is held aside, given back to the region's events while they
//! are applied ([`World::with_real_agent`]) and read by what draws our own
//! avatar ([`World::own_agent`]). The app holds the network while one is
//! adopted (`aurora_net::hold`).
//!
//! Each keeps its own place, heading and flight; they are kept on disk
//! (`store.rs`) and found again in their region. One adopted at most; up to
//! [`MAX_STANDINS`].

use std::sync::Arc;
use std::time::Instant;

use glam::{Quat, Vec3};
use uuid::Uuid;

use super::mirror::AvatarParts;
use super::objects::{ObjKey, PREVIEW_REGION};
use super::{PlayingAnimation, RegionHandle, World};
use crate::agent::{AgentState, MoveInput};
use crate::own_motion::{ANIM_FLY, ANIM_HOVER, ANIM_RUN, ANIM_STAND, ANIM_WALK};

pub mod backup;
pub mod dress;
pub mod held;
pub mod keep_now;
pub mod outfits;
pub mod pieces;
pub mod store;
use store::{Saved, SavedStandIn};

/// Seconds a follower waits after arriving before it is put on the floor.
const ARRIVAL_WAIT: f32 = 3.0;
/// Seconds after that in which a floor that loaded late can still lift it,
/// and how often it looks.
const RECHECK_FOR: f32 = 30.0;
const RECHECK_EVERY: f32 = 1.0;
/// How far below where it was brought a follower may be put down at once (m).
const ARRIVAL_DROP: f32 = 2.5;
/// Texture slots whose bake is kept (the avatar's face list is shorter).
const BAKE_SLOTS: usize = 64;

pub const MAX_STANDINS: usize = 40;
/// A duplicate is not put within this of another stand-in (m).
const CLEARANCE: f32 = 0.5;
/// Local ids: above the mirror's (0xFFF0_0000), the mannequins'
/// (0xFFF1_0000…) and the AO preview's (0xFFF3_0000).
const FIRST_LOCAL: u32 = 0xFFF4_0000;
pub(super) const LOCALS_EACH: u32 = 0x1000;
/// Half the default body height, as `AgentState`'s own simulation.
pub const STAND: f32 = 0.84;
/// A name is one word of at most this many characters.
const MAX_NAME: usize = 32;

/// What a stand-in wears, as it was taken: its own, whatever we put on after.
/// Its appearance is read from here, not from ours.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Outfit {
    /// Names its folder on disk; duplicates share it.
    id: Uuid,
    parts: AvatarParts,
    /// AvatarAppearance values (the shape).
    params: Vec<u8>,
    hover: f32,
    /// Half the height of its body: how far its root stands above the floor.
    half: f32,
    /// The bake of each texture slot.
    bakes: Vec<Option<Uuid>>,
    /// Moves when it is dressed again, for the scene to build it again.
    #[serde(skip)]
    generation: u64,
}

/// Something a stand-in's picture may be made of.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Animation(Uuid),
    /// A held pose, by its rights.
    Pose(held::Rights),
}

/// The animations the viewer plays on a stand-in by itself.
pub(crate) fn built_in(animation: Uuid) -> bool {
    animation == ANIM_STAND || animation == ANIM_HOVER || on_the_move(animation)
}

fn on_the_move(animation: Uuid) -> bool {
    [ANIM_WALK, ANIM_RUN, ANIM_FLY].contains(&animation)
}

#[derive(Debug)]
pub struct StandIn {
    pub number: u32,
    pub id: Uuid,
    slot: u32,
    /// Comes with us when we teleport, else waits where it is.
    pub follows_teleport: bool,
    /// Its movement state; stale while adopted (then `World::agent`).
    agent: AgentState,
    /// The region its place is in.
    region: RegionHandle,
    /// What it wears; taken from the avatar it was made from.
    outfit: Option<Arc<Outfit>>,
    /// Which of our "Me" outfits we wore when it was last made like us.
    me: Option<Uuid>,
    /// Its kept outfit, which would not open: still the one the file names,
    /// and what it has on meanwhile is not written.
    locked: Option<Uuid>,
    /// Just made or brought along: not yet put down on what is under it.
    unsettled: bool,
    /// Brought along to another region: seconds to wait, and for the land
    /// under it to arrive, before it is put down (the new region's land and
    /// objects are not there at once, and a height map reads 0 until they are).
    arrival_wait: Option<f32>,
    /// After a follower is put down: (seconds left, until the next look, the
    /// height it was brought to). A platform or other floor that loads late
    /// lifts it to that.
    recheck: Option<(f32, f32, f32)>,
    /// A hover height of its own, else the outfit's (m).
    hover: Option<f32>,
    /// The user's name for it.
    name: Option<String>,
    hidden: bool,
    drawn: bool,
    playing: Vec<PlayingAnimation>,
    /// The pose it holds in place of its animations.
    held: Option<Arc<held::HeldPose>>,
    /// An animation it was asked to play while it stands.
    acting: Option<Uuid>,
    /// What it has shown since it was made or restored. A joint that nothing
    /// moves afterwards stays where an animation left it, so none of this
    /// stops counting.
    shown_before: Vec<Source>,
    /// When it last stopped walking, running or flying.
    stopped: Option<Instant>,
    /// Where it was from us when we left, to arrive the same way.
    offset: Option<Vec3>,
    /// The camera view last had on it.
    view: Option<[f32; 3]>,
    /// The name of its region.
    sim: Option<String>,
}

#[derive(Debug, Default)]
pub struct StandIns {
    list: Vec<StandIn>,
    adopted: Option<u32>,
    /// The animation whose play was last only warned of.
    asked: Option<Uuid>,
    /// The logged-in avatar's movement state, while one is adopted.
    real: Option<AgentState>,
    /// Adopted when we left on a teleport: adopted again on arrival.
    resume: Option<u32>,
    last_number: u32,
    /// Those kept on disk have been brought in (or there is no file).
    loaded: bool,
    /// The word a "Me" outfit's name begins with; empty for the usual one.
    me_word: String,
    /// "Me" outfits that once failed to be read: asked again without the
    /// others waiting for them.
    me_failed: std::collections::HashSet<Uuid>,
    /// Kept pieces that would not read: missing until kept anew.
    unreadable: std::collections::HashSet<Uuid>,
    /// They are being read: none is made meanwhile, which could take the
    /// number of a kept one.
    loading: bool,
    /// We have been out of the world since the last report.
    in_transit: bool,
    /// The region last reported on.
    reported: Option<RegionHandle>,
    /// Followers brought along and not reported yet.
    came: Vec<u32>,
    arrival: Option<Arrival>,
    /// What we wear (how many prims, and a sum over which they are and what
    /// the Current Outfit lists), and for how long (s) that has not changed
    /// since we arrived.
    own_worn: ((usize, u128), f32),
}

/// What we wear counts as all here when it has not changed for this long (s).
const WORN_SETTLE: f32 = 3.0;
/// The same while something is still expected: the region has told nothing of
/// our appearance, or the Current Outfit folder lists an object not on us.
/// After this long what is there is taken as all there will be.
const WORN_SETTLE_UNTOLD: f32 = 30.0;
/// The most one frame adds to that time: a long stall is not a quiet spell.
const WORN_STEP: f32 = 0.5;

/// What an arrival in a region found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrival {
    /// Followers that came with us.
    pub came: Vec<u32>,
    /// Those that were here already.
    pub found: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Not arrived in the world, or our avatar is not drawn yet.
    NotReady,
    /// The kept ones are still being read.
    Loading,
    /// What we wear is still coming, so it cannot be copied yet.
    OutfitLoading,
    /// Its saved outfit cannot be opened, so it cannot be changed in part.
    OutfitShut,
    /// Our "Me" outfits are not all read yet.
    MeReading,
    /// A "Me" outfit could not be read, and no other serves.
    MeFailed,
    /// We wear no "Me" outfit whole, and none is noted on it.
    NoMeOutfit,
    /// The "Me" outfit has no attachments, so there is nothing to keep.
    MeEmpty,
    /// Several "Me" outfits fit and none is noted on it.
    MeTwoFit,
    /// Our Current Outfit folder is not read, so what is missing is not known.
    ListUnread,
    /// More than a stand-in can wear.
    TooMuch,
    /// The outfit picked is not all read yet.
    OutfitUnread,
    /// Not every piece of the outfit picked is kept: worn once, it is.
    NotKept,
    Full,
    NoSuchStandIn,
    /// It waits in another region, or is not drawn yet.
    NotHere,
    /// Not one word, too long, or a number.
    BadName,
    NameTaken,
}

impl StandIn {
    fn note_shown(&mut self, source: Source) {
        if !self.shown_before.contains(&source) {
            self.shown_before.push(source);
        }
    }

    fn name(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| aurora_i18n::tr!("standin-made", number = self.number).to_string())
    }
}

/// What [`World::update_standins`] changed that the app follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Released(u32),
    /// A follower we had adopted arrived with us.
    Resume(u32),
}

impl StandIns {
    fn position_of(&self, number: u32) -> Option<usize> {
        self.list.iter().position(|s| s.number == number)
    }

    fn by_id(&self, id: &Uuid) -> Option<&StandIn> {
        self.list.iter().find(|s| s.id == *id)
    }
}

impl World {
    pub fn is_standin(&self, id: &Uuid) -> bool {
        self.standins.by_id(id).is_some()
    }

    pub fn standin_id(&self, number: u32) -> Option<Uuid> {
        self.standins.position_of(number).map(|i| self.standins.list[i].id)
    }

    pub fn adopted_standin(&self) -> Option<u32> {
        self.standins.adopted
    }

    /// The avatar the camera and the controls are on.
    pub fn driven_id(&self) -> Uuid {
        self.standins
            .adopted
            .and_then(|n| self.standins.position_of(n))
            .map_or(self.agent_id, |i| self.standins.list[i].id)
    }

    /// The logged-in avatar's movement state, whoever is driven.
    pub fn own_agent(&self) -> &AgentState {
        self.standins.real.as_ref().unwrap_or(&self.agent)
    }

    /// Run `f` with the logged-in avatar's state in `self.agent`, for what is
    /// about it whoever is driven: the region's events and its own motion.
    pub(super) fn with_real_agent<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let Some(mut real) = self.standins.real.take() else {
            return f(self);
        };
        std::mem::swap(&mut self.agent, &mut real);
        let out = f(self);
        // (a logout inside `f` starts a new world: nothing to give back)
        if self.standins.adopted.is_some() {
            std::mem::swap(&mut self.agent, &mut real);
            self.standins.real = Some(real);
        }
        out
    }

    /// Where its state has it, drawn or not.
    pub fn standin_place(&self, number: u32) -> Option<Vec3> {
        let index = self.standins.position_of(number)?;
        Some(if self.standins.adopted == Some(number) {
            self.agent.position
        } else {
            self.standins.list[index].agent.position
        })
    }

    /// Whether it flies, and how far it is from our avatar when it is in our
    /// region.
    pub fn standin_state(&self, number: u32) -> Option<(bool, Option<f32>)> {
        let index = self.standins.position_of(number)?;
        let s = &self.standins.list[index];
        let state = if self.standins.adopted == Some(number) {
            &self.agent
        } else {
            &s.agent
        };
        let away = (Some(s.region) == self.main_region).then(|| state.position.distance(self.own_agent().position));
        Some((state.flying, away))
    }

    /// A hidden one can be adopted: it is shown for as long as it is.
    pub fn can_adopt(&self, number: u32) -> Result<(), Refusal> {
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        let s = &self.standins.list[index];
        let can_show = s.hidden && self.arrived() && Some(s.region) == self.main_region;
        if s.drawn || can_show { Ok(()) } else { Err(Refusal::NotHere) }
    }

    pub fn standin_number(&self, id: &Uuid) -> Option<u32> {
        self.standins.by_id(id).map(|s| s.number)
    }

    pub fn standin_follows(&self, number: u32) -> bool {
        self.standins
            .position_of(number)
            .is_some_and(|i| self.standins.list[i].follows_teleport)
    }

    pub fn standin_name(&self, number: u32) -> Option<String> {
        self.standins.position_of(number).map(|i| self.standins.list[i].name())
    }

    /// The stand-in of a number or of a name (any case).
    pub fn find_standin(&self, who: &str) -> Option<u32> {
        if let Ok(number) = who.parse::<u32>() {
            return self.standins.position_of(number).map(|_| number);
        }
        let who = who.to_lowercase();
        self.standins.list.iter().find(|s| s.name().to_lowercase() == who).map(|s| s.number)
    }

    pub fn rename_standin(&mut self, number: u32, name: &str) -> Result<(), Refusal> {
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        let good = !name.is_empty()
            && name.chars().count() <= MAX_NAME
            && !name.chars().any(|c| c.is_whitespace() || c.is_control())
            && name.parse::<u32>().is_err();
        if !good {
            return Err(Refusal::BadName);
        }
        if self.find_standin(name).is_some_and(|other| other != number) {
            return Err(Refusal::NameTaken);
        }
        self.standins.list[index].name = Some(name.to_owned());
        Ok(())
    }

    /// Hidden: not drawn, its place and name kept. An adopted one is released.
    pub fn set_standin_hidden(&mut self, number: u32, hidden: bool) -> Result<(), Refusal> {
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        if hidden && self.standins.adopted == Some(number) {
            self.release_standin();
        }
        self.standins.list[index].hidden = hidden;
        let s = &self.standins.list[index];
        if hidden {
            self.undraw_standin(index);
        } else if !s.drawn && Some(s.region) == self.main_region && self.arrived() {
            self.draw_standin(index);
        }
        Ok(())
    }

    pub fn standin_hidden(&self, number: u32) -> bool {
        self.standins.position_of(number).is_some_and(|i| self.standins.list[i].hidden)
    }

    /// (name, object id, flying) of each drawn stand-in, for its name tag.
    /// Name, id, flying and adopted of each drawn one.
    pub fn standin_tags(&self) -> Vec<(String, Uuid, bool, bool)> {
        let flying = |s: &StandIn| {
            if self.standins.adopted == Some(s.number) {
                self.agent.flying
            } else {
                s.agent.flying
            }
        };
        let drawn = self.standins.list.iter().filter(|s| s.drawn);
        drawn
            .map(|s| (s.name(), s.id, flying(s), self.standins.adopted == Some(s.number)))
            .collect()
    }

    /// Drawn stand-ins still to be put down, and where they are.
    pub fn unsettled_standins(&self) -> Vec<(u32, Vec3)> {
        self.standins
            .list
            .iter()
            .filter(|s| s.drawn && s.unsettled && self.standins.adopted != Some(s.number))
            .filter(|s| {
                s.arrival_wait
                    .is_none_or(|left| left <= 0.0 && self.terrain_known(s.agent.position))
            })
            .map(|s| (s.number, s.agent.position))
            .collect()
    }

    /// Followers put down lately that should look again for a floor that
    /// loaded late: (number, where it was brought to).
    pub fn rechecks_due(&self) -> Vec<(u32, Vec3)> {
        self.standins
            .list
            .iter()
            .filter(|s| s.drawn && !s.agent.flying && self.standins.adopted != Some(s.number))
            .filter(|s| s.recheck.is_some_and(|(_, next, _)| next <= 0.0))
            .map(|s| (s.number, s.agent.position.with_z(s.recheck.map_or(0.0, |r| r.2))))
            .collect()
    }

    /// A later look at the floor: lift it onto `floor` if that is higher
    /// than it stands. Never lowers it.
    pub fn recheck_standin(&mut self, number: u32, floor: Option<f32>) {
        let Some(index) = self.standins.position_of(number) else {
            return;
        };
        let half = self.half_of(index);
        let s = &mut self.standins.list[index];
        if let Some((_, next, _)) = &mut s.recheck {
            *next = RECHECK_EVERY;
        }
        if let Some(floor) = floor
            && floor + half > s.agent.position.z + 0.05
        {
            let position = s.agent.position.with_z(floor + half);
            s.agent = AgentState::standing_at(position, s.agent.yaw);
            self.place_standin(index);
        }
    }

    /// Stand it on `floor`, unless it flies.
    pub fn settle_standin(&mut self, number: u32, floor: Option<f32>) {
        let Some(index) = self.standins.position_of(number) else {
            return;
        };
        let half = self.half_of(index);
        let s = &mut self.standins.list[index];
        s.unsettled = false;
        let brought = s.arrival_wait.take().is_some();
        if brought {
            s.recheck = Some((RECHECK_FOR, RECHECK_EVERY, s.agent.position.z));
        }
        // (one brought along starts at our height; a floor far below that is
        // land under a platform that has not come yet: it waits for it)
        let from = s.agent.position.z;
        let floor = floor.filter(|f| !brought || f + half >= from - ARRIVAL_DROP);
        if let Some(floor) = floor.filter(|_| !s.agent.flying) {
            let position = s.agent.position.with_z(floor + half);
            s.agent = AgentState::standing_at(position, s.agent.yaw);
            self.place_standin(index);
        }
    }

    /// (number, follows our teleports, adopted, drawn) of each stand-in.
    pub fn standin_list(&self) -> Vec<(u32, bool, bool, bool)> {
        self.standins
            .list
            .iter()
            .map(|s| (s.number, s.follows_teleport, self.standins.adopted == Some(s.number), s.drawn))
            .collect()
    }

    fn arrived(&self) -> bool {
        !self.teleporting && self.movement_complete && self.main_region.is_some() && self.objects.index_of_uuid(&self.agent_id).is_some()
    }

    /// What a new stand-in wears: what the adopted stand-in wears, else what
    /// we wear now.
    fn outfit_to_copy(&self) -> Option<Arc<Outfit>> {
        let adopted = self.standins.adopted.and_then(|n| self.standins.position_of(n));
        match adopted {
            Some(index) => self.standins.list[index].outfit.clone(),
            None => self.capture_outfit(0),
        }
    }

    /// Whether all we wear is here to be copied. After the login the outfit
    /// restore puts it on piece by piece, and after a teleport it streams in
    /// again: a copy taken meanwhile would be kept without the rest.
    pub fn own_outfit_whole(&self) -> bool {
        // (a world that never logged in has nothing on the way)
        if self.login.is_none() {
            return true;
        }
        let restoring = !self.outfit_attachments_worn()
            && if self.outfit.is_done() {
                // originals that came late, asked for again
                self.outfit.is_attaching()
            } else {
                // not started counts too, unless the region has told its
                // capabilities and the restore cannot run there
                self.outfit.started()
                    || self.demo_outfit_region
                    || self
                        .main()
                        .is_none_or(|r| r.caps.is_empty() || r.caps.contains_key("FetchInventoryDescendents2"))
            };
        if restoring {
            return false;
        }
        // (the folder is only looked through between the two times)
        let still = self.standins.own_worn.1;
        still >= WORN_SETTLE_UNTOLD
            || still >= WORN_SETTLE && self.shown_appearance(&self.agent_id).is_some() && !self.outfit_lists_unworn()
    }

    /// Whether the Current Outfit folder lists an object that is not on us,
    /// as after a teleport before it has streamed in.
    fn outfit_lists_unworn(&self) -> bool {
        super::outfit::current_outfit_objects(&self.inventory).is_some_and(|listed| {
            let worn = self.outfit_attachment_items();
            listed.iter().any(|item| !worn.contains(item))
        })
    }

    /// Note how long what we wear has stayed the same: the same prims, not
    /// only as many, and the same things listed, so that each change of
    /// outfit begins the wait anew.
    fn watch_own_worn(&mut self, dt: f32) {
        let worn = self.objects.index_of_uuid(&self.agent_id).filter(|_| self.arrived()).map(|own| {
            let parts = self
                .objects
                .subtree(own)
                .into_iter()
                .filter_map(|i| self.objects.get(i))
                .filter(|o| !super::avatar_cache::is_copy(o.key));
            let (count, sum) = parts.fold((0, 0u128), |(n, sum), o| (n + 1, sum.wrapping_add(o.full_id.as_u128())));
            let listed = super::outfit::current_outfit_objects(&self.inventory).unwrap_or_default();
            let sum = listed
                .iter()
                .fold(sum, |sum, item| sum.wrapping_add(item.as_u128().rotate_left(64)));
            (count, sum)
        });
        let (seen, still) = &mut self.standins.own_worn;
        match worn {
            Some(worn) if worn == *seen => *still += dt.min(WORN_STEP),
            worn => (*seen, *still) = (worn.unwrap_or_default(), 0.0),
        }
    }

    /// Whether a stand-in here waits for our outfit to be dressed in.
    pub fn standin_awaits_outfit(&self) -> bool {
        self.standins
            .list
            .iter()
            .any(|s| s.outfit.is_none() && Some(s.region) == self.main_region)
            && !self.own_outfit_whole()
    }

    /// What we wear now, as a stand-in keeps it (what is worn and drawn, not
    /// a draft in an editor).
    fn capture_outfit(&self, generation: u64) -> Option<Arc<Outfit>> {
        if !self.own_outfit_whole() {
            return None;
        }
        let parts = self.capture_own_avatar(false)?;
        let me = self.agent_id;
        let own = self.objects.index_of_uuid(&me)?;
        let params = self
            .shape_tweens
            .shown(&me)
            .map(<[u8]>::to_vec)
            .or_else(|| self.shown_appearance(&me).map(|(a, _)| a.visual_params.clone()))
            .unwrap_or_default();
        let bakes = (0..BAKE_SLOTS).map(|slot| self.worn_bake_texture(own, slot)).collect();
        let half = parts.body_height() * 0.5;
        // (a height the region has not told yet: the default body's)
        let half = if half.is_finite() && (0.4..=1.6).contains(&half) {
            half
        } else {
            STAND
        };
        Some(Arc::new(Outfit {
            id: Uuid::new_v4(),
            parts,
            half,
            params,
            hover: self.appearance_hover(&me),
            bakes,
            generation,
        }))
    }

    /// Dress it as we are now (what the right-click menu's "Make like me"
    /// does).
    pub fn dress_standin_as_me(&mut self, number: u32) -> Result<(), Refusal> {
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        let generation = self.standins.list[index].outfit.as_ref().map_or(1, |o| o.generation + 1);
        if !self.own_outfit_whole() {
            return Err(Refusal::OutfitLoading);
        }
        let outfit = self.capture_outfit(generation).ok_or(Refusal::NotReady)?;
        // (kept with the outfit, which is on even when it cannot be drawn here)
        let old = self.standins.list[index].me;
        self.standins.list[index].me = self.me_note_made_like_us(old);
        self.put_on(index, outfit)
    }

    /// Give the stand-in at `index` this outfit and draw it in it.
    fn put_on(&mut self, index: usize, outfit: Arc<Outfit>) -> Result<(), Refusal> {
        // a taller or shorter body: its root rises or falls to keep the feet
        let rise = outfit.half - self.half_of(index);
        if self.standins.adopted == Some(self.standins.list[index].number) {
            self.agent.position.z += rise;
            self.agent.server_pos.z += rise;
        } else {
            self.standins.list[index].agent.position.z += rise;
            self.standins.list[index].agent.server_pos.z += rise;
        }
        self.standins.list[index].outfit = Some(outfit);
        self.standins.list[index].locked = None;
        // drawn again, dressed anew
        if self.standins.list[index].drawn {
            self.undraw_standin(index);
            if !self.draw_standin(index) {
                return Err(Refusal::NotHere);
            }
            self.place_standin(index);
        }
        Ok(())
    }

    /// The point under a stand-in's root at `root`: a change of body moves
    /// the root and leaves this where it is.
    pub fn standin_floor_under(&self, id: &Uuid, root: Vec3) -> Option<Vec3> {
        let index = self.standins.list.iter().position(|s| s.id == *id)?;
        Some(root - Vec3::Z * self.half_of(index))
    }

    /// The same, for where the stand-in stands now.
    pub fn standin_floor(&self, id: &Uuid) -> Option<Vec3> {
        let s = self.standins.by_id(id)?;
        let root = if self.standins.adopted == Some(s.number) {
            &self.agent
        } else {
            &s.agent
        };
        self.standin_floor_under(id, root.position)
    }

    /// The shape of a stand-in, from what it was dressed in.
    pub(super) fn standin_params(&self, id: &Uuid) -> Option<&[u8]> {
        let outfit = self.standins.by_id(id)?.outfit.as_ref()?;
        Some(outfit.params.as_slice()).filter(|p| !p.is_empty())
    }

    pub(super) fn standin_hover(&self, id: &Uuid) -> Option<f32> {
        let s = self.standins.by_id(id)?;
        s.hover.or_else(|| Some(s.outfit.as_ref()?.hover))
    }

    /// Its hover height (m), as drawn.
    pub fn standin_hover_height(&self, number: u32) -> Option<f32> {
        self.standin_hover(&self.standin_id(number)?)
    }

    /// Give it a hover height of its own.
    pub fn set_standin_hover(&mut self, number: u32, hover: f32) -> Result<(), Refusal> {
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        self.standins.list[index].hover = Some(hover.clamp(super::hover_height::MIN, super::hover_height::MAX));
        Ok(())
    }

    /// How far its root stands above the floor: half the height of its body.
    pub fn standin_half(&self, number: u32) -> f32 {
        self.standins.position_of(number).map_or(STAND, |i| self.half_of(i))
    }

    fn half_of(&self, index: usize) -> f32 {
        self.standins.list[index].outfit.as_ref().map_or(STAND, |o| o.half)
    }

    /// The bake in a texture slot of a stand-in that has an outfit: Some of
    /// the answer, which may be none.
    pub(super) fn standin_bake(&self, id: &Uuid, slot: usize) -> Option<Option<Uuid>> {
        let outfit = self.standins.by_id(id)?.outfit.as_ref()?;
        Some(outfit.bakes.get(slot).copied().flatten())
    }

    pub(super) fn standin_generation(&self, id: &Uuid) -> Option<u64> {
        Some(self.standins.by_id(id)?.outfit.as_ref()?.generation)
    }

    /// A new stand-in in front of whoever is driven, dressed as whoever is
    /// driven is.
    pub fn new_standin(&mut self, follows_teleport: bool) -> Result<u32, Refusal> {
        if !self.arrived() {
            return Err(Refusal::NotReady);
        }
        if self.standins.loading {
            return Err(Refusal::Loading);
        }
        let slot = self.free_slot()?;
        let facing = self.agent.body_rotation();
        // rows of five in front, clear of one another
        let at = Vec3::new(2.0 + (slot / 5) as f32 * 1.2, ((slot % 5) as f32 - 2.0) * 1.0, 0.0);
        let position = self.agent.position + facing * at;
        let yaw = self.agent.yaw + std::f32::consts::PI;
        let outfit = self.outfit_to_copy();
        if outfit.is_none() && !self.own_outfit_whole() {
            return Err(Refusal::OutfitLoading);
        }
        self.insert_standin(slot, AgentState::standing_at(position, yaw), follows_teleport, false, outfit)
    }

    /// Another beside `number`, facing the same way, flying if it flies and
    /// following if it follows. (Stage 1: dressed as we are now.)
    pub fn duplicate_standin(&mut self, number: u32) -> Result<u32, Refusal> {
        if !self.arrived() {
            return Err(Refusal::NotReady);
        }
        if self.standins.loading {
            return Err(Refusal::Loading);
        }
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        let adopted = self.standins.adopted == Some(number);
        let source = &self.standins.list[index];
        if Some(source.region) != self.main_region {
            return Err(Refusal::NotHere);
        }
        let (follows, name) = (source.follows_teleport, source.name.clone());
        let state = if adopted { &self.agent } else { &source.agent };
        let (from, facing) = (state.position, state.body_rotation());
        let (yaw, flying) = (state.yaw, state.flying);
        let position = self.clear_spot(from, facing).ok_or(Refusal::Full)?;
        let slot = self.free_slot()?;
        let mut copy = AgentState::standing_at(position, yaw);
        copy.flying = flying;
        let outfit = self.standins.list[index].outfit.clone();
        if outfit.is_none() && !self.own_outfit_whole() {
            return Err(Refusal::OutfitLoading);
        }
        let (held, locked) = (self.standins.list[index].held.clone(), self.standins.list[index].locked);
        let me = self.standins.list[index].me;
        let new = self.insert_standin(slot, copy, follows, false, outfit)?;
        if let Some(copy) = self.standins.list.last_mut() {
            copy.held = held;
            copy.locked = locked;
            copy.me = me;
        }
        if let Some(name) = name {
            // "Rose-2", "Rose-3"…, cut so that the whole stays a name
            let stem: String = name.chars().take(MAX_NAME - 4).collect();
            if let Some(free) = (2..=MAX_STANDINS + 1)
                .map(|i| format!("{stem}-{i}"))
                .find(|n| self.find_standin(n).is_none())
            {
                self.rename_standin(new, &free)?;
            }
        }
        Ok(new)
    }

    /// The first spot beside `from` (right, then left, a metre apart, then a
    /// row behind) with no stand-in within `CLEARANCE`, hidden ones included.
    /// Heights are not compared: the newcomer is put down on what is there.
    fn clear_spot(&self, from: Vec3, facing: glam::Quat) -> Option<Vec3> {
        let taken: Vec<Vec3> = self
            .standins
            .list
            .iter()
            .filter(|s| Some(s.region) == self.main_region)
            .filter_map(|s| self.standin_place(s.number))
            .collect();
        (0..5)
            .flat_map(|back| (1..=10).flat_map(move |side| [1.0, -1.0].map(|way| (back as f32, way * side as f32))))
            .map(|(back, side)| from + facing * Vec3::new(-back, side, 0.0))
            .find(|at| taken.iter().all(|t| t.truncate().distance(at.truncate()) > CLEARANCE))
    }

    fn free_slot(&self) -> Result<u32, Refusal> {
        if self.standins.list.len() >= MAX_STANDINS {
            return Err(Refusal::Full);
        }
        (0..MAX_STANDINS as u32)
            .find(|slot| self.standins.list.iter().all(|s| s.slot != *slot))
            .ok_or(Refusal::Full)
    }

    fn insert_standin(
        &mut self,
        slot: u32,
        agent: AgentState,
        follows_teleport: bool,
        hidden: bool,
        outfit: Option<Arc<Outfit>>,
    ) -> Result<u32, Refusal> {
        let Some(region) = self.main_region else {
            return Err(Refusal::NotReady);
        };
        let number = self.standins.last_number + 1;
        let id = self.standin_uuid(number);
        // one made while adopted is a copy of that one, not of us
        let me = match self.standins.adopted.and_then(|n| self.standins.position_of(n)) {
            Some(index) => self.standins.list[index].me,
            None => self.worn_me_outfit(),
        };
        self.standins.list.push(StandIn {
            number,
            id,
            slot,
            follows_teleport,
            agent,
            region,
            outfit,
            me,
            locked: None,
            hover: None,
            unsettled: true,
            arrival_wait: None,
            recheck: None,
            name: None,
            hidden,
            drawn: false,
            playing: vec![PlayingAnimation::from_signal(ANIM_STAND, 1, Instant::now(), None)],
            offset: None,
            view: None,
            sim: None,
            held: None,
            acting: None,
            shown_before: Vec::new(),
            stopped: None,
        });
        self.standins.last_number = number;
        let index = self.standins.list.len() - 1;
        if !self.draw_standin(index) {
            self.standins.list.pop();
            return Err(Refusal::NotReady);
        }
        Ok(number)
    }

    fn draw_standin(&mut self, index: usize) -> bool {
        if self.standins.list[index].outfit.is_none() {
            // one kept from an earlier login, or made before we were drawn
            self.standins.list[index].outfit = self.capture_outfit(0);
        }
        let s = &self.standins.list[index];
        let (id, first, position, rotation) = (s.id, FIRST_LOCAL + s.slot * LOCALS_EACH, s.agent.position, s.agent.body_rotation());
        let drawn = match s.outfit.clone() {
            Some(outfit) => {
                self.place_avatar(&outfit.parts, id, first, position, rotation);
                true
            }
            None => false,
        };
        let sim = self.regions.get(&self.standins.list[index].region).map(|r| r.name.clone());
        let s = &mut self.standins.list[index];
        s.drawn = drawn;
        if let Some(sim) = sim.filter(|n| !n.is_empty()) {
            s.sim = Some(sim);
        }
        drawn
    }

    fn undraw_standin(&mut self, index: usize) {
        let s = &mut self.standins.list[index];
        if std::mem::take(&mut s.drawn) {
            let root = FIRST_LOCAL + s.slot * LOCALS_EACH;
            self.kill_objects(PREVIEW_REGION, &[root]);
        }
    }

    pub fn adopt_standin(&mut self, number: u32) -> Result<(), Refusal> {
        self.can_adopt(number)?;
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        if self.standins.adopted == Some(number) {
            return Ok(());
        }
        if !self.standins.list[index].drawn && !self.draw_standin(index) {
            let waits = self.standins.list[index].outfit.is_none() && !self.own_outfit_whole();
            return Err(if waits { Refusal::OutfitLoading } else { Refusal::NotHere });
        }
        self.release_standin();
        let driven = self.standins.list[index].agent.clone();
        self.standins.real = Some(std::mem::replace(&mut self.agent, driven));
        self.standins.adopted = Some(number);
        Ok(())
    }

    /// Put the adopted stand-in at `point` (on what is there), standing.
    pub fn move_adopted_standin(&mut self, point: Vec3) {
        let Some(index) = self.standins.adopted.and_then(|n| self.standins.position_of(n)) else {
            return;
        };
        let position = point + Vec3::Z * self.half_of(index);
        if !position.is_finite() {
            return;
        }
        self.agent.server_pos = position;
        self.agent.position = position;
        self.agent.velocity = Vec3::ZERO;
    }

    /// Back to the logged-in avatar; the stand-in stays as it was left.
    pub fn release_standin(&mut self) -> Option<u32> {
        let number = self.standins.adopted.take()?;
        self.standins.asked = None;
        if let Some(real) = self.standins.real.take() {
            let mut driven = std::mem::replace(&mut self.agent, real);
            if let Some(index) = self.standins.position_of(number) {
                driven.velocity = Vec3::ZERO;
                driven.reset_motion();
                self.standins.list[index].agent = driven;
                self.standins.list[index].acting = None;
                self.set_standin_animation(index, ANIM_STAND);
                self.place_standin(index);
                if self.standins.list[index].hidden {
                    self.undraw_standin(index);
                }
            }
        }
        Some(number)
    }

    pub fn remove_standin(&mut self, number: u32) -> Result<(), Refusal> {
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        if self.standins.adopted == Some(number) {
            self.release_standin();
        }
        self.undraw_standin(index);
        self.standins.list.remove(index);
        if self.standins.resume == Some(number) {
            self.standins.resume = None;
        }
        Ok(())
    }

    pub fn set_standin_follow(&mut self, number: u32, follows: bool) -> Result<(), Refusal> {
        let index = self.standins.position_of(number).ok_or(Refusal::NoSuchStandIn)?;
        self.standins.list[index].follows_teleport = follows;
        Ok(())
    }

    /// Walk and fly the adopted stand-in by the keys: there is no simulator
    /// for it. `floor` is what is under it, object or land (the app asks the
    /// scene); walls are not collided with.
    pub fn drive_standin(&mut self, input: &MoveInput, mouselook: bool, floor: Option<f32>, dt: f32, automatic_land: bool) {
        let Some(index) = self.standins.adopted.and_then(|n| self.standins.position_of(n)) else {
            return;
        };
        // (the agent's own floor is for the default body: shift it to this one)
        let floor = floor.map(|f| f + self.half_of(index) - STAND);
        self.agent.simulate_locally(input, mouselook, floor, dt, automatic_land);
        self.agent.position = self.agent.server_pos;
        let speed = self.agent.velocity.truncate().length();
        let animation = match (self.agent.flying, speed) {
            (true, s) if s > 0.5 => ANIM_FLY,
            (true, _) => ANIM_HOVER,
            (false, s) if s > 4.0 => ANIM_RUN,
            (false, s) if s > 0.1 => ANIM_WALK,
            _ => ANIM_STAND,
        };
        self.set_standin_animation(index, animation);
    }

    pub fn standin_held(&self, id: &Uuid) -> Option<Arc<held::HeldPose>> {
        self.standins.by_id(id)?.held.clone()
    }

    /// Give a stand-in a pose to hold, or take it away. True when its picture
    /// was taken away too: the app restarts its motions
    /// (`Scene::forget_motions`).
    ///
    /// A pose of unknown rights leaves nothing behind, so that what is held
    /// next is read from what plays then, and has those rights. One that is
    /// refused is remembered.
    pub fn set_standin_held(&mut self, id: &Uuid, pose: Option<held::HeldPose>) -> bool {
        let mut forgotten = false;
        if let Some(s) = self.standins.list.iter_mut().find(|s| s.id == *id)
            && s.held.as_deref() != pose.as_ref()
        {
            // taken away, it has still been shown
            if pose.is_none()
                && let Some(was) = &s.held
            {
                if was.rights == held::Rights::Unknown {
                    s.stopped = Some(Instant::now());
                    forgotten = true;
                } else {
                    let was = Source::Pose(was.rights.clone());
                    s.note_shown(was);
                }
            }
            s.held = pose.map(Arc::new);
        }
        // nothing is read from it until it is drawn afresh
        if forgotten {
            self.avatar_poses.remove(id);
        }
        forgotten
    }

    /// Put a stand-in back as a new one stands: no held pose, nothing played,
    /// nothing remembered of what it showed. Its picture is taken away, so
    /// nothing is read from it until it is drawn afresh (the app restarts its
    /// motions, `Scene::forget_motions`), and a walk's second is given for the
    /// stand to ease in. False, with nothing changed, when it is not here or
    /// is on the move.
    pub fn reset_standin_pose(&mut self, id: &Uuid) -> bool {
        if self.standin_moving(id) {
            return false;
        }
        let Some(s) = self.standins.list.iter_mut().find(|s| s.id == *id && s.drawn) else {
            return false;
        };
        s.held = None;
        s.acting = None;
        s.playing = vec![PlayingAnimation::from_signal(ANIM_STAND, 1, Instant::now(), None)];
        s.shown_before.clear();
        s.stopped = Some(Instant::now());
        if self.standins.adopted == Some(s.number) {
            self.standins.asked = None;
        }
        self.avatar_poses.remove(id);
        true
    }

    /// The drawn stand-ins that hold a pose.
    pub fn held_standins(&self) -> Vec<(Uuid, Arc<held::HeldPose>)> {
        self.standins
            .list
            .iter()
            .filter(|s| s.drawn)
            .filter_map(|s| Some((s.id, s.held.clone()?)))
            .collect()
    }

    /// Walking, running or flying along: a held pose waits for it to stop.
    pub fn standin_moving(&self, id: &Uuid) -> bool {
        self.standins
            .by_id(id)
            .and_then(|s| s.playing.first())
            .is_some_and(|a| on_the_move(a.id))
    }

    /// Whether the stand-in `id` has stood long enough for a walk to have
    /// eased out, so that what it shows is no stride.
    pub fn standin_settled(&self, id: &Uuid) -> bool {
        !self.standin_moving(id)
            && self
                .standins
                .by_id(id)
                .and_then(|s| s.stopped)
                .is_none_or(|at| at.elapsed().as_secs() >= 1)
    }

    /// Tests: as if it had stopped `ago`.
    #[cfg(test)]
    pub(crate) fn standin_stopped_walking(&mut self, id: &Uuid, ago: std::time::Duration) {
        let found = self.standins.list.iter_mut().find(|s| s.id == *id);
        found.expect("listed").stopped = Instant::now().checked_sub(ago);
    }

    /// The adopted stand-in plays `animation` while it stands, or stops. False
    /// when none is adopted, or it was not playing what is stopped.
    pub fn standin_act(&mut self, animation: Uuid, start: bool) -> bool {
        let Some(index) = self.standins.adopted.and_then(|n| self.standins.position_of(n)) else {
            return false;
        };
        if !start && self.standins.list[index].acting != Some(animation) {
            return false;
        }
        self.standins.list[index].acting = start.then_some(animation);
        if self.standins.list[index].playing.first().is_some_and(|a| a.id == ANIM_STAND) {
            self.set_standin_animation(index, ANIM_STAND);
        }
        true
    }

    /// What was warned of and not played, forgotten with the asking.
    pub fn standin_take_asked(&mut self) -> Option<Uuid> {
        self.standins.asked.take()
    }

    /// Warned of `animation`: the next play of it goes through.
    pub fn standin_set_asked(&mut self, animation: Uuid) {
        self.standins.asked = Some(animation);
    }

    /// The animation a stand-in was asked to play over its stand.
    pub fn standin_acting(&self, id: &Uuid) -> Option<Uuid> {
        self.standins.by_id(id).and_then(|s| s.acting)
    }

    /// The stand-in `id` is done with `animation`, played to its end or
    /// stopped, whether it is still the adopted one or not.
    pub fn standin_stopped(&mut self, id: &Uuid, animation: Uuid) {
        let Some(index) = self.standins.list.iter().position(|s| s.id == *id && s.acting == Some(animation)) else {
            return;
        };
        self.standins.list[index].acting = None;
        if self.standins.list[index].playing.first().is_some_and(|a| a.id == ANIM_STAND) {
            self.set_standin_animation(index, ANIM_STAND);
        }
    }

    /// What the stand-in's picture may be made of: its animations, the ones
    /// it has left, and held poses taken away.
    pub fn standin_sources(&self, id: &Uuid) -> Vec<Source> {
        let Some(s) = self.standins.by_id(id) else { return Vec::new() };
        let playing = s.playing.iter().map(|a| a.id).chain(s.acting);
        playing
            .filter(|&a| !built_in(a))
            .map(Source::Animation)
            .chain(s.held.iter().map(|h| Source::Pose(h.rights.clone())))
            .chain(s.shown_before.iter().cloned())
            .collect()
    }

    fn set_standin_animation(&mut self, index: usize, animation: Uuid) {
        // over the stand, which keeps the joints it leaves alone
        let acting = self.standins.list[index].acting.filter(|_| animation == ANIM_STAND);
        let wanted = || std::iter::once(animation).chain(acting);
        if !on_the_move(animation) && self.standins.list[index].playing.first().is_some_and(|a| on_the_move(a.id)) {
            self.standins.list[index].stopped = Some(Instant::now());
        }
        let s = &mut self.standins.list[index];
        for left in s.playing.iter().map(|a| a.id).filter(|&a| !built_in(a)).collect::<Vec<_>>() {
            if !wanted().any(|a| a == left) {
                s.note_shown(Source::Animation(left));
            }
        }
        let playing = &mut s.playing;
        if !playing.iter().map(|a| a.id).eq(wanted()) {
            // one that carries on keeps its place
            let next = wanted()
                .map(|id| match playing.iter().find(|a| a.id == id) {
                    Some(on) => *on,
                    None => PlayingAnimation::from_signal(id, 1, Instant::now(), None),
                })
                .collect();
            *playing = next;
        }
    }

    /// Put a drawn stand-in's avatar where its state has it.
    fn place_standin(&mut self, index: usize) {
        let s = &self.standins.list[index];
        if !s.drawn {
            return;
        }
        let state = if self.standins.adopted == Some(s.number) {
            &self.agent
        } else {
            &s.agent
        };
        let (position, rotation): (Vec3, Quat) = (state.position, state.body_rotation());
        let key = ObjKey {
            region: PREVIEW_REGION,
            local_id: FIRST_LOCAL + s.slot * LOCALS_EACH,
        };
        let Some(object) = self.objects.index_of(&key) else {
            // gone under us (a region reset): drawn again next frame
            self.standins.list[index].drawn = false;
            return;
        };
        let moved = self
            .objects
            .get(object)
            .is_some_and(|o| o.position != position || o.rotation != rotation);
        if moved && let Some(o) = self.objects.get_mut(object) {
            o.position = position;
            o.rotation = rotation;
        }
    }

    pub(super) fn standin_animations(&self, id: &Uuid) -> Option<&[PlayingAnimation]> {
        self.standins.by_id(id).map(|s| s.playing.as_slice())
    }

    /// Once a frame: move what is drawn, keep the logged-in avatar's own
    /// motion going while another is driven, and carry out what a teleport or
    /// a change of region does to each.
    /// Whether our avatar is there to copy, so that kept ones can come in.
    pub fn standins_ready(&self) -> bool {
        self.arrived()
    }

    /// The kept ones are being read; [`Self::restore_standins`] ends it.
    pub fn standins_loading(&mut self) {
        self.standins.loading = true;
    }

    pub fn standins_loaded(&self) -> bool {
        self.standins.loaded
    }

    /// Bring in the kept ones, after those already here. Entries that cannot
    /// be kept (a number taken, a place that is not one, past the limit) are
    /// left out.
    /// `outfit` reads a kept one; the numbers returned are those whose
    /// outfit was not had, and why (they are drawn as we are now).
    pub fn restore_standins(
        &mut self,
        saved: Saved,
        mut outfit: impl FnMut(Uuid) -> Result<Arc<Outfit>, outfits::Unread>,
    ) -> Vec<(u32, outfits::Unread)> {
        self.standins.loaded = true;
        self.standins.loading = false;
        let (mut unread, mut followers) = (Vec::new(), 0u32);
        for kept in saved.standins {
            let position = Vec3::from_array(kept.position);
            if self.standins.position_of(kept.number).is_some() || !position.is_finite() || !kept.yaw.is_finite() {
                continue;
            }
            let Ok(slot) = self.free_slot() else { break };
            let mut agent = AgentState::standing_at(position, kept.yaw);
            agent.flying = kept.flying;
            let (mut worn, mut locked) = (None, None);
            if let Some(id) = kept.outfit {
                match outfit(id) {
                    Ok(read) => worn = Some(read),
                    Err(why) => {
                        locked = (why == outfits::Unread::Locked).then_some(id);
                        unread.push((kept.number, why));
                    }
                }
            }
            // a follower comes to where we are, six to a ring around us
            let offset = kept.follows.then(|| {
                let angle = (followers % 6) as f32 * std::f32::consts::TAU / 6.0;
                let radius = 1.5 + (followers / 6) as f32;
                followers += 1;
                Vec3::new(angle.cos(), angle.sin(), 0.0) * radius
            });
            self.standins.list.push(StandIn {
                number: kept.number,
                id: self.standin_uuid(kept.number),
                slot,
                follows_teleport: kept.follows,
                agent,
                region: kept.region,
                outfit: worn,
                me: kept.me,
                locked,
                hover: kept.hover.filter(|h| h.is_finite()),
                unsettled: false,
                arrival_wait: None,
                recheck: None,
                name: None,
                hidden: kept.hidden,
                drawn: false,
                playing: vec![PlayingAnimation::from_signal(ANIM_STAND, 1, Instant::now(), None)],
                offset,
                view: kept.view.filter(|v| v.iter().all(|x| x.is_finite())),
                sim: kept.sim,
                held: kept.held.map(Arc::new),
                acting: None,
                shown_before: Vec::new(),
                stopped: None,
            });
            self.standins.last_number = self.standins.last_number.max(kept.number);
            if let Some(name) = kept.name {
                // (one that no longer passes the rules is dropped)
                let _ = self.rename_standin(kept.number, &name);
            }
        }
        self.standins.last_number = self.standins.last_number.max(saved.last_number);
        unread
    }

    /// The outfits worn, each once.
    pub fn standin_outfits(&self) -> Vec<Arc<Outfit>> {
        let mut seen = std::collections::HashSet::new();
        self.standins
            .list
            .iter()
            .filter(|s| s.locked.is_none())
            .filter_map(|s| s.outfit.clone())
            .filter(|o| seen.insert(o.id))
            .collect()
    }

    /// What is kept of them.
    pub fn saved_standins(&self) -> Saved {
        let standins = self
            .standins
            .list
            .iter()
            .map(|s| {
                let state = if self.standins.adopted == Some(s.number) {
                    &self.agent
                } else {
                    &s.agent
                };
                SavedStandIn {
                    held: s.held.as_deref().cloned(),
                    number: s.number,
                    name: s.name.clone(),
                    hidden: s.hidden,
                    follows: s.follows_teleport,
                    region: s.region,
                    sim: s.sim.clone(),
                    position: state.position.to_array(),
                    yaw: state.yaw,
                    flying: state.flying,
                    view: s.view,
                    outfit: s.locked.or_else(|| s.outfit.as_ref().map(|o| o.id)),
                    hover: s.hover,
                    me: s.me,
                }
            })
            .collect();
        Saved {
            version: store::VERSION,
            grid: String::new(),
            last_number: self.standins.last_number,
            standins,
        }
    }

    pub fn standin_sim(&self, number: u32) -> Option<String> {
        self.standins.position_of(number).and_then(|i| self.standins.list[i].sim.clone())
    }

    /// Whether it is in the region we are in.
    pub fn standin_here(&self, number: u32) -> bool {
        self.standins
            .position_of(number)
            .is_some_and(|i| Some(self.standins.list[i].region) == self.main_region)
    }

    pub fn standin_view(&self, number: u32) -> Option<[f32; 3]> {
        self.standins.position_of(number).and_then(|i| self.standins.list[i].view)
    }

    pub fn set_standin_view(&mut self, number: u32, view: Option<[f32; 3]>) {
        if let Some(i) = self.standins.position_of(number) {
            self.standins.list[i].view = view;
        }
    }

    pub fn take_standin_arrival(&mut self) -> Option<Arrival> {
        self.standins.arrival.take()
    }

    fn standin_uuid(&self, number: u32) -> Uuid {
        Uuid::from_u128(self.agent_id.as_u128() ^ 0x7374_616e_6469_6e00_0000_0000_0000_0000 ^ u128::from(number))
    }

    fn report_arrival(&mut self) {
        // not from a list still being read
        if self.standins.loading {
            return;
        }
        let main = self.main_region;
        if !self.standins.in_transit && self.standins.reported == main {
            return;
        }
        self.standins.in_transit = false;
        self.standins.reported = main;
        let came = std::mem::take(&mut self.standins.came);
        let found: Vec<u32> = self
            .standins
            .list
            .iter()
            .filter(|s| Some(s.region) == main && !came.contains(&s.number))
            .map(|s| s.number)
            .collect();
        if !came.is_empty() || !found.is_empty() {
            self.standins.arrival = Some(Arrival { came, found });
        }
    }

    pub fn update_standins(&mut self, dt: f32) -> Option<Change> {
        self.watch_own_worn(dt);
        if !self.arrived() {
            self.standins.in_transit = true;
        }
        if self.standins.list.is_empty() {
            if self.arrived() {
                self.report_arrival();
            }
            return None;
        }
        if self.standins.adopted.is_some() {
            self.with_real_agent(|w| w.agent.update(&MoveInput::default(), false, dt, 4.0));
        }
        let arrived = self.arrived();
        let main = self.main_region;
        let adopted = self.standins.adopted;
        let gone = self
            .standins
            .list
            .iter()
            .any(|s| Some(s.number) == adopted && (!arrived || Some(s.region) != main));
        if let Some(number) = adopted.filter(|_| gone) {
            self.release_standin();
            if self.standins.list.iter().any(|s| s.number == number && s.follows_teleport) {
                self.standins.resume = Some(number);
            }
            return Some(Change::Released(number));
        }
        let ours = self.own_agent().position;
        for s in &mut self.standins.list {
            if let Some(left) = &mut s.arrival_wait {
                *left -= dt;
            }
            if let Some((left, next, _)) = &mut s.recheck {
                *left -= dt;
                *next -= dt;
            }
            if s.recheck.is_some_and(|(left, ..)| left <= 0.0) {
                s.recheck = None;
            }
        }
        for index in 0..self.standins.list.len() {
            let s = &self.standins.list[index];
            let here = Some(s.region) == main;
            if !arrived || !here {
                if s.drawn || (s.hidden && here && s.offset.is_none()) {
                    // (our place still the one we left: the region changes
                    // before it does)
                    let offset = s.agent.position - ours;
                    self.standins.list[index].offset = Some(offset);
                    self.undraw_standin(index);
                }
                if !arrived || !self.standins.list[index].follows_teleport {
                    continue;
                }
            }
            let s = &mut self.standins.list[index];
            if !s.drawn
                && s.follows_teleport
                && let Some(offset) = s.offset.take()
            {
                // (at our height: the floor it finds then is the one we stand on)
                let position = (ours + offset).with_z(ours.z);
                let (yaw, flying) = (s.agent.yaw, s.agent.flying);
                s.agent = AgentState::standing_at(position, yaw);
                s.agent.flying = flying;
                s.unsettled = true;
                s.arrival_wait = Some(ARRIVAL_WAIT);
                if let Some(region) = main {
                    s.region = region;
                }
                let number = s.number;
                self.standins.came.push(number);
            }
            let s = &self.standins.list[index];
            // (a kept follower of another region stays there)
            if Some(s.region) != main {
                continue;
            }
            if s.hidden && self.standins.adopted != Some(s.number) {
                continue;
            }
            if self.standins.list[index].drawn || self.draw_standin(index) {
                self.place_standin(index);
            }
        }
        if arrived {
            self.report_arrival();
        }
        if arrived
            && let Some(number) = self.standins.resume
            && self
                .standins
                .list
                .iter()
                .any(|s| s.number == number && (s.drawn || (s.hidden && Some(s.region) == main)))
        {
            self.standins.resume = None;
            return Some(Change::Resume(number));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use super::*;

    pub(super) const HAT: u32 = 70_001;
    const MANY: usize = 8;

    /// A hat of one prim, worn from `item`, as it is kept by itself.
    pub(super) fn piece(item: Uuid) -> crate::world::mirror::Piece {
        world_wearing(item).worn_pieces().expect("us").pop().expect("a piece")
    }

    /// The world with its hat worn from `item` of the inventory.
    pub(super) fn world_wearing(item: Uuid) -> World {
        let mut w = world();
        let me = w.objects.index_of_uuid(&w.agent_id).expect("us");
        let avatar = w.objects.get(me).expect("us").key.local_id;
        let hat = w.objects.index_of_uuid(&Uuid::from_u128(u128::from(HAT))).expect("hat");
        let hat = w.objects.get(hat).expect("hat");
        let mut update = crate::world::mirror::copy_of(hat, hat.full_id, HAT, avatar);
        update.name_values = format!("AttachItemID STRING RW SV {item}");
        let handle = w.main_region.expect("region");
        w.apply(aurora_net::NetEvent::ObjectUpdates {
            handle,
            objects: vec![update],
        });
        let entry = aurora_net::inventory::InvItem {
            id: item,
            asset_type: 6,
            ..Default::default()
        };
        w.inventory.items.insert(item, entry);
        w
    }

    /// The demo's avatar with a hat, arrived.
    pub(super) fn world() -> World {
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
        let mut hat = avatar.clone();
        hat.pcode = 9;
        hat.local_id = HAT;
        hat.full_id = Uuid::from_u128(u128::from(HAT));
        hat.parent_id = avatar.local_id;
        hat.state = 2 << 4;
        hat.position = Vec3::ZERO;
        world.apply(aurora_net::NetEvent::ObjectUpdates {
            handle,
            objects: vec![avatar, hat],
        });
        world.agent = AgentState::standing_at(Vec3::new(128.0, 128.0, 25.0), 0.0);
        world.movement_complete = true;
        world
    }

    fn walk() -> MoveInput {
        MoveInput {
            forward: true,
            ..Default::default()
        }
    }

    fn at(world: &World, number: u32) -> Vec3 {
        let id = world.standins.list[world.standins.position_of(number).expect("listed")].id;
        let idx = world.objects.index_of_uuid(&id).expect("drawn");
        world.objects.get(idx).expect("object").position
    }

    #[test]
    fn a_standin_is_a_local_copy_wearing_what_we_wear() {
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        let id = w.standins.list[0].id;
        assert!(w.is_standin(&id) && w.is_local_copy(&id));
        let idx = w.objects.index_of_uuid(&id).expect("drawn");
        let o = w.objects.get(idx).expect("object");
        assert!(o.is_avatar() && o.is_client_preview());
        assert_eq!(w.objects.children_of(&o.key).len(), 1, "the hat");
        assert_eq!(w.appearance_of(&id), w.agent_id);
        assert_eq!(w.standin_list(), vec![(n, false, false, true)]);
    }

    #[test]
    fn adopted_keys_move_the_standin_and_not_us() {
        let mut w = world();
        let ours = w.agent.position;
        let n = w.new_standin(false).expect("made");
        let before = at(&w, n);
        w.adopt_standin(n).expect("adopted");
        assert_eq!(w.driven_id(), w.standins.list[0].id);
        assert_eq!(w.own_agent().position, ours);
        for _ in 0..30 {
            w.drive_standin(&walk(), false, None, 0.033, true);
            assert_eq!(w.update_standins(0.033), None);
        }
        assert!(at(&w, n).distance(before) > 2.0, "walked {}", at(&w, n).distance(before));
        assert_eq!(w.animations_of(&w.driven_id())[0].id, ANIM_WALK);
        assert_eq!(w.own_agent().position, ours, "we did not move");
        let left = at(&w, n);
        assert_eq!(w.release_standin(), Some(n));
        assert_eq!(w.agent.position, ours);
        assert_eq!(w.driven_id(), w.agent_id);
        assert!(at(&w, n).distance(left) < 0.01, "it stays where it was left");
        // and it is found there again
        w.adopt_standin(n).expect("adopted again");
        assert!(w.agent.position.distance(left) < 0.01);
    }

    #[test]
    fn an_adoption_is_not_kept_for_the_next_login() {
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        w.adopt_standin(n).expect("adopted");
        let kept = w.saved_standins();
        let mut next = world();
        next.restore_standins(kept, |_| Err(outfits::Unread::Lost));
        assert_eq!(next.standin_list().len(), 1);
        assert_eq!(next.adopted_standin(), None);
        assert_eq!(next.driven_id(), next.agent_id);
    }

    #[test]
    fn events_reach_the_logged_in_state_while_another_is_driven() {
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        w.adopt_standin(n).expect("adopted");
        let driven = w.agent.position;
        w.with_real_agent(|w| w.agent.position = Vec3::new(10.0, 20.0, 30.0));
        assert_eq!(w.agent.position, driven, "the stand-in is untouched");
        assert_eq!(w.own_agent().position, Vec3::new(10.0, 20.0, 30.0));
    }

    #[test]
    fn one_adopted_at_a_time_and_many_present() {
        let mut w = world();
        let numbers: Vec<u32> = (0..MANY).map(|_| w.new_standin(false).expect("made")).collect();
        w.adopt_standin(numbers[0]).expect("first");
        w.adopt_standin(numbers[1]).expect("second");
        assert_eq!(w.standin_list().iter().filter(|s| s.2).count(), 1);
        assert_eq!(w.adopt_standin(9999), Err(Refusal::NoSuchStandIn));
    }

    /// A world that has logged in, so what it wears has to arrive first.
    fn logged_in() -> World {
        let mut w = world();
        w.login = crate::demo::events().into_iter().find_map(|ev| match ev {
            aurora_net::NetEvent::LoggedIn(login) => Some(login),
            _ => None,
        });
        assert!(w.login.is_some());
        w.outfit = crate::world::outfit::OutfitRestore::finished();
        w
    }

    fn wait(w: &mut World, seconds: f32) {
        for _ in 0..=((seconds / WORN_STEP) as u32 + 1) {
            w.update_standins(WORN_STEP);
        }
    }

    #[test]
    fn nothing_is_copied_while_the_outfit_is_still_coming() {
        let mut w = logged_in();
        assert_eq!(w.new_standin(false), Err(Refusal::OutfitLoading), "nothing watched yet");
        w.outfit = crate::world::outfit::OutfitRestore::attaching(&[Uuid::from_u128(200)], &[]);
        wait(&mut w, WORN_SETTLE_UNTOLD);
        assert_eq!(w.new_standin(false), Err(Refusal::OutfitLoading), "still putting on");
        w.outfit = crate::world::outfit::OutfitRestore::default();
        assert_eq!(w.new_standin(false), Err(Refusal::OutfitLoading), "region not told");
        w.outfit = crate::world::outfit::OutfitRestore::finished();
        assert_eq!(w.new_standin(false), Ok(1), "a refusal uses no number");
    }

    #[test]
    fn what_is_worn_has_to_stay_the_same_for_a_while() {
        let mut w = logged_in();
        w.update_standins(1.0);
        w.update_standins(1.0);
        assert!(!w.own_outfit_whole());
        wait(&mut w, WORN_SETTLE_UNTOLD);
        assert!(w.own_outfit_whole());
        w.movement_complete = false;
        w.update_standins(1.0);
        assert!(!w.own_outfit_whole(), "starts again after a teleport");
    }

    #[test]
    fn the_current_outfit_folder_is_not_searched_for_in_every_frame() {
        let mut w = logged_in();
        wait(&mut w, 1.0);
        let looked = w.inventory.system_folder_builds();
        assert_eq!(looked, 1, "the inventory's kept lookup");
        wait(&mut w, WORN_SETTLE_UNTOLD);
        assert_eq!(w.inventory.system_folder_builds(), looked);
    }

    #[test]
    fn other_parts_in_the_same_number_are_waited_for_anew() {
        let mut w = logged_in();
        wait(&mut w, WORN_SETTLE_UNTOLD);
        assert!(w.own_outfit_whole());
        // the hat goes and another comes: as many as before
        let hat = w.objects.index_of_uuid(&Uuid::from_u128(u128::from(HAT))).expect("hat");
        let hat = w.objects.get(hat).expect("hat");
        let avatar = w.objects.index_of_uuid(&w.agent_id).and_then(|i| w.objects.get(i)).expect("us");
        let other = crate::world::mirror::copy_of(hat, Uuid::from_u128(9400), 9400, avatar.key.local_id);
        let handle = w.main_region.expect("region");
        w.apply(aurora_net::NetEvent::ObjectsKilled {
            handle,
            local_ids: vec![HAT],
        });
        w.apply(aurora_net::NetEvent::ObjectUpdates {
            handle,
            objects: vec![other],
        });
        w.update_standins(WORN_STEP);
        assert!(!w.own_outfit_whole(), "what has only now come may not be all there");
        wait(&mut w, WORN_SETTLE_UNTOLD);
        assert!(w.own_outfit_whole());
    }

    #[test]
    fn another_outfit_listed_is_waited_for_anew() {
        use crate::world::inventory::{FetchState, Folder};
        let item = Uuid::from_u128(4242);
        let mut w = world_wearing(item);
        let ready = logged_in();
        w.login = ready.login;
        w.outfit = ready.outfit;
        let folder = Uuid::from_u128(11);
        let cof = Folder {
            info: aurora_net::inventory::InvFolder {
                id: folder,
                type_default: crate::world::outfit::FT_CURRENT_OUTFIT,
                ..Default::default()
            },
            children: Vec::new(),
            items: Vec::new(),
            state: FetchState::Fetched,
            library: false,
        };
        w.inventory.folders.insert(folder, cof);
        wait(&mut w, WORN_SETTLE_UNTOLD);
        assert!(w.own_outfit_whole());
        // the list now names what we wear: the same parts, another outfit
        let link = Uuid::from_u128(12);
        w.inventory.items.insert(
            link,
            aurora_net::inventory::InvItem {
                id: link,
                asset_id: item,
                asset_type: 24,
                inv_type: 6,
                ..Default::default()
            },
        );
        w.inventory.folders.get_mut(&folder).expect("cof").items.push(link);
        w.update_standins(WORN_STEP);
        assert!(!w.own_outfit_whole());
    }

    #[test]
    fn a_listed_object_not_yet_worn_is_waited_for() {
        use crate::world::inventory::{FetchState, Folder};
        let mut w = logged_in();
        let me = w.agent_id;
        w.apply(aurora_net::NetEvent::Appearance(aurora_net::AvatarAppearance {
            avatar_id: me,
            texture_entry: None,
            visual_params: vec![128; 253],
            cof_version: 1,
            appearance_version: 1,
            hover_height: 0.0,
            attachments: Vec::new(),
        }));
        wait(&mut w, WORN_SETTLE);
        assert!(w.own_outfit_whole(), "nothing listed");
        let (folder, link) = (Uuid::from_u128(11), Uuid::from_u128(12));
        w.inventory.folders.insert(
            folder,
            Folder {
                info: aurora_net::inventory::InvFolder {
                    id: folder,
                    type_default: crate::world::outfit::FT_CURRENT_OUTFIT,
                    ..Default::default()
                },
                children: Vec::new(),
                items: vec![link],
                state: FetchState::Fetched,
                library: false,
            },
        );
        // a link (asset type 24) to an object (inventory type 6) not worn
        w.inventory.items.insert(
            link,
            aurora_net::inventory::InvItem {
                thumbnail_known: false,
                id: link,
                parent: folder,
                name: "hair".into(),
                desc: String::new(),
                asset_type: 24,
                inv_type: 6,
                asset_id: Uuid::from_u128(200),
                flags: 0,
                favorite: false,
                favorite_known: false,
                creator: Uuid::nil(),
                created_at: 0,
                owner: me,
                group_mask: 0,
                everyone_mask: 0,
                next_owner_mask: 0,
                thumbnail: Uuid::nil(),
                base_mask: 0x7fff_ffff,
                owner_mask: 0x7fff_ffff,
                last_owner: Uuid::nil(),
                group_id: Uuid::nil(),
                group_owned: false,
                sale_type: 0,
                sale_price: 0,
            },
        );
        assert!(!w.own_outfit_whole());
        wait(&mut w, WORN_SETTLE_UNTOLD);
        assert!(w.own_outfit_whole(), "not waited for for ever");
    }

    #[test]
    fn no_more_than_the_limit_are_made() {
        let mut w = world();
        let region = w.main_region.expect("region");
        // placeholders: the limit counts entries, no need to draw them
        w.standins.list = (0..MAX_STANDINS as u32)
            .map(|slot| StandIn {
                number: slot + 1,
                id: Uuid::from_u128(u128::from(slot + 1)),
                slot,
                follows_teleport: false,
                agent: AgentState::default(),
                region,
                outfit: None,
                me: None,
                locked: None,
                hover: None,
                unsettled: false,
                arrival_wait: None,
                recheck: None,
                name: None,
                hidden: false,
                drawn: false,
                playing: Vec::new(),
                offset: None,
                view: None,
                sim: None,
                held: None,
                acting: None,
                shown_before: Vec::new(),
                stopped: None,
            })
            .collect();
        assert_eq!(w.new_standin(false), Err(Refusal::Full));
    }

    #[test]
    fn adopting_and_releasing_many_times_keeps_every_place_and_leaks_nothing() {
        let mut w = world();
        let ours = w.agent.position;
        let numbers: Vec<u32> = (0..MANY).map(|_| w.new_standin(false).expect("made")).collect();
        let objects = w.objects.iter().count();
        for cycle in 0..500 {
            let n = numbers[cycle * 7 % numbers.len()];
            w.adopt_standin(n).expect("adopted");
            w.drive_standin(&walk(), false, None, 0.02, true);
            w.update_standins(0.02);
            assert!(w.agent.position.is_finite());
            if cycle % 3 == 0 {
                w.release_standin();
            }
        }
        w.release_standin();
        assert_eq!(w.agent.position, ours);
        assert_eq!(w.objects.iter().count(), objects);
        for n in numbers {
            w.remove_standin(n).expect("removed");
        }
        assert_eq!(w.objects.iter().count(), 2, "our avatar and its hat");
    }

    #[test]
    fn a_teleport_releases_and_only_followers_come_along() {
        let mut w = world();
        let follower = w.new_standin(true).expect("made");
        let stayer = w.new_standin(false).expect("made");
        w.adopt_standin(follower).expect("adopted");
        w.teleporting = true;
        assert_eq!(w.update_standins(0.02), Some(Change::Released(follower)));
        w.update_standins(0.02);
        assert!(w.standin_list().iter().all(|s| !s.3), "none drawn on the way");
        // arrived elsewhere
        let home = w.main_region.expect("region");
        w.main_region = Some(home + 1);
        w.agent = AgentState::standing_at(Vec3::new(40.0, 40.0, 25.0), 0.0);
        w.teleporting = false;
        // (our avatar is drawn again under the new region)
        assert_eq!(w.update_standins(0.02), Some(Change::Resume(follower)));
        let drawn: Vec<bool> = w.standin_list().iter().map(|s| s.3).collect();
        assert_eq!(drawn, vec![true, false]);
        assert!(at(&w, follower).distance(Vec3::new(40.0, 40.0, 25.0)) < 6.0);
        assert_eq!(w.adopt_standin(stayer), Err(Refusal::NotHere));
        // back where it was left
        w.main_region = Some(home);
        w.update_standins(0.02);
        assert!(w.standin_list().iter().all(|s| s.3));
    }

    #[test]
    fn names_are_unique_and_find_their_standin() {
        let mut w = world();
        let a = w.new_standin(false).expect("made");
        let b = w.new_standin(false).expect("made");
        w.rename_standin(a, "Rose").expect("named");
        assert_eq!(w.find_standin("rose"), Some(a));
        assert_eq!(w.find_standin(&b.to_string()), Some(b));
        assert_eq!(w.rename_standin(b, "ROSE"), Err(Refusal::NameTaken));
        w.rename_standin(a, "rose").expect("its own name, another case");
        for bad in ["", "7", "two words", &"x".repeat(MAX_NAME + 1)] {
            assert_eq!(w.rename_standin(b, bad), Err(Refusal::BadName), "{bad:?}");
        }
        assert_eq!(w.find_standin("nobody"), None);
    }

    #[test]
    fn a_hidden_standin_keeps_its_place_and_is_revealed_there() {
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        let place = at(&w, n);
        w.adopt_standin(n).expect("adopted");
        w.set_standin_hidden(n, true).expect("hidden");
        assert_eq!(w.adopted_standin(), None, "released first");
        assert!(w.standin_tags().is_empty());
        w.update_standins(0.02);
        assert!(!w.standin_list()[0].3, "stays undrawn");
        w.adopt_standin(n).expect("a hidden one can be adopted");
        w.update_standins(0.02);
        assert!(w.standin_list()[0].3, "shown while adopted");
        assert!(w.standin_hidden(n), "and still marked hidden");
        w.release_standin();
        assert!(!w.standin_list()[0].3, "gone again once left");
        w.set_standin_hidden(n, false).expect("revealed");
        assert!(at(&w, n).distance(place) < 0.01);
    }

    #[test]
    fn a_hidden_follower_that_was_adopted_is_adopted_again_on_arrival() {
        let mut w = world();
        let n = w.new_standin(true).expect("made");
        w.set_standin_hidden(n, true).expect("hidden");
        w.adopt_standin(n).expect("adopted");
        w.teleporting = true;
        assert_eq!(w.update_standins(0.02), Some(Change::Released(n)));
        w.update_standins(0.02);
        let home = w.main_region.expect("region");
        w.main_region = Some(home + 1);
        w.teleporting = false;
        assert_eq!(w.update_standins(0.02), Some(Change::Resume(n)));
        w.adopt_standin(n).expect("adopted again");
        assert_eq!(
            w.standin_state(n),
            Some((false, Some(w.agent.position.distance(w.own_agent().position))))
        );
    }

    #[test]
    fn a_duplicate_stands_beside_its_source_with_a_name_of_its_own() {
        let mut w = world();
        let a = w.new_standin(true).expect("made");
        w.rename_standin(a, "Rose").expect("named");
        let b = w.duplicate_standin(a).expect("copied");
        let c = w.duplicate_standin(a).expect("copied again");
        assert_eq!(w.standin_name(b).as_deref(), Some("Rose-2"));
        assert_eq!(w.standin_name(c).as_deref(), Some("Rose-3"));
        assert!(w.standin_follows(b));
        assert!((at(&w, b).distance(at(&w, a)) - 1.0).abs() < 0.01);
        assert_eq!(w.duplicate_standin(99), Err(Refusal::NoSuchStandIn));
    }

    #[test]
    fn duplicates_keep_clear_of_every_standin() {
        let mut w = world();
        let a = w.new_standin(false).expect("made");
        let mut all = vec![a];
        for _ in 0..7 {
            let n = w.duplicate_standin(a).expect("copied");
            w.set_standin_hidden(n, true).expect("hidden ones count too");
            all.push(n);
        }
        for (i, one) in all.iter().enumerate() {
            for other in &all[i + 1..] {
                let place = |n| w.standin_place(n).expect("listed").truncate();
                let apart = place(*one).distance(place(*other));
                assert!(apart > CLEARANCE, "#{one} and #{other}: {apart} m");
            }
        }
    }

    #[test]
    fn kept_standins_come_back_in_their_region_and_are_reported() {
        let mut w = world();
        let home = w.main_region.expect("region");
        let rose = w.new_standin(true).expect("made");
        let other = w.new_standin(false).expect("made");
        w.rename_standin(rose, "Rose").expect("named");
        w.set_standin_hidden(other, true).expect("hidden");
        w.set_standin_view(rose, Some([0.5, 0.1, 2.0]));
        let kept = w.saved_standins();
        let text = serde_json::to_string(&kept).expect("serialised");

        // another session, starting in another region: the follower comes to
        // us, the other waits where it was
        let mut w = world();
        w.main_region = Some(home + 1);
        // frames pass while the list is read: nothing is reported from none
        w.standins_loading();
        w.update_standins(0.02);
        assert!(w.take_standin_arrival().is_none());
        w.restore_standins(serde_json::from_str(&text).expect("read back"), |_| Err(outfits::Unread::Lost));
        w.update_standins(0.02);
        let arrival = w.take_standin_arrival().expect("reported");
        assert_eq!((arrival.came, arrival.found), (vec![rose], vec![]));
        assert!(w.standin_here(rose) && !w.standin_here(other));
        let near = w.standin_place(rose).expect("listed");
        assert!(near.truncate().distance(w.own_agent().position.truncate()) < 3.0, "beside us");
        assert_eq!(w.find_standin("rose"), Some(rose));
        assert_eq!(w.standin_view(rose), Some([0.5, 0.1, 2.0]));
        // going there finds the one that stayed, and the follower comes too
        w.teleporting = true;
        w.update_standins(0.02);
        w.main_region = Some(home);
        w.teleporting = false;
        w.update_standins(0.02);
        let arrival = w.take_standin_arrival().expect("reported");
        assert_eq!((arrival.came, arrival.found), (vec![rose], vec![other]));
        assert_eq!(w.new_standin(false), Ok(other + 1), "numbers go on");
    }

    #[test]
    fn a_kept_outfit_comes_back_as_it_was_taken() {
        let base = std::env::temp_dir().join(format!("standin-outfits-{}", Uuid::new_v4()));
        let (folder, cache) = (base.join("agni.outfits"), base.join("cache"));
        let mut w = world();
        let me = w.agent_id;
        let bake = Uuid::from_u128(0xBA4E_BA4E_BA4E_BA4E_BA4E_BA4E_BA4E_BA4E);
        w.appearances.insert(me, appearance(vec![1, 2, 3]));
        let n = w.new_standin(false).expect("made");
        let twin = w.duplicate_standin(n).expect("duplicated");
        w.set_standin_hover(n, 0.25).expect("set");
        assert_eq!(w.standin_outfits().len(), 1, "a duplicate shares it");
        // (give it a bake the cache holds)
        let index = w.standins.position_of(n).expect("listed");
        let shared = w.standins.list[index].outfit.take().expect("dressed");
        let twin_index = w.standins.position_of(twin).expect("listed");
        w.standins.list[twin_index].outfit = None;
        let mut outfit = Arc::into_inner(shared).expect("only here");
        outfit.bakes[8] = Some(bake);
        let outfit = Arc::new(outfit);
        w.standins.list[index].outfit = Some(outfit.clone());
        w.standins.list[twin_index].outfit = Some(outfit.clone());
        let file = crate::cache::path(&cache, "tex", &bake, "j2c");
        std::fs::create_dir_all(file.parent().expect("folder")).expect("made");
        std::fs::write(&file, b"baked").expect("written");

        let mut keeper = outfits::Keeper::default();
        keeper.keep(&folder, &cache, &w.standin_outfits());
        let text = serde_json::to_string(&w.saved_standins()).expect("serialised");
        // the cache is emptied, and we have since changed
        std::fs::remove_dir_all(&cache).expect("emptied");
        let mut next = world();
        next.appearances.insert(me, appearance(vec![9, 9]));
        let mut keeper = outfits::Keeper::default();
        let lost = next.restore_standins(serde_json::from_str(&text).expect("read back"), |id| {
            keeper.read(&folder, &cache, id)
        });
        next.update_standins(0.02);
        assert!(lost.is_empty());
        let id = next.standin_id(n).expect("listed");
        assert_eq!(next.visual_params(&id), Some(&[1u8, 2, 3][..]), "its shape, not ours");
        assert_eq!(next.standin_bake(&id, 8), Some(Some(bake)));
        assert_eq!(next.standin_hover_height(n), Some(0.25));
        assert_eq!(worn_by(&next, n), 1, "the hat");
        assert_eq!(std::fs::read(&file).expect("put back"), b"baked");

        // the folder goes with the last stand-in that wears it
        let dir = folder.join(outfit.id.to_string());
        next.remove_standin(n).expect("removed");
        keeper.forget(&folder, &next.saved_standins());
        assert!(dir.exists(), "the twin still wears it");
        next.remove_standin(twin).expect("removed");
        keeper.forget(&folder, &next.saved_standins());
        assert!(!dir.exists());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_lost_or_damaged_outfit_is_told_of_and_ours_is_worn() {
        let base = std::env::temp_dir().join(format!("standin-outfits-{}", Uuid::new_v4()));
        let (folder, cache) = (base.join("agni.outfits"), base.join("cache"));
        let mut w = world();
        let me = w.agent_id;
        let n = w.new_standin(false).expect("made");
        let id = w.standin_outfits()[0].id;
        let mut keeper = outfits::Keeper::default();
        keeper.keep(&folder, &cache, &w.standin_outfits());
        let kept = w.saved_standins();
        let file = folder.join(id.to_string()).join("outfit.json");
        std::fs::write(&file, "{ truncated").expect("damaged");
        let mut next = world();
        next.appearances.insert(me, appearance(vec![9, 9]));
        let mut keeper = outfits::Keeper::default();
        let lost = next.restore_standins(kept, |id| keeper.read(&folder, &cache, id));
        assert_eq!(lost, [(n, outfits::Unread::Lost)]);
        next.update_standins(0.02);
        assert_eq!(next.visual_params(&next.standin_id(n).expect("listed")), Some(&[9u8, 9][..]));
        // the damaged file stays for a human, whatever is removed
        next.remove_standin(n).expect("removed");
        keeper.forget(&folder, &next.saved_standins());
        assert!(file.with_extension("bad").exists());
        let _ = std::fs::remove_dir_all(base);
    }

    fn seals(n: u8) -> store::Seals {
        store::Seals {
            key: key(n),
            kept: true,
            other: None,
            other_open: || false,
        }
    }

    fn write_list(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().expect("folder")).expect("made");
        std::fs::write(path, text).expect("list");
    }

    const BAKE: Uuid = Uuid::from_u128(0x5EA1_BA4E_5EA1_BA4E_5EA1_BA4E_5EA1_BA4E);

    fn key(n: u8) -> aurora_assets::sealed::Key {
        aurora_assets::sealed::Key::from_bytes([n; 32])
    }

    /// A made-up account's stand-in of one bake, its outfit written with
    /// `keeper`: (accounts folder, list file, outfit file, outfit id, list).
    fn kept_on_disk(keeper: &mut outfits::Keeper) -> (PathBuf, PathBuf, PathBuf, Uuid, store::Saved) {
        let accounts = std::env::temp_dir().join(format!("standin-seal-{}", Uuid::new_v4()));
        let list = store::path(&accounts.join("account"), "agni");
        let folder = outfits::folder(&list);
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        let index = w.standins.position_of(n).expect("listed");
        let mut outfit = Arc::into_inner(w.standins.list[index].outfit.take().expect("dressed")).expect("only here");
        outfit.bakes[8] = Some(BAKE);
        w.standins.list[index].outfit = Some(Arc::new(outfit));
        let id = w.standin_outfits()[0].id;
        keeper.keep(&folder, &accounts.join("cache"), &w.standin_outfits());
        let file = folder.join(id.to_string()).join("outfit.json");
        (accounts, list, file, id, w.saved_standins())
    }

    /// The same, but the file as earlier builds wrote it: plain, list 4.
    fn plain_on_disk() -> (PathBuf, PathBuf, PathBuf, Uuid) {
        let (accounts, list, file, id, mut saved) = kept_on_disk(&mut outfits::Keeper::with(key(1), true));
        let sealed = std::fs::read(&file).expect("written");
        std::fs::write(&file, key(1).open(sealed).expect("opens")).expect("plain");
        saved.version = 4;
        write_list(&list, &serde_json::to_string(&saved).expect("text"));
        (accounts, list, file, id)
    }

    fn holds(path: &Path, id: Uuid) -> bool {
        let bytes = std::fs::read(path).expect("there");
        let needle = id.to_string();
        bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
    }

    fn version_of(list: &Path) -> u32 {
        store::read(list, &seals(1)).expect("reads").version
    }

    #[test]
    fn a_written_outfit_holds_no_id_and_reads_back() {
        let mut keeper = outfits::Keeper::with(key(1), true);
        let (accounts, _, file, id, _) = kept_on_disk(&mut keeper);
        assert!(!holds(&file, BAKE) && !holds(&file, id));
        let beside = std::fs::read_dir(file.parent().expect("folder")).expect("read").count();
        assert_eq!(beside, 1, "no temporary file left");
        let folder = file.parent().and_then(Path::parent).expect("folder");
        let read = outfits::Keeper::with(key(1), true).read(folder, &accounts.join("cache"), id);
        assert_eq!(read.expect("reads").bakes[8], Some(BAKE));
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn a_plain_outfit_opens_once_and_is_sealed() {
        let (accounts, _, file, id) = plain_on_disk();
        assert!(holds(&file, BAKE));
        let folder = file.parent().and_then(Path::parent).expect("folder");
        let mut keeper = outfits::Keeper::with(key(1), true);
        assert!(keeper.read(folder, &accounts.join("cache"), id).is_ok());
        assert!(!holds(&file, BAKE));
        assert!(keeper.read(folder, &accounts.join("cache"), id).is_ok());
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn without_a_kept_key_nothing_is_written_and_a_plain_file_stays() {
        let (accounts, list, file, id) = plain_on_disk();
        let before = std::fs::read(&file).expect("there");
        outfits::seal_all(&accounts, &store::Seals { kept: false, ..seals(2) }, false);
        let folder = file.parent().and_then(Path::parent).expect("folder");
        assert!(
            outfits::Keeper::with(key(2), false)
                .read(folder, &accounts.join("cache"), id)
                .is_ok()
        );
        assert_eq!(std::fs::read(&file).expect("there"), before);
        assert_eq!(version_of(&list), 4);
        let (other, _, unwritten, ..) = kept_on_disk(&mut outfits::Keeper::with(key(2), false));
        assert!(!unwritten.exists());
        let _ = std::fs::remove_dir_all(accounts);
        let _ = std::fs::remove_dir_all(other);
    }

    #[test]
    fn an_outfit_sealed_under_another_key_is_kept_until_that_key_is_back() {
        let (accounts, _, file, id, saved) = kept_on_disk(&mut outfits::Keeper::with(key(1), true));
        let (folder, cache) = (file.parent().and_then(Path::parent).expect("folder"), accounts.join("cache"));
        let before = std::fs::read(&file).expect("there");
        let mut wrong = outfits::Keeper::with(key(2), true);
        let mut next = world();
        let n = saved.standins[0].number;
        let unread = next.restore_standins(saved, |id| wrong.read(folder, &cache, id));
        assert_eq!(unread, [(n, outfits::Unread::Locked)]);
        next.update_standins(0.02);
        assert_eq!(next.saved_standins().standins[0].outfit, Some(id), "still named");
        assert!(next.standin_outfits().is_empty(), "what it has on meanwhile is not written");
        wrong.keep(folder, &cache, &next.standin_outfits());
        wrong.forget(folder, &next.saved_standins());
        assert_eq!(std::fs::read(&file).expect("there"), before);
        let mut right = outfits::Keeper::with(key(1), true);
        let mut later = world();
        assert!(
            later
                .restore_standins(next.saved_standins(), |id| right.read(folder, &cache, id))
                .is_empty()
        );
        // dressed anew, it lets go of the one that would not open
        let mut again = world();
        let mut wrong = outfits::Keeper::with(key(2), true);
        again.restore_standins(next.saved_standins(), |id| wrong.read(folder, &cache, id));
        again.update_standins(0.02);
        again.dress_standin_as_me(n).expect("dressed");
        assert_ne!(again.saved_standins().standins[0].outfit, Some(id));
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn the_pass_bumps_each_list_before_sealing_and_may_run_twice() {
        let (accounts, list, file, id) = plain_on_disk();
        let older = std::fs::read(&list).expect("list");
        let (bad, tmp) = (file.with_extension("bad"), file.with_extension("tmp"));
        std::fs::copy(&file, &bad).expect("copied");
        std::fs::copy(&file, &tmp).expect("copied");
        // the list cannot be converted: nothing is sealed, by the pass or a read
        store::cut::after(Some(0));
        let before = std::fs::read(&file).expect("there");
        outfits::seal_all(&accounts, &seals(1), false);
        let folder = file.parent().and_then(Path::parent).expect("folder");
        assert!(
            outfits::Keeper::with(key(1), true)
                .read(folder, &accounts.join("cache"), id)
                .is_ok()
        );
        assert_eq!(std::fs::read(&file).expect("there"), before);
        store::cut::after(None);
        outfits::seal_all(&accounts, &seals(1), false);
        assert_eq!(version_of(&list), store::VERSION);
        assert_eq!(std::fs::read(list.with_extension("v4")).expect("kept"), older);
        for path in [&file, &bad, &tmp] {
            assert!(!holds(path, BAKE), "{path:?}");
        }
        let sealed = std::fs::read(&file).expect("there");
        outfits::seal_all(&accounts, &seals(1), false);
        assert_eq!(std::fs::read(&file).expect("there"), sealed);
        assert!(
            outfits::Keeper::with(key(1), true)
                .read(folder, &accounts.join("cache"), id)
                .is_ok()
        );
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn an_older_list_waits_while_another_viewer_is_open() {
        let (accounts, list, file, _) = plain_on_disk();
        let logs = accounts.join("logs");
        std::fs::create_dir_all(&logs).expect("made");
        let own = logs.join("aurora-mine.log");
        let _mine = held_log(&own);
        let own = [own];
        let open = |demo| crate::logging::other_log_held(&logs, &own, demo);
        // our own log, and one nobody holds, are no other viewer
        drop(std::fs::File::create(logs.join("aurora-gone.log")).expect("made"));
        assert!(!open(false));
        assert!(!store::must_wait(&list, open(false)));

        // nor is one some program only reads
        let _reader = std::fs::File::open(logs.join("aurora-gone.log")).expect("opened");
        assert!(!open(false));

        let other = held_log(&logs.join("aurora-other.log"));
        assert!(open(false) && !open(true), "a demo counts demos only");
        assert!(store::must_wait(&list, open(false)));
        let before = (std::fs::read(&list).expect("list"), std::fs::read(&file).expect("outfit"));
        outfits::seal_all(&accounts, &seals(1), open(false));
        assert_eq!((std::fs::read(&list).expect("list"), std::fs::read(&file).expect("outfit")), before);
        assert!(!list.with_extension("v4").exists());

        // closed: converted
        drop(other);
        outfits::seal_all(&accounts, &seals(1), open(false));
        assert_eq!(version_of(&list), store::VERSION);
        assert!(!holds(&file, BAKE));
        // one of this version is read whatever else is open
        assert!(!store::must_wait(&list, true));
        let _ = std::fs::remove_dir_all(accounts);
    }

    /// A log held open as a running viewer holds its own.
    fn held_log(path: &std::path::Path) -> std::fs::File {
        let file = std::fs::File::create(path).expect("made");
        #[cfg(unix)]
        file.try_lock_shared().expect("locked");
        file
    }

    #[test]
    fn the_pass_leaves_the_folder_of_a_newer_list() {
        let (accounts, list, file, _) = plain_on_disk();
        write_list(&list, r#"{"version":99}"#);
        outfits::seal_all(&accounts, &seals(1), false);
        assert!(holds(&file, BAKE));
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn one_sealed_under_the_other_place_of_the_key_opens_and_takes_this_one() {
        let (accounts, _, file, id, _) = kept_on_disk(&mut outfits::Keeper::with(key(1), true));
        let (folder, cache) = (file.parent().and_then(Path::parent).expect("folder"), accounts.join("cache"));
        // and a bake copied then, under that key's name
        let kept = file.parent().expect("outfit").join("tex");
        std::fs::create_dir_all(&kept).expect("made");
        let pixels = key(1).seal(b"made up pixels").expect("sealed");
        std::fs::write(kept.join(format!("{}.j2c", key(1).names().name(&BAKE))), pixels).expect("written");
        let mut keeper = outfits::Keeper::with(key(2), true).also_trying(key(1));
        assert!(keeper.read(folder, &cache, id).is_ok());
        let back = std::fs::read(crate::cache::path(&cache, "tex", &BAKE, "j2c")).expect("put back");
        assert_eq!(key(2).open(back).expect("under this key"), b"made up pixels");
        assert!(outfits::Keeper::with(key(2), true).read(folder, &cache, id).is_ok());
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn the_list_names_only_outfits_on_disk_and_their_folders_stay() {
        let (accounts, _, file, id) = plain_on_disk();
        let (folder, cache) = (file.parent().and_then(Path::parent).expect("folder"), accounts.join("cache"));
        let mut keeper = outfits::Keeper::with(key(2), false);
        let mut w = world();
        let mut saved = w.saved_standins();
        saved.standins = store::read(&accounts.join("account/standins/agni.json"), &seals(1))
            .expect("list")
            .standins;
        let n = saved.standins[0].number;
        assert!(w.restore_standins(saved, |id| keeper.read(folder, &cache, id)).is_empty());
        keeper.name(&mut w.saved_standins());
        w.update_standins(0.02);
        // dressed anew with no kept key: the list goes on naming the old one
        w.dress_standin_as_me(n).expect("dressed");
        assert!(!keeper.keep(folder, &cache, &w.standin_outfits()));
        let mut list = w.saved_standins();
        keeper.name(&mut list);
        assert_eq!(list.standins[0].outfit, Some(id));
        keeper.forget(folder, &list);
        assert!(file.exists());
        // a duplicate of it names what it names
        w.duplicate_standin(n).expect("duplicated");
        let mut list = w.saved_standins();
        keeper.name(&mut list);
        assert!(list.standins.iter().all(|s| s.outfit == Some(id)));
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn the_last_save_tries_a_failed_outfit_without_waiting() {
        let (accounts, _, file, id, _) = kept_on_disk(&mut outfits::Keeper::with(key(1), true));
        let (folder, cache) = (file.parent().and_then(Path::parent).expect("folder"), accounts.join("cache"));
        let worn = [outfits::Keeper::with(key(1), true).read(folder, &cache, id).expect("read")];
        // a file where the folder should be: the write fails
        let blocked = accounts.join("blocked");
        std::fs::write(&blocked, b"").expect("blocked");
        let mut keeper = outfits::Keeper::with(key(1), true);
        keeper.keep(&blocked, &cache, &worn);
        std::fs::remove_file(&blocked).expect("unblocked");
        keeper.keep(&blocked, &cache, &worn);
        assert!(!blocked.exists(), "waits before trying again");
        assert!(keeper.try_again());
        keeper.keep(&blocked, &cache, &worn);
        assert!(blocked.join(id.to_string()).is_dir());
        assert!(!keeper.try_again());
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn a_duplicate_of_one_that_does_not_open_shares_its_outfit_and_keeps_it() {
        let (accounts, _, file, id, saved) = kept_on_disk(&mut outfits::Keeper::with(key(1), true));
        let (folder, cache) = (file.parent().and_then(Path::parent).expect("folder"), accounts.join("cache"));
        let n = saved.standins[0].number;
        let mut wrong = outfits::Keeper::with(key(2), true);
        let mut w = world();
        w.restore_standins(saved, |id| wrong.read(folder, &cache, id));
        w.update_standins(0.02);
        let copy = w.duplicate_standin(n).expect("duplicated");
        let list = w.saved_standins();
        assert!(list.standins.iter().all(|s| s.outfit == Some(id)));
        // one of the two goes: the other still names the folder
        w.remove_standin(copy).expect("removed");
        let mut right = outfits::Keeper::with(key(1), true);
        assert!(right.read(folder, &cache, id).is_ok());
        right.forget(folder, &w.saved_standins());
        assert!(file.exists());
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn a_placed_copy_is_never_one_to_edit() {
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        let index = w.standins.position_of(n).expect("listed");
        let outfit = w.standins.list[index].outfit.take().expect("dressed");
        let mut written = serde_json::to_value(&*outfit).expect("value");
        for part in written["parts"].as_array_mut().expect("parts") {
            part["update"]["update_flags"] = u32::MAX.into();
        }
        let outfit: Outfit = serde_json::from_value(written).expect("outfit");
        w.undraw_standin(index);
        w.standins.list[index].outfit = Some(Arc::new(outfit));
        assert!(w.draw_standin(index));
        let copies: Vec<_> = w.objects.iter().filter(|(_, o)| o.is_client_preview()).collect();
        assert!(!copies.is_empty());
        assert!(copies.iter().all(|(_, o)| o.is_display_copy() && o.update_flags == 0));
    }

    fn worn_by(w: &World, number: u32) -> usize {
        let id = w.standin_id(number).expect("listed");
        let idx = w.objects.index_of_uuid(&id).expect("drawn");
        w.objects.children_of(&w.objects.get(idx).expect("object").key).len()
    }

    pub(super) fn appearance(values: Vec<u8>) -> (aurora_net::AvatarAppearance, u64) {
        (
            aurora_net::AvatarAppearance {
                avatar_id: Uuid::nil(),
                texture_entry: None,
                visual_params: values,
                cof_version: 1,
                appearance_version: 1,
                hover_height: 0.0,
                attachments: Vec::new(),
            },
            1,
        )
    }

    #[test]
    fn each_standin_keeps_what_it_was_dressed_in() {
        let mut w = world();
        let me = w.agent_id;
        w.appearances.insert(me, appearance(vec![1, 2, 3]));
        let region = w.main_region.expect("region");
        let own = w.objects.index_of_uuid(&me).expect("us");
        let hat = w.objects.index_of_uuid(&Uuid::from_u128(u128::from(HAT))).expect("hat");
        let hat_key = w.objects.get(hat).expect("hat").key;
        w.gltf_overrides.insert(hat_key, Arc::from(Vec::new()));
        let first = w.new_standin(false).expect("made");
        assert_eq!(worn_by(&w, first), 1, "the hat");
        assert!(w.gltf_overrides.keys().any(|k| k.region == PREVIEW_REGION), "override copied");
        // we put on a glove and change our shape
        let mut glove = super::super::mirror::copy_of(
            w.objects.get(hat).expect("hat"),
            // (an id like a real one: small ones can meet under the xor)
            Uuid::from_u128(0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C834),
            70_002,
            0,
        );
        glove.parent_id = w.objects.get(own).expect("us").key.local_id;
        glove.state = 3 << 4;
        w.apply(aurora_net::NetEvent::ObjectUpdates {
            handle: region,
            objects: vec![glove],
        });
        w.appearances.insert(me, appearance(vec![9, 9]));
        for _ in 0..10 {
            w.update_standins(0.2);
        }
        let id = w.standin_id(first).expect("listed");
        assert_eq!(worn_by(&w, first), 1, "the prior one keeps its outfit");
        assert_eq!(w.visual_params(&id), Some(&[1u8, 2, 3][..]), "and its shape");
        // a new one is dressed as we are now
        let second = w.new_standin(false).expect("made");
        assert_eq!(worn_by(&w, second), 2, "hat and glove");
        let other = w.standin_id(second).expect("listed");
        assert_eq!(w.visual_params(&other), Some(&[9u8, 9][..]));
        assert_eq!(w.visual_params(&id), Some(&[1u8, 2, 3][..]), "still");
        // new while one is adopted: dressed as it is, not as we are
        w.adopt_standin(first).expect("adopted");
        let third = w.new_standin(false).expect("made");
        assert_eq!(worn_by(&w, third), 1);
        assert_eq!(w.visual_params(&w.standin_id(third).expect("listed")), Some(&[1u8, 2, 3][..]));
        w.release_standin();
        // a duplicate is dressed as its source
        let copy = w.duplicate_standin(first).expect("duplicated");
        assert_eq!(worn_by(&w, copy), 1);
        let copy_second = w.duplicate_standin(second).expect("duplicated");
        assert_eq!(worn_by(&w, copy_second), 2);
        // "dress as me" brings one up to date
        w.dress_standin_as_me(first).expect("dressed");
        assert_eq!(worn_by(&w, first), 2);
        assert_eq!(w.visual_params(&id), Some(&[9u8, 9][..]));
        assert_eq!(worn_by(&w, third), 1, "the others are left");
    }

    #[test]
    fn our_global_place_does_not_follow_the_standin() {
        let mut w = world();
        let ours = w.agent_global();
        let n = w.new_standin(false).expect("made");
        w.adopt_standin(n).expect("adopted");
        for _ in 0..30 {
            w.drive_standin(&walk(), false, None, 0.033, true);
        }
        assert_eq!(w.agent_global(), ours);
    }

    #[test]
    fn a_standin_stands_on_the_floor_given() {
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        let half = w.standin_half(n);
        assert_eq!(w.unsettled_standins().len(), 1);
        w.settle_standin(n, Some(30.0));
        assert!((at(&w, n).z - (30.0 + half)).abs() < 0.01);
        assert!(w.unsettled_standins().is_empty());
        w.adopt_standin(n).expect("adopted");
        for _ in 0..30 {
            w.drive_standin(&walk(), false, Some(30.0), 0.033, true);
        }
        assert!((w.agent.position.z - (30.0 + half)).abs() < 0.01, "walks on it");
        for _ in 0..90 {
            w.drive_standin(&walk(), false, Some(20.0), 0.033, true);
        }
        assert!((w.agent.position.z - (20.0 + half)).abs() < 0.01, "falls off its edge");
    }

    #[test]
    fn a_follower_waits_for_the_new_land_before_it_is_put_down() {
        let mut w = world();
        let follower = w.new_standin(true).expect("made");
        w.settle_standin(follower, None);
        w.teleporting = true;
        w.update_standins(0.02);
        w.update_standins(0.02);
        let there = w.main_region.expect("region") + 1;
        w.ensure_region(there, (256, 256));
        w.main_region = Some(there);
        w.agent = AgentState::standing_at(Vec3::new(40.0, 40.0, 25.0), 0.0);
        w.teleporting = false;
        w.update_standins(0.02);
        assert!(w.unsettled_standins().is_empty(), "just arrived");
        for _ in 0..40 {
            w.update_standins(0.1);
        }
        assert!(w.unsettled_standins().is_empty(), "the land has not come: its height is a 0");
        // (the test's regions share one place: whichever is found must know it)
        for region in w.regions.values_mut() {
            region.heightmap.patch_received.fill(true);
        }
        let position = w.agent.position;
        assert!(w.terrain_known(position));
        assert_eq!(w.unsettled_standins().len(), 1, "now it can stand on it");
        w.settle_standin(follower, Some(25.0));
        assert!(w.unsettled_standins().is_empty());
    }

    #[test]
    fn a_floor_that_loads_late_lifts_a_follower_but_never_lowers_it() {
        let mut w = world();
        let n = w.new_standin(true).expect("made");
        let half = w.standin_half(n);
        w.standins.list[0].arrival_wait = Some(0.0);
        // (the land, a little below where it was brought to)
        w.settle_standin(n, Some(23.2));
        assert!((at(&w, n).z - (23.2 + half)).abs() < 0.01, "on the ground first");
        assert!(w.rechecks_due().is_empty(), "not at once");
        w.update_standins(1.1);
        let due = w.rechecks_due();
        assert_eq!(due.len(), 1);
        assert!(due[0].1.z > 20.0, "it looks from where it was brought to");
        w.recheck_standin(n, Some(24.0));
        assert!((at(&w, n).z - (24.0 + half)).abs() < 0.01, "lifted onto the platform");
        assert!(w.rechecks_due().is_empty());
        w.update_standins(1.1);
        w.recheck_standin(n, Some(2.0));
        assert!((at(&w, n).z - (24.0 + half)).abs() < 0.01, "not lowered");
        for _ in 0..40 {
            w.update_standins(1.0);
        }
        assert!(w.rechecks_due().is_empty(), "it stops looking");
    }

    #[test]
    fn a_standins_root_stands_half_its_own_height_above_the_floor() {
        let mut w = world();
        let me = w.agent_id;
        let own = w.objects.index_of_uuid(&me).expect("us");
        w.objects.get_mut(own).expect("us").scale.z = 1.6;
        let short = w.new_standin(false).expect("made");
        assert!((w.standin_half(short) - 0.8).abs() < 1e-4);
        w.settle_standin(short, Some(10.0));
        assert!((at(&w, short).z - 10.8).abs() < 0.01);
        // we grow; it keeps its height until it is dressed as we are
        w.objects.get_mut(own).expect("us").scale.z = 2.2;
        let tall = w.new_standin(false).expect("made");
        assert!((w.standin_half(tall) - 1.1).abs() < 1e-4);
        assert!((w.standin_half(short) - 0.8).abs() < 1e-4);
        w.dress_standin_as_me(short).expect("dressed");
        assert!((w.standin_half(short) - 1.1).abs() < 1e-4);
        assert!((at(&w, short).z - 11.1).abs() < 0.01, "it rose with its body: feet on the floor");
        let id = w.standin_id(short).expect("listed");
        assert!((w.standin_floor(&id).expect("listed").z - 10.0).abs() < 0.01);
        // adopted, the same
        w.adopt_standin(tall).expect("adopted");
        w.objects.get_mut(own).expect("us").scale.z = 1.6;
        let before = w.agent.position.z;
        w.dress_standin_as_me(tall).expect("dressed");
        assert!((w.agent.position.z - (before - 0.3)).abs() < 0.01);
    }

    #[test]
    fn a_standin_has_a_hover_height_of_its_own() {
        let mut w = world();
        let a = w.new_standin(false).expect("made");
        let b = w.new_standin(false).expect("made");
        let (ida, idb) = (w.standin_id(a).expect("listed"), w.standin_id(b).expect("listed"));
        let ours = w.appearance_hover(&ida);
        w.set_standin_hover(a, 0.4).expect("set");
        assert!((w.appearance_hover(&ida) - 0.4).abs() < 1e-6);
        assert!((w.appearance_hover(&idb) - ours).abs() < 1e-6, "the other keeps its own");
        w.set_standin_hover(a, 99.0).expect("set");
        assert!(w.standin_hover_height(a).expect("a") <= super::super::hover_height::MAX);
    }

    #[test]
    fn a_follower_begins_at_our_height_and_waits_rather_than_drop_through_a_missing_floor() {
        let mut w = world();
        let follower = w.new_standin(true).expect("made");
        w.settle_standin(follower, Some(5.0));
        assert!(at(&w, follower).z < 7.0);
        w.teleporting = true;
        w.update_standins(0.02);
        w.update_standins(0.02);
        let there = w.main_region.expect("region") + 1;
        w.ensure_region(there, (256, 256));
        w.main_region = Some(there);
        w.agent = AgentState::standing_at(Vec3::new(40.0, 40.0, 25.0), 0.0);
        w.teleporting = false;
        w.update_standins(0.02);
        assert!((at(&w, follower).z - 25.0).abs() < 0.01, "at our height, not where it stood before");
        for _ in 0..40 {
            w.update_standins(0.1);
        }
        for region in w.regions.values_mut() {
            region.heightmap.patch_received.fill(true);
        }
        assert_eq!(w.unsettled_standins().len(), 1);
        // only the land is known, far below the platform we stand on
        w.settle_standin(follower, Some(2.0));
        assert!(
            (at(&w, follower).z - 25.0).abs() < 0.01,
            "it does not drop to land under the platform"
        );
        // the platform comes: it stands on it
        let half = w.standin_half(follower);
        w.recheck_standin(follower, Some(25.0 - half));
        assert!((at(&w, follower).z - 25.0).abs() < 0.01);
    }

    #[test]
    fn a_double_click_moves_the_adopted_standin_and_us_not() {
        let mut w = world();
        let ours = w.agent_global();
        let n = w.new_standin(false).expect("made");
        w.adopt_standin(n).expect("adopted");
        let half = w.standin_half(n);
        w.move_adopted_standin(Vec3::new(60.0, 70.0, 22.0));
        assert!(w.agent.position.distance(Vec3::new(60.0, 70.0, 22.0 + half)) < 0.01);
        w.update_standins(0.02);
        assert_eq!(w.agent_global(), ours);
    }

    #[test]
    fn nothing_is_made_before_we_have_arrived() {
        let mut w = world();
        w.movement_complete = false;
        assert_eq!(w.new_standin(false), Err(Refusal::NotReady));
    }

    #[test]
    fn reset_pose_clears_what_was_shown_only_when_it_puts_the_stand_in_back() {
        let mut w = world();
        let number = w.new_standin(false).expect("made");
        let id = w.standin_id(number).expect("listed");
        w.adopt_standin(number).expect("adopted");
        let dance = Uuid::from_u128(77);
        assert!(w.standin_act(dance, true));
        w.set_standin_held(&id, Some(a_pose()));
        // away: nothing is changed, and the history stays
        let index = w.standins.position_of(number).expect("listed");
        w.standins.list[index].drawn = false;
        assert!(!w.reset_standin_pose(&id));
        assert!(w.standin_sources(&id).contains(&Source::Animation(dance)));
        assert!(w.standin_held(&id).is_some());
        w.standins.list[index].drawn = true;
        assert!(w.reset_standin_pose(&id));
        assert!(w.standin_sources(&id).is_empty(), "{:?}", w.standin_sources(&id));
        assert!(w.standin_held(&id).is_none() && w.standin_acting(&id).is_none());
        assert!(!w.avatar_poses.contains_key(&id), "the old picture cannot be taken");
        assert!(!w.standin_settled(&id));
    }

    fn a_pose() -> held::HeldPose {
        held::HeldPose {
            joints: vec![held::HeldJoint {
                locked: false,
                from: None,
                name: "mHead".into(),
                rotation: [0.0, 0.0, 0.0, 1.0],
                offset: [0.0; 3],
                scale: [1.0; 3],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_cleared_pose_of_unknown_rights_leaves_nothing_behind() {
        let mut w = world();
        w.new_standin(false).expect("made");
        let id = w.standins.list[0].id;
        w.set_standin_held(&id, Some(a_pose()));
        w.avatar_poses.insert(id, vec![glam::Mat4::IDENTITY]);
        assert!(w.set_standin_held(&id, None));
        assert!(w.standin_sources(&id).is_empty(), "{:?}", w.standin_sources(&id));
        assert!(!w.avatar_poses.contains_key(&id), "what it held cannot be taken again");
        assert!(!w.standin_settled(&id));
        // one held anew has only the rights it was read with
        let mut anew = a_pose();
        anew.rights = held::Rights::Free;
        w.set_standin_held(&id, Some(anew));
        assert_eq!(w.standin_sources(&id), [Source::Pose(held::Rights::Free)]);
        assert!(!w.set_standin_held(&id, None));
        // a refused one is remembered
        let mut refused = a_pose();
        refused.rights = held::Rights::Refused("made up".into());
        let source = Source::Pose(refused.rights.clone());
        w.set_standin_held(&id, Some(refused));
        assert!(!w.set_standin_held(&id, None));
        assert!(w.standin_sources(&id).contains(&source));
    }

    #[test]
    fn none_is_made_while_the_kept_ones_are_read() {
        let mut w = world();
        w.standins_loading();
        assert_eq!(w.new_standin(false), Err(Refusal::Loading));
        w.restore_standins(Saved::default(), |_| Err(outfits::Unread::Lost));
        assert!(w.new_standin(false).is_ok());
    }

    #[test]
    fn a_held_pose_is_copied_and_kept_with_the_standin() {
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        let id = w.standins.list[0].id;
        w.set_standin_held(&id, Some(a_pose()));
        let copy = w.duplicate_standin(n).expect("copied");
        let copy = w.standin_id(copy).expect("listed");
        assert_eq!(w.standin_held(&copy).as_deref(), Some(&a_pose()));
        let text = serde_json::to_string(&w.saved_standins()).expect("written");
        let mut next = world();
        next.restore_standins(serde_json::from_str(&text).expect("read back"), |_| Err(outfits::Unread::Lost));
        assert_eq!(next.standin_held(&id).as_deref(), Some(&a_pose()));
        next.set_standin_held(&id, None);
        assert_eq!(next.standin_held(&id), None);
    }

    #[test]
    fn a_held_pose_waits_while_the_standin_walks() {
        let mut w = world();
        let n = w.new_standin(false).expect("made");
        let id = w.standins.list[0].id;
        w.set_standin_held(&id, Some(a_pose()));
        w.adopt_standin(n).expect("adopted");
        for _ in 0..30 {
            w.drive_standin(&walk(), false, None, 0.033, true);
            w.update_standins(0.033);
        }
        assert!(w.standin_moving(&id));
        w.release_standin();
        assert!(!w.standin_moving(&id));
    }

    #[test]
    fn the_adopted_standin_plays_an_animation_while_it_stands() {
        let mut w = world();
        let dance = Uuid::from_u128(77);
        assert!(!w.standin_act(dance, true), "none adopted");
        let n = w.new_standin(false).expect("made");
        w.adopt_standin(n).expect("adopted");
        let playing = |w: &World| w.standins.list[0].playing.iter().map(|a| a.id).collect::<Vec<_>>();
        let stand = w.standins.list[0].playing[0];
        assert!(w.standin_act(dance, true));
        assert_eq!(playing(&w), [ANIM_STAND, dance]);
        assert!(!w.standin_act(Uuid::from_u128(78), false));
        assert!(w.standin_act(dance, false));
        assert_eq!(playing(&w), [ANIM_STAND]);
        // played to its end or stopped by its preview, adopted or not
        assert!(w.standin_act(dance, true));
        let id = w.standin_id(n).expect("listed");
        assert_eq!(w.standin_acting(&id), Some(dance));
        w.standin_stopped(&id, Uuid::from_u128(78));
        assert_eq!(w.standin_acting(&id), Some(dance));
        w.standin_stopped(&id, dance);
        assert_eq!(w.standin_acting(&id), None);
        assert_eq!(playing(&w), [ANIM_STAND]);
        assert_eq!(w.standins.list[0].playing[0], stand, "the stand carries on");
    }

    /// Timing only: what each save costs with a full set of held poses.
    #[test]
    #[ignore = "measurement"]
    fn the_cost_of_saving_forty_held_poses() {
        let mut w = world();
        let rig = w.avatar_lib.rig.clone();
        for _ in 0..40 {
            let n = w.new_standin(false).expect("made");
            let id = w.standin_id(n).expect("listed");
            let joints = rig
                .canonical_names
                .iter()
                .map(|name| held::HeldJoint {
                    locked: false,
                    name: name.clone(),
                    rotation: [0.123_456_7, 0.234_567_8, 0.345_678_9, 0.901_234_5],
                    offset: [0.001_234_567, -0.002_345_678, 0.000_345_678],
                    scale: [1.000_123, 0.999_876, 1.000_456],
                    from: None,
                })
                .collect();
            w.set_standin_held(
                &id,
                Some(held::HeldPose {
                    joints,
                    ..Default::default()
                }),
            );
        }
        for _ in 0..5 {
            let start = Instant::now();
            let saved = w.saved_standins();
            let cloned = start.elapsed();
            let text = serde_json::to_string_pretty(&saved).expect("json");
            println!(
                "clone {cloned:?}, print {:?}, {} bytes, {} joints each",
                start.elapsed() - cloned,
                text.len(),
                rig.len()
            );
        }
    }
}
