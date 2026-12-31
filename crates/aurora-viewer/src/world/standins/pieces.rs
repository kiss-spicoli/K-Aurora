//! The pieces "Dress like..." can put on a stand-in without our wearing
//! them: each attachment we wore while keeping was on, stored once under its
//! inventory item, one sealed file each in the account's `standin-pieces`
//! folder of the grid. The folder is beside `standins`, not in it, so that no
//! copy of that folder holds a piece that was to be forgotten. The file names
//! are keyed, and without a kept key nothing is written. Aurora's own.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use aurora_assets::sealed::{Key, Names};
use uuid::Uuid;

use crate::world::World;
use crate::world::mirror::Piece;

const FOLDER: &str = "standin-pieces";
const EXTENSION: &str = "piece";

/// The folder of the pieces kept for an account on `grid`.
pub fn folder(account: &Path, grid: &str) -> PathBuf {
    account.join(FOLDER).join(grid)
}

pub struct PieceStore {
    folder: PathBuf,
    key: Key,
    /// Whether the key is there next time.
    kept: bool,
    names: Names,
}

impl PieceStore {
    pub fn new(folder: PathBuf, key: Key, kept: bool) -> Self {
        let names = key.names();
        Self { folder, key, kept, names }
    }

    fn file(&self, item: Uuid) -> PathBuf {
        self.folder.join(format!("{}.{EXTENSION}", self.names.name(&item)))
    }

    /// Store a piece as we wear it now, over what was stored of its item.
    /// False when nothing was to be written: the same is there, or no key is
    /// kept.
    pub(in crate::world) fn keep(&self, piece: &Piece) -> io::Result<bool> {
        let Some(item) = piece.item().filter(|_| self.kept && piece.is_sound()) else {
            return Ok(false);
        };
        let plain = serde_json::to_vec(piece).map_err(io::Error::other)?;
        let file = self.file(item);
        if self.open(&file).is_some_and(|there| there == plain) {
            return Ok(false);
        }
        std::fs::create_dir_all(&self.folder)?;
        super::outfits::write_sealed(&file, &plain, &self.key)?;
        Ok(true)
    }

    fn open(&self, file: &Path) -> Option<Vec<u8>> {
        self.key.open(std::fs::read(file).ok()?).ok()
    }

    /// The piece stored for `item`; none when there is none, it does not open
    /// or it is not what its name says.
    pub(in crate::world) fn read(&self, item: Uuid) -> Option<Piece> {
        let piece: Piece = serde_json::from_slice(&self.open(&self.file(item))?).ok()?;
        (piece.is_sound() && piece.item() == Some(item)).then_some(piece)
    }

    /// Which of `items` have a file (not opened: asked for hundreds of
    /// outfits).
    pub fn stored(&self, items: impl IntoIterator<Item = Uuid>) -> HashSet<Uuid> {
        let listing = self.listing();
        items.into_iter().filter(|item| self.listed(&listing, *item)).collect()
    }

    /// The files here, read once for many looks.
    pub(super) fn listing(&self) -> Listing {
        Listing(
            std::fs::read_dir(&self.folder)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name())
                .collect(),
        )
    }

    pub(super) fn listed(&self, listing: &Listing, item: Uuid) -> bool {
        // (a file's name is a hash of the item: not made for an empty folder)
        !listing.0.is_empty()
            && listing
                .0
                .contains(std::ffi::OsStr::new(&format!("{}.{EXTENSION}", self.names.name(&item))))
    }
}

/// The names of a store's files at one moment.
pub(super) struct Listing(HashSet<std::ffi::OsString>);

/// "Forget kept pieces": every grid's, of this account. The caller has waited
/// for a write under way.
pub fn forget(account: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(account.join(FOLDER)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// How often what we wear is looked at again while it stays the same things:
/// the last state worn is what is kept.
const AGAIN: f32 = 30.0;

impl World {
    /// What we wear that can be kept by itself: none while it is not all
    /// there. Only things from items of our inventory.
    pub(in crate::world) fn worn_pieces(&self) -> Option<Vec<Piece>> {
        if !self.arrived() || !self.own_outfit_whole() {
            return None;
        }
        let mut pieces = self.capture_own_avatar(false)?.pieces();
        pieces.retain(|piece| piece.item().is_some_and(|item| self.inventory.items.contains_key(&item)));
        Some(pieces)
    }
}

/// The keeping of what we wear, while the switch is on: one write at a time,
/// off the frame thread.
#[derive(Default)]
pub struct Keeping {
    worn: HashSet<Uuid>,
    since: f32,
    /// Something has been away or on the way since the last look.
    unsettled: bool,
    writing: Option<JoinHandle<io::Result<()>>>,
    /// The write under way was begun before a new start: how it ends is not
    /// told, it may be another login's.
    stale: bool,
    /// Said already that it could not be kept.
    pub said: bool,
}

impl Keeping {
    /// Every second or so. The end of a write, when one has ended.
    pub fn tick(&mut self, world: &World, elapsed: f32, store: impl FnOnce() -> PieceStore) -> Option<io::Result<()>> {
        self.since += elapsed;
        // (what was away, or not all there, may come back a part at a time)
        self.unsettled |= !world.arrived() || !world.own_outfit_whole();
        let mut ended = None;
        if let Some(writing) = self.writing.take() {
            if !writing.is_finished() {
                self.writing = Some(writing);
                return None;
            }
            let result = joined(writing);
            if !std::mem::take(&mut self.stale) {
                ended = Some(result);
            } else if let Err(e) = result {
                log::warn!("pieces for stand-ins not kept, written before a new start: {e}");
            }
        }
        let worn = world.outfit_attachment_items();
        if worn == self.worn && self.since < AGAIN {
            return ended;
        }
        let Some(pieces) = world.worn_pieces() else {
            return ended;
        };
        let just_come = self.unsettled || worn != self.worn;
        let store = store();
        let thread = std::thread::Builder::new()
            .name("standin-pieces".into())
            .spawn(move || keep_all(&store, &pieces, just_come));
        match thread {
            Ok(thread) => {
                (self.writing, self.worn, self.since, self.unsettled, self.stale) = (Some(thread), worn, 0.0, false, false);
            }
            Err(e) => return Some(Err(e)),
        }
        ended
    }

    /// Look afresh at what we wear. A write under way is still there to be
    /// waited for before all pieces are removed.
    pub fn reset(&mut self) {
        *self = Self {
            stale: self.writing.is_some(),
            writing: self.writing.take(),
            ..Self::default()
        };
    }

    /// Wait for the write under way (before all pieces are removed).
    pub fn wait(&mut self) -> Option<io::Result<()>> {
        self.writing.take().map(joined)
    }
}

fn joined(writing: JoinHandle<io::Result<()>>) -> io::Result<()> {
    writing
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("the writing stopped short")))
}

/// Store each of `pieces`; one that cannot be written stops none of the
/// others. With `just_come` a stored copy of more parts stays: what has only
/// now come may not be all there.
fn keep_all(store: &PieceStore, pieces: &[Piece], just_come: bool) -> io::Result<()> {
    let mut first = Ok(());
    for piece in pieces {
        let fuller = || {
            let there = piece.item().and_then(|item| store.read(item));
            there.is_some_and(|there| there.part_count() > piece.part_count())
        };
        if just_come && fuller() {
            continue;
        }
        if let Err(e) = store.keep(piece)
            && first.is_ok()
        {
            first = Err(e);
        }
    }
    first
}

/// What an outfit's row in "Dress like..." says of it.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    /// The folder has not been read yet: nothing is known.
    Unread,
    /// Nothing in it a stand-in can wear.
    Nothing,
    /// Only system layers, which are not shown yet.
    LayersOnly,
    /// To be worn once, for these.
    Missing(Vec<Uuid>),
    /// Every attachment is stored. With `layers`, its skin, tattoos and
    /// painted clothing are not shown: the stand-in keeps its own.
    Ready { layers: bool },
}

/// The row of an outfit: its attachments without the HUDs, whether it has
/// layers beside the shape, whether it has been read, and what is stored.
pub fn row(objects: &[Uuid], layers: bool, read: bool, stored: &HashSet<Uuid>) -> Row {
    if !read {
        return Row::Unread;
    }
    if objects.is_empty() {
        return if layers { Row::LayersOnly } else { Row::Nothing };
    }
    let missing: Vec<Uuid> = objects.iter().copied().filter(|item| !stored.contains(item)).collect();
    if missing.is_empty() {
        Row::Ready { layers }
    } else {
        Row::Missing(missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::standins::tests::{HAT, piece, world_wearing};

    const ITEM: u128 = 0x17E3_17E3_17E3_17E3_17E3_17E3_17E3_17E3;

    fn store(kept: bool) -> (PathBuf, PieceStore) {
        let account = std::env::temp_dir().join(format!("standin-pieces-{}", Uuid::new_v4()));
        let store = PieceStore::new(folder(&account, "agni"), Key::from_bytes([1; 32]), kept);
        (account, store)
    }

    fn files(account: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(folder(account, "agni"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    }

    #[test]
    fn a_kept_piece_is_sealed_under_a_name_that_is_not_its_item() {
        let (account, store) = store(true);
        let item = Uuid::from_u128(ITEM);
        let worn = piece(item);
        assert!(store.keep(&worn).expect("written"));
        let [file] = &files(&account)[..] else { panic!("one file") };
        let bytes = std::fs::read(file).expect("written");
        assert!(aurora_assets::sealed::is_sealed(&bytes));
        assert!(!bytes.windows(16).any(|w| w == item.as_bytes()));
        let text = item.to_string();
        assert!(!file.to_string_lossy().contains(&text));
        assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
        assert_eq!(store.read(item).expect("read").item(), Some(item));
        assert_eq!(store.stored([item, Uuid::from_u128(2)]), HashSet::from([item]));
        assert!(!store.keep(&worn).expect("same"), "not written again");
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn without_a_kept_key_nothing_is_written() {
        let (account, store) = store(false);
        assert!(!store.keep(&piece(Uuid::from_u128(ITEM))).expect("nothing"));
        assert!(files(&account).is_empty());
    }

    #[test]
    fn forget_removes_every_piece_and_nothing_else() {
        let (account, store) = store(true);
        std::fs::create_dir_all(account.join("standins")).expect("folder");
        let item = Uuid::from_u128(ITEM);
        store.keep(&piece(item)).expect("written");
        forget(&account).expect("forgotten");
        assert!(store.read(item).is_none() && files(&account).is_empty());
        assert!(account.join("standins").is_dir());
        forget(&account).expect("twice");
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_file_put_under_another_items_name_is_not_taken() {
        let (account, store) = store(true);
        let (a, b) = (Uuid::from_u128(ITEM), Uuid::from_u128(3));
        store.keep(&piece(a)).expect("written");
        std::fs::rename(store.file(a), store.file(b)).expect("renamed");
        assert!(store.read(b).is_none());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn what_we_wear_is_kept_and_stays_when_it_comes_off() {
        let (account, _) = store(true);
        let make = || PieceStore::new(folder(&account, "agni"), Key::from_bytes([1; 32]), true);
        let item = Uuid::from_u128(ITEM);
        let mut w = crate::world::standins::tests::world_wearing(item);
        let mut keeping = Keeping::default();
        assert!(keeping.tick(&w, 1.0, make).is_none());
        assert!(matches!(keeping.wait(), Some(Ok(()))));
        assert_eq!(make().read(item).and_then(|p| p.item()), Some(item));
        keeping.tick(&w, 1.0, make);
        assert!(keeping.wait().is_none(), "the same things: not looked at again so soon");
        keeping.tick(&w, AGAIN, make);
        assert!(keeping.wait().is_some());
        w.inventory.items.remove(&item);
        assert!(w.worn_pieces().expect("us").is_empty(), "nothing that is not an item of ours");
        assert_eq!(make().stored([item]), HashSet::from([item]));
        let _ = std::fs::remove_dir_all(account);
    }

    /// Give the hat of `w` a second prim.
    fn add_prim(w: &mut World) {
        let hat = w.objects.index_of_uuid(&Uuid::from_u128(u128::from(HAT))).expect("hat");
        let hat = w.objects.get(hat).expect("hat");
        let mut update = crate::world::mirror::copy_of(hat, Uuid::from_u128(9300), 9300, HAT);
        update.name_values = String::new();
        let handle = w.main_region.expect("region");
        w.apply(aurora_net::NetEvent::ObjectUpdates {
            handle,
            objects: vec![update],
        });
    }

    #[test]
    fn a_piece_not_all_there_does_not_replace_a_fuller_copy_at_once() {
        let (account, _) = store(true);
        let make = || PieceStore::new(folder(&account, "agni"), Key::from_bytes([1; 32]), true);
        let item = Uuid::from_u128(ITEM);
        let mut whole = world_wearing(item);
        add_prim(&mut whole);
        let whole = whole.worn_pieces().expect("us").pop().expect("a piece");
        let parts = || make().read(item).expect("kept").part_count();
        assert!(make().keep(&whole).expect("written"));
        assert_eq!(parts(), 2);
        // only the root has come so far
        let mut w = world_wearing(item);
        let mut keeping = Keeping::default();
        let look = |keeping: &mut Keeping, w: &World, elapsed: f32| {
            keeping.tick(w, elapsed, make);
            keeping.wait().map(|written| written.expect("written")).is_some()
        };
        assert!(look(&mut keeping, &w, 1.0));
        assert_eq!(parts(), 2, "the first look after a change");
        assert!(look(&mut keeping, &w, AGAIN));
        assert_eq!(parts(), 1, "still so at the next look: it is so");
        // after a teleport the same things are back, maybe not all of each
        assert!(make().keep(&whole).expect("written"));
        w.teleporting = true;
        assert!(!look(&mut keeping, &w, 1.0));
        w.teleporting = false;
        assert!(look(&mut keeping, &w, AGAIN));
        assert_eq!(parts(), 2, "the first look after it was away");
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn one_piece_that_cannot_be_written_stops_no_other() {
        let (account, store) = store(true);
        let (a, b) = (Uuid::from_u128(ITEM), Uuid::from_u128(3));
        // a folder stands where the first one's file would
        std::fs::create_dir_all(store.file(a).join("in the way")).expect("folder");
        assert!(keep_all(&store, &[piece(a), piece(b)], false).is_err());
        assert!(store.read(b).is_some());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn starting_afresh_keeps_hold_of_a_write_under_way() {
        let (send, receive) = std::sync::mpsc::channel::<()>();
        let mut keeping = Keeping {
            worn: HashSet::from([Uuid::from_u128(ITEM)]),
            writing: Some(std::thread::spawn(move || {
                let _ = receive.recv();
                Ok(())
            })),
            said: true,
            ..Keeping::default()
        };
        keeping.reset();
        assert!(keeping.worn.is_empty() && !keeping.said);
        drop(send);
        assert!(matches!(keeping.wait(), Some(Ok(()))), "still there to be waited for");
    }

    #[test]
    fn a_write_from_before_a_new_start_says_nothing() {
        let (account, _) = store(true);
        let make = || PieceStore::new(folder(&account, "agni"), Key::from_bytes([1; 32]), true);
        let w = world_wearing(Uuid::from_u128(ITEM));
        let mut keeping = Keeping {
            writing: Some(std::thread::spawn(|| Err(io::Error::other("no room")))),
            ..Keeping::default()
        };
        let ended = |keeping: &Keeping| {
            while keeping.writing.as_ref().is_some_and(|writing| !writing.is_finished()) {
                std::thread::yield_now();
            }
        };
        ended(&keeping);
        keeping.reset();
        assert!(keeping.tick(&w, 1.0, make).is_none(), "that of another login");
        ended(&keeping);
        assert!(matches!(keeping.tick(&w, AGAIN, make), Some(Ok(()))), "the next one's end is told");
        let _ = keeping.wait();
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_stand_ins_body_can_wear_kept_pieces() {
        let item = Uuid::from_u128(ITEM);
        let w = crate::world::standins::tests::world_wearing(item);
        let worn = w.capture_own_avatar(false).expect("us");
        let pieces = worn.pieces();
        assert_eq!(pieces.len(), 1);
        assert!(worn.of_pieces(&[]).worn_items().is_empty());
        let twice = worn.of_pieces(&[pieces[0].clone(), pieces[0].clone()]);
        assert!(twice.is_sound());
        assert_eq!(twice.worn_items(), [item, item]);
    }

    #[test]
    fn a_row_says_what_an_outfit_lacks() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let stored = HashSet::from([a]);
        assert_eq!(row(&[], false, false, &stored), Row::Unread, "not read is not complete");
        assert_eq!(row(&[], false, true, &stored), Row::Nothing);
        assert_eq!(row(&[], true, true, &stored), Row::LayersOnly);
        assert_eq!(row(&[a, b], true, true, &stored), Row::Missing(vec![b]));
        assert_eq!(row(&[a], true, true, &stored), Row::Ready { layers: true });
        assert_eq!(row(&[a], false, true, &stored), Row::Ready { layers: false });
    }
}
