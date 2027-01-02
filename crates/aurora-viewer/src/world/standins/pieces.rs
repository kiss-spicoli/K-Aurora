//! The pieces "Dress like..." can put on a stand-in without our wearing
//! them: each attachment we wore while keeping was on, stored once under its
//! inventory item, one sealed file each in the account's `standin-pieces`
//! folder of the grid. The folder is beside `standins`, not in it, so that no
//! copy of that folder holds a piece that was to be forgotten. The file names
//! are keyed, and without a kept key nothing is written. The switch is a file
//! in the same folder: it belongs to the account and no backup of the settings
//! carries it. Aurora's own.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use aurora_assets::sealed::{Key, Names};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::world::World;
use crate::world::mirror::Piece;

const FOLDER: &str = "standin-pieces";
/// A piece's file. The number is the format's: one of another is not read.
const EXTENSION: &str = "piece1";
const NOTE_EXTENSION: &str = "layers1";
/// There while the account keeps what it wears.
const SWITCH: &str = "keep";
/// There while a "Keep now" run writes, with the switch off too. It goes
/// with all the rest at "Forget kept pieces".
const ASKED: &str = "keeping-now";

/// The folder of the pieces kept for an account on `grid`.
pub fn folder(account: &Path, grid: &str) -> PathBuf {
    account.join(FOLDER).join(grid)
}

/// Whether this account keeps what it wears. Read before each look: another
/// open viewer may have switched it.
pub fn is_on(account: &Path) -> bool {
    account.join(FOLDER).join(SWITCH).is_file()
}

/// Press the switch.
pub fn set_on(account: &Path, on: bool) -> io::Result<()> {
    let folder = account.join(FOLDER);
    if on {
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join(SWITCH), [])
    } else {
        match std::fs::remove_file(folder.join(SWITCH)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// What an outfit puts on besides objects, by inventory ids: noted beside the
/// pieces, so that "Forget kept pieces" removes it with them. No pictures.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layers {
    /// None: the outfit leaves the shape as it is.
    pub shape: Option<Uuid>,
    /// Skin and the other layers, in the order they lie.
    pub layers: Vec<Uuid>,
}

pub struct PieceStore {
    folder: PathBuf,
    key: Key,
    /// Whether the key is there next time.
    kept: bool,
    names: Names,
    /// For the tests: the longest file the disk still takes.
    #[cfg(test)]
    pub(super) room: Option<usize>,
}

impl PieceStore {
    pub fn new(folder: PathBuf, key: Key, kept: bool) -> Self {
        let names = key.names();
        Self {
            folder,
            key,
            kept,
            names,
            #[cfg(test)]
            room: None,
        }
    }

    fn write(&self, file: &Path, plain: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        if self.room.is_some_and(|room| plain.len() > room) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        super::outfits::write_sealed(file, plain, &self.key)
    }

    fn file(&self, item: Uuid) -> PathBuf {
        self.folder.join(format!("{}.{EXTENSION}", self.names.name(&item)))
    }

    /// Demo only: a folder where the file of `item` would be, so that it
    /// cannot be written.
    pub fn demo_block(&self, item: Uuid) -> io::Result<()> {
        std::fs::create_dir_all(self.file(item))
    }

    /// Store a piece as we wear it now, over what was stored of its item.
    /// False when nothing was to be written: the same is there, or no key is
    /// kept.
    pub(in crate::world) fn keep(&self, piece: &Piece) -> io::Result<bool> {
        let Some(item) = piece.item().filter(|_| self.kept && piece.is_sound()) else {
            return Ok(false);
        };
        let plain = serde_json::to_vec(piece).map_err(io::Error::other)?;
        // (a number that is none is written as "null", which is not read)
        if !serde_json::from_slice::<Piece>(&plain).is_ok_and(|back| back.is_sound() && back.item() == Some(item)) {
            return Err(io::Error::other("a piece that would not read back"));
        }
        let file = self.file(item);
        if self.open(&file).is_some_and(|there| there == plain) {
            return Ok(false);
        }
        // (not its parents: a folder forgotten meanwhile is not made anew)
        match std::fs::create_dir(&self.folder) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        self.write(&file, &plain)?;
        Ok(true)
    }

    /// The switch of this store's account.
    fn switched_on(&self) -> bool {
        self.folder.parent().is_some_and(|all| all.join(SWITCH).is_file())
    }

    /// Whether the store takes a file of `len` bytes, and no smaller than
    /// 64 KB: what fails while it does is at fault itself.
    pub fn takes_files(&self, len: usize) -> io::Result<()> {
        let probe = self.folder.join("probe");
        let taken = self.write(&probe, &vec![0; len.max(64 * 1024)]);
        let _ = std::fs::remove_file(&probe);
        taken
    }

    /// Of `items`, those with no file, and those `unwritable` in this run,
    /// whose file is an older one.
    pub fn not_kept(&self, items: &[Uuid], unwritable: &HashSet<Uuid>) -> Vec<Uuid> {
        let stored = self.stored(items.iter().copied());
        items
            .iter()
            .copied()
            .filter(|item| !stored.contains(item) || unwritable.contains(item))
            .collect()
    }

    /// A "Keep now" run begins: its pieces are written with the switch off
    /// too.
    pub fn ask_begin(&self) -> io::Result<()> {
        let Some(all) = self.folder.parent() else {
            return Err(io::Error::other("no folder for the pieces"));
        };
        std::fs::create_dir_all(all)?;
        std::fs::write(all.join(ASKED), [])
    }

    /// Whether the run's pieces may still be written: not after a "Forget",
    /// here or in another open viewer.
    pub fn asked(&self) -> bool {
        self.folder.parent().is_some_and(|all| all.join(ASKED).is_file())
    }

    pub fn ask_end(&self) {
        if let Some(all) = self.folder.parent() {
            let _ = std::fs::remove_file(all.join(ASKED));
        }
    }

    fn note_file(&self, outfit: Uuid) -> PathBuf {
        self.folder.join(format!("{}.{NOTE_EXTENSION}", self.names.name(&outfit)))
    }

    /// Note the layers of `outfit`, sealed. Nothing without a kept key, and
    /// nothing unless the switch or a "Keep now" run asks for it.
    pub fn note_layers(&self, outfit: Uuid, layers: &Layers) -> io::Result<()> {
        if !self.kept || !(self.switched_on() || self.asked()) {
            return Ok(());
        }
        let plain = serde_json::to_vec(&(outfit, layers)).map_err(io::Error::other)?;
        let file = self.note_file(outfit);
        if self.open(&file).is_some_and(|there| there == plain) {
            return Ok(());
        }
        // (not its parents: see `keep`)
        match std::fs::create_dir(&self.folder) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        self.write(&file, &plain)
    }

    /// The layers noted for `outfit`.
    #[cfg(test)]
    pub(super) fn layers(&self, outfit: Uuid) -> Option<Layers> {
        let (of, layers): (Uuid, Layers) = serde_json::from_slice(&self.open(&self.note_file(outfit))?).ok()?;
        (of == outfit).then_some(layers)
    }

    /// Remove the files of `items`: they are gone from the inventory.
    /// Returned are those whose file could not be removed.
    fn drop_pieces(&self, items: &[Uuid]) -> Vec<Uuid> {
        let mut left = Vec::new();
        for item in items {
            if let Err(e) = std::fs::remove_file(self.file(*item))
                && e.kind() != io::ErrorKind::NotFound
            {
                if left.is_empty() {
                    log::warn!("a kept piece not removed: {e}");
                }
                left.push(*item);
            }
        }
        left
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
                // (a folder under a piece's name is no piece)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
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

/// "Forget kept pieces": every grid's, of this account, and the switch. The
/// caller has waited for its own write under way.
pub fn forget(account: &Path) -> io::Result<()> {
    // (first, so that a write under way in another viewer stops)
    let _ = set_on(account, false);
    let mut tries = 0;
    loop {
        match std::fs::remove_dir_all(account.join(FOLDER)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            // (another viewer may be writing its last piece)
            Err(_) if tries < 5 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            done => return done,
        }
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

/// How a write ended, and the items whose pieces it could not remove.
type Written = (io::Result<()>, Vec<Uuid>);

/// How a run's write ended: the items that could not be written although
/// others can.
pub type Asked = io::Result<Vec<Uuid>>;

/// The keeping of what we wear, while the switch is on: one write at a time,
/// off the frame thread.
#[derive(Default)]
pub struct Keeping {
    worn: HashSet<Uuid>,
    since: f32,
    /// Something has been away or on the way since the last look.
    unsettled: bool,
    writing: Option<JoinHandle<Written>>,
    /// The write under way was begun before a new start: how it ends is not
    /// told, it may be another login's.
    stale: bool,
    /// Said already that it could not be kept.
    pub said: bool,
    /// Items gone for good whose pieces are still to be removed.
    gone: Vec<Uuid>,
    /// Those whose pieces could not be removed, and how long ago that was.
    stuck: Vec<Uuid>,
    stuck_for: f32,
    /// A "Keep now" run is on: what we wear is not looked at by itself.
    held: bool,
    /// The write under way is the run's.
    asking: bool,
    /// How the run's write ended, until it is taken.
    answer: Option<Asked>,
    /// The run's items that cannot be written.
    unwritable: Arc<Mutex<Vec<Uuid>>>,
}

impl Keeping {
    /// Every second or so. The end of a write, when one has ended. With the
    /// switch of `account` off nothing is written; the pieces of items gone
    /// for good are removed either way.
    pub fn tick(&mut self, world: &mut World, elapsed: f32, account: &Path, store: impl FnOnce() -> PieceStore) -> Option<io::Result<()>> {
        self.since += elapsed;
        // (what was away, or not all there, may come back a part at a time)
        self.unsettled |= !world.arrived() || !world.own_outfit_whole();
        self.gone.extend(world.inventory.take_removed_objects());
        let mut ended = None;
        if let Some(writing) = self.writing.take() {
            if !writing.is_finished() {
                self.writing = Some(writing);
                return None;
            }
            let result = self.joined(writing);
            if std::mem::take(&mut self.asking) {
                let unwritable = std::mem::take(&mut *self.unwritable.lock().unwrap_or_else(PoisonError::into_inner));
                self.answer = Some(result.map(|()| unwritable));
            } else if !std::mem::take(&mut self.stale) {
                ended = Some(result);
            } else if let Err(e) = result {
                log::warn!("pieces for stand-ins not kept, written before a new start: {e}");
            }
        }
        // (what could not be removed is tried again after a while)
        if !self.stuck.is_empty() {
            self.stuck_for += elapsed;
            if self.stuck_for >= AGAIN {
                self.gone.append(&mut self.stuck);
                self.stuck_for = 0.0;
            }
        }
        // (nothing was ever kept, or all of it is forgotten)
        if !self.gone.is_empty() && !account.join(FOLDER).is_dir() {
            self.gone.clear();
        }
        // (what has come back to the inventory is not gone)
        self.gone.retain(|item| !world.inventory.items.contains_key(item));
        // (read before each look: another open viewer may have switched it)
        let on = is_on(account);
        if !on {
            // (so that switching it on looks at once)
            self.worn.clear();
            self.since = AGAIN;
        }
        let worn = world.outfit_attachment_items();
        let pieces = if on && !self.held && (worn != self.worn || self.since >= AGAIN) {
            world.worn_pieces()
        } else {
            None
        };
        if pieces.is_none() && self.gone.is_empty() {
            return ended;
        }
        let just_come = self.unsettled || worn != self.worn;
        let store = store();
        if !store.kept {
            // (no file can be told from another: the items stay queued, and
            // what we wear is not looked at again before its time)
            self.stuck.append(&mut self.gone);
            pieces.as_ref()?;
            (self.worn, self.since) = (worn, 0.0);
            return Some(Err(io::Error::other("no key is kept")));
        }
        let looked = pieces.is_some();
        let gone = std::mem::take(&mut self.gone);
        let dropped = gone.clone();
        let thread = std::thread::Builder::new().name("standin-pieces".into()).spawn(move || {
            let left = store.drop_pieces(&dropped);
            let kept = pieces.map_or(Ok(()), |pieces| keep_all(&store, &pieces, just_come, false).map(drop));
            (kept, left)
        });
        match thread {
            Ok(thread) => {
                (self.writing, self.stale) = (Some(thread), false);
                if looked {
                    (self.worn, self.since, self.unsettled) = (worn, 0.0, false);
                }
            }
            Err(e) => {
                self.gone = gone;
                return Some(Err(e));
            }
        }
        ended
    }

    /// While `held`, what we wear is kept only when the run asks for it.
    pub fn hold(&mut self, held: bool) {
        self.held = held;
        if held {
            self.answer = None;
        } else {
            // (look at once)
            self.worn.clear();
            self.since = AGAIN;
        }
    }

    /// Keep what we wear now for the run, whatever the switch says. False
    /// while it cannot begin: a write is under way, or not all is there. A
    /// stored copy of more parts stays, as after every change of clothes.
    pub fn keep_now(&mut self, world: &World, store: PieceStore) -> io::Result<bool> {
        if self.writing.is_some() {
            return Ok(false);
        }
        if !store.kept {
            return Err(io::Error::other("no key is kept"));
        }
        if !store.asked() {
            return Err(io::Error::other("the kept pieces were forgotten"));
        }
        let Some(pieces) = world.worn_pieces() else {
            return Ok(false);
        };
        self.answer = None;
        self.unwritable = Arc::default();
        let unwritable = self.unwritable.clone();
        let thread = std::thread::Builder::new().name("standin-pieces".into()).spawn(move || {
            let kept = keep_all(&store, &pieces, true, true).map(|left| {
                *unwritable.lock().unwrap_or_else(PoisonError::into_inner) = left;
            });
            (kept, Vec::new())
        })?;
        (self.writing, self.stale, self.asking) = (Some(thread), false, true);
        Ok(true)
    }

    /// How the run's write ended, once. Pieces are counted in the store: a
    /// write that ended well says nothing of a piece that was not worn.
    pub fn answer(&mut self) -> Option<Asked> {
        self.answer.take()
    }

    /// Look afresh at what we wear. A write under way is still there to be
    /// waited for before all pieces are removed.
    pub fn reset(&mut self) {
        *self = Self {
            stale: self.writing.is_some(),
            writing: self.writing.take(),
            gone: std::mem::take(&mut self.gone),
            stuck: std::mem::take(&mut self.stuck),
            stuck_for: self.stuck_for,
            held: self.held,
            asking: self.asking,
            answer: self.answer.take(),
            unwritable: self.unwritable.clone(),
            ..Self::default()
        };
    }

    /// Another login: what is queued is of the one before, not of this one.
    pub fn forget_login(&mut self) {
        self.reset();
        (self.held, self.answer) = (false, None);
        (self.gone, self.stuck, self.stuck_for) = (Vec::new(), Vec::new(), 0.0);
    }

    /// As we leave: the write under way gets a moment, and the pieces of
    /// items gone for good are removed while it is known whose they are.
    pub fn end(&mut self, world: &mut World, account: &Path, store: impl FnOnce() -> PieceStore, at_most: std::time::Duration) {
        self.wait_briefly(at_most);
        if self.writing.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(Err(e)) = self.wait()
        {
            log::warn!("pieces for stand-ins not kept: {e}");
        }
        self.gone.extend(world.inventory.take_removed_objects());
        self.gone.append(&mut self.stuck);
        self.gone.retain(|item| !world.inventory.items.contains_key(item));
        let gone = std::mem::take(&mut self.gone);
        // (nothing to remove: no key is made or read for it)
        if gone.is_empty() || !account.join(FOLDER).is_dir() {
            return;
        }
        let store = store();
        if store.kept {
            store.drop_pieces(&gone);
        }
    }

    /// Wait for the write under way (before all pieces are removed).
    pub fn wait(&mut self) -> Option<io::Result<()>> {
        let writing = self.writing.take();
        self.asking = false;
        writing.map(|writing| self.joined(writing))
    }

    /// The end of `writing`: what it could not remove is queued again.
    fn joined(&mut self, writing: JoinHandle<Written>) -> io::Result<()> {
        match writing.join() {
            Ok((kept, left)) => {
                self.stuck.extend(left);
                kept
            }
            Err(_) => Err(io::Error::other("the writing stopped short")),
        }
    }

    /// Give the write under way a moment, as the viewer is closing.
    pub fn wait_briefly(&mut self, at_most: std::time::Duration) {
        let began = std::time::Instant::now();
        while self.writing.as_ref().is_some_and(|writing| !writing.is_finished()) && began.elapsed() < at_most {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// Store each of `pieces`; one that cannot be written stops none of the
/// others. With `just_come` a stored copy of more parts stays: what has only
/// now come may not be all there.
/// `asked`: for a "Keep now" run, not under the switch. A run is told which
/// items could not be written while the store takes other files, and goes
/// on; an error is a store that takes none.
fn keep_all(store: &PieceStore, pieces: &[Piece], just_come: bool, asked: bool) -> Asked {
    let wanted = || if asked { store.asked() } else { store.switched_on() };
    let mut first = Ok(());
    let mut unwritable = Vec::new();
    for piece in pieces {
        // (switched off here or by another open viewer: nothing more)
        if !wanted() {
            break;
        }
        let fuller = || {
            let there = piece.item().and_then(|item| store.read(item));
            there.is_some_and(|there| there.part_count() > piece.part_count())
        };
        if just_come && fuller() {
            continue;
        }
        if let Err(e) = store.keep(piece)
            // (forgotten meanwhile, which is no fault)
            && wanted()
        {
            let size = serde_json::to_vec(piece).map_or(0, |plain| plain.len());
            match piece.item() {
                // (a full disk ends the run, which says so)
                _ if asked && e.kind() == io::ErrorKind::StorageFull => {
                    first = Err(e);
                    break;
                }
                Some(item) if asked => match store.takes_files(size) {
                    Ok(()) => {
                        log::warn!("keep now: the piece of item {item} cannot be written: {e}");
                        unwritable.push(item);
                    }
                    Err(none) => {
                        first = Err(none);
                        break;
                    }
                },
                _ if first.is_ok() => first = Err(e),
                _ => {}
            }
        }
    }
    first.map(|()| unwritable)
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
        set_on(&account, true).expect("switch");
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
    fn a_full_disk_ends_a_run_and_is_not_one_piece_at_fault() {
        let (account, mut store) = store(true);
        store.ask_begin().expect("asked");
        // (a piece of more than 64 KB, and a disk that still takes 64 KB)
        let mut big = serde_json::to_value(piece(Uuid::from_u128(ITEM))).expect("plain");
        let names = &mut big[0]["update"]["name_values"];
        let padded = format!("{}\nPad STRING RW SV {}", names.as_str().expect("names"), "x".repeat(100_000));
        *names = padded.into();
        let big: Piece = serde_json::from_value(big).expect("a piece");
        store.room = Some(80_000);
        let full = keep_all(&store, std::slice::from_ref(&big), true, true).expect_err("full");
        assert_eq!(full.kind(), io::ErrorKind::StorageFull);
        store.room = None;
        assert!(keep_all(&store, &[big], true, true).expect("room").is_empty());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_passed_over_piece_with_an_older_file_is_not_kept() {
        let (account, store) = store(true);
        let (item, other) = (Uuid::from_u128(ITEM), Uuid::from_u128(2));
        store.keep(&piece(item)).expect("written");
        assert_eq!(store.not_kept(&[item, other], &HashSet::new()), vec![other]);
        assert_eq!(store.not_kept(&[item, other], &HashSet::from([item])), vec![item, other]);
        // (a folder in the piece's place is no piece)
        std::fs::create_dir(store.file(other)).expect("folder");
        assert_eq!(store.not_kept(&[other], &HashSet::new()), vec![other]);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn the_layers_of_an_outfit_are_noted_sealed_and_forgotten_with_the_pieces() {
        let (account, store) = store(true);
        let (outfit, shape) = (Uuid::from_u128(ITEM), Uuid::from_u128(2));
        let noted = Layers {
            shape: Some(shape),
            layers: vec![Uuid::from_u128(4), Uuid::from_u128(3)],
        };
        store.note_layers(outfit, &noted).expect("written");
        assert_eq!(store.layers(outfit), Some(noted.clone()));
        let [file] = &files(&account)[..] else { panic!("one file") };
        assert!(aurora_assets::sealed::is_sealed(&std::fs::read(file).expect("written")));
        assert!(!file.to_string_lossy().contains(&outfit.to_string()));
        forget(&account).expect("forgotten");
        assert_eq!(store.layers(outfit), None);
        // (neither the switch nor a run asks: nothing is written)
        store.note_layers(outfit, &noted).expect("nothing");
        assert!(files(&account).is_empty());
        store.ask_begin().expect("a run");
        store.note_layers(outfit, &noted).expect("written");
        assert_eq!(files(&account).len(), 1);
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
        assert!(keeping.tick(&mut w, 1.0, &account, make).is_none());
        assert!(matches!(keeping.wait(), Some(Ok(()))));
        assert_eq!(make().read(item).and_then(|p| p.item()), Some(item));
        keeping.tick(&mut w, 1.0, &account, make);
        assert!(keeping.wait().is_none(), "the same things: not looked at again so soon");
        keeping.tick(&mut w, AGAIN, &account, make);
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
        let look = |keeping: &mut Keeping, w: &mut World, elapsed: f32| {
            keeping.tick(w, elapsed, &account, make);
            keeping.wait().map(|written| written.expect("written")).is_some()
        };
        assert!(look(&mut keeping, &mut w, 1.0));
        assert_eq!(parts(), 2, "the first look after a change");
        assert!(look(&mut keeping, &mut w, AGAIN));
        assert_eq!(parts(), 1, "still so at the next look: it is so");
        // after a teleport the same things are back, maybe not all of each
        assert!(make().keep(&whole).expect("written"));
        w.teleporting = true;
        assert!(!look(&mut keeping, &mut w, 1.0));
        w.teleporting = false;
        assert!(look(&mut keeping, &mut w, AGAIN));
        assert_eq!(parts(), 2, "the first look after it was away");
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn one_piece_that_cannot_be_written_stops_no_other() {
        let (account, store) = store(true);
        let (a, b) = (Uuid::from_u128(ITEM), Uuid::from_u128(3));
        // a folder stands where the first one's file would
        std::fs::create_dir_all(store.file(a).join("in the way")).expect("folder");
        assert!(keep_all(&store, &[piece(a), piece(b)], false, false).is_err());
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
                (Ok(()), Vec::new())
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
        let mut w = world_wearing(Uuid::from_u128(ITEM));
        let mut keeping = Keeping {
            writing: Some(std::thread::spawn(|| (Err(io::Error::other("no room")), Vec::new()))),
            ..Keeping::default()
        };
        let ended = |keeping: &Keeping| {
            while keeping.writing.as_ref().is_some_and(|writing| !writing.is_finished()) {
                std::thread::yield_now();
            }
        };
        ended(&keeping);
        keeping.reset();
        assert!(keeping.tick(&mut w, 1.0, &account, make).is_none(), "that of another login");
        ended(&keeping);
        assert!(
            matches!(keeping.tick(&mut w, AGAIN, &account, make), Some(Ok(()))),
            "the next one's end is told"
        );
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
    fn a_piece_that_would_not_read_back_is_not_written() {
        let (account, store) = store(true);
        let item = Uuid::from_u128(ITEM);
        let mut w = world_wearing(item);
        let hat = w.objects.index_of_uuid(&Uuid::from_u128(u128::from(HAT))).expect("hat");
        let hat = w.objects.get(hat).expect("hat");
        let mut update = crate::world::mirror::copy_of(hat, hat.full_id, HAT, 0);
        update.parent_id = hat.parent_id;
        update.name_values = format!("AttachItemID STRING RW SV {item}");
        update.scale.x = f32::NAN;
        let handle = w.main_region.expect("region");
        w.apply(aurora_net::NetEvent::ObjectUpdates {
            handle,
            objects: vec![update],
        });
        let piece = w.worn_pieces().expect("us").pop().expect("a piece");
        assert!(store.keep(&piece).is_err());
        assert!(files(&account).is_empty());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_piece_whose_item_is_confirmed_gone_is_dropped_from_the_disk() {
        for gone in [true, false] {
            let (account, _) = store(true);
            let make = || PieceStore::new(folder(&account, "agni"), Key::from_bytes([1; 32]), true);
            let item = Uuid::from_u128(ITEM);
            let mut w = world_wearing(item);
            let mut keeping = Keeping::default();
            keeping.tick(&mut w, 1.0, &account, make);
            keeping.wait();
            assert_eq!(files(&account).len(), 1);
            if gone {
                w.inventory.server_removed(&[], &[item]);
                w.inventory.items_missing(vec![item]);
            } else {
                // taken out by us: the Trash emptied
                w.inventory.remove(&[item]);
            }
            keeping.tick(&mut w, 1.0, &account, make);
            keeping.wait();
            assert!(files(&account).is_empty(), "{gone}");
            let _ = std::fs::remove_dir_all(account);
        }
    }

    fn make_for(account: &Path) -> PieceStore {
        PieceStore::new(folder(account, "agni"), Key::from_bytes([1; 32]), true)
    }

    #[test]
    fn with_the_switch_off_nothing_is_written() {
        let account = std::env::temp_dir().join(format!("standin-pieces-{}", Uuid::new_v4()));
        let make = || make_for(&account);
        let mut w = world_wearing(Uuid::from_u128(ITEM));
        let mut keeping = Keeping::default();
        for elapsed in [1.0, AGAIN] {
            keeping.tick(&mut w, elapsed, &account, make);
            assert!(keeping.wait().is_none());
        }
        keep_all(&make(), &w.worn_pieces().expect("us"), false, false).expect("nothing to do");
        assert!(!account.exists(), "not even a folder");
        // switched off again, with the folder of earlier pieces still there
        set_on(&account, true).expect("switched");
        std::fs::create_dir(folder(&account, "agni")).expect("folder");
        set_on(&account, false).expect("switched");
        keeping.tick(&mut w, AGAIN, &account, make);
        assert!(keeping.wait().is_none(), "no write is begun");
        // nor does one begun before it was switched off write anything
        keep_all(&make(), &w.worn_pieces().expect("us"), false, false).expect("nothing to do");
        assert!(files(&account).is_empty());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn the_switch_is_read_before_each_look_and_never_written_back() {
        let (account, _) = store(true);
        let make = || make_for(&account);
        let mut w = world_wearing(Uuid::from_u128(ITEM));
        let mut keeping = Keeping::default();
        keeping.tick(&mut w, 1.0, &account, make);
        assert!(keeping.wait().is_some());
        // switched off by another open viewer
        set_on(&account, false).expect("switched");
        keeping.tick(&mut w, AGAIN, &account, make);
        assert!(keeping.wait().is_none() && !is_on(&account));
        set_on(&account, true).expect("switched");
        keeping.tick(&mut w, 0.0, &account, make);
        assert!(keeping.wait().is_some(), "on again: looked at once");
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn forgetting_switches_keeping_off() {
        let (account, _) = store(true);
        let make = || make_for(&account);
        let mut w = world_wearing(Uuid::from_u128(ITEM));
        let mut keeping = Keeping::default();
        keeping.tick(&mut w, 1.0, &account, make);
        assert!(keeping.wait().is_some());
        forget(&account).expect("forgotten");
        assert!(!is_on(&account));
        keeping.tick(&mut w, AGAIN, &account, make);
        assert!(keeping.wait().is_none() && files(&account).is_empty());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn forgetting_while_pieces_are_written_leaves_nothing() {
        for _ in 0..25 {
            let (account, store) = store(true);
            let pieces: Vec<Piece> = (1..=8).map(|n| piece(Uuid::from_u128(n))).collect();
            let writing = std::thread::spawn(move || keep_all(&store, &pieces, false, false));
            std::thread::sleep(std::time::Duration::from_millis(1));
            forget(&account).expect("forgotten");
            writing.join().expect("ended").expect("no fault is told");
            assert!(!account.join(FOLDER).exists());
            let _ = std::fs::remove_dir_all(account);
        }
    }

    #[test]
    fn a_write_that_finds_all_forgotten_makes_no_folder_anew() {
        let (account, store) = store(true);
        forget(&account).expect("forgotten");
        assert!(store.keep(&piece(Uuid::from_u128(ITEM))).is_err());
        assert!(!account.join(FOLDER).exists());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_full_disk_is_told_and_leaves_what_was_kept() {
        let (account, store) = store(true);
        let (a, b) = (Uuid::from_u128(ITEM), Uuid::from_u128(3));
        store.keep(&piece(a)).expect("written");
        crate::world::standins::store::cut::after(Some(0));
        let told = keep_all(&store, &[piece(a), piece(b)], false, false);
        crate::world::standins::store::cut::after(None);
        assert_eq!(told.expect_err("told").kind(), io::ErrorKind::StorageFull);
        assert_eq!(store.read(a).and_then(|p| p.item()), Some(a));
        assert!(store.read(b).is_none());
        assert_eq!(files(&account).len(), 1);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_run_passes_over_a_piece_that_cannot_be_written_and_says_which() {
        let (account, store) = store(true);
        let (a, b) = (Uuid::from_u128(ITEM), Uuid::from_u128(3));
        make_for(&account).ask_begin().expect("begun");
        // a folder stands where the first one's file would
        std::fs::create_dir_all(store.file(a).join("in the way")).expect("folder");
        let told = keep_all(&store, &[piece(a), piece(b)], true, true).expect("the run goes on");
        assert_eq!(told, vec![a]);
        assert!(store.read(b).is_some());
        assert!(!store.folder.join("probe").exists());
        let _ = std::fs::remove_dir_all(account);
    }

    /// Wait for the run's write and say how it ended.
    fn asked_end(keeping: &mut Keeping, w: &mut World, account: &Path) -> Asked {
        loop {
            keeping.tick(w, 1.0, account, || make_for(account));
            if let Some(answer) = keeping.answer() {
                return answer;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn a_run_keeps_with_the_switch_off_and_leaves_it_off() {
        let account = std::env::temp_dir().join(format!("standin-pieces-{}", Uuid::new_v4()));
        let item = Uuid::from_u128(ITEM);
        let mut w = world_wearing(item);
        let mut keeping = Keeping::default();
        keeping.hold(true);
        make_for(&account).ask_begin().expect("begun");
        assert!(keeping.keep_now(&w, make_for(&account)).expect("begins"));
        asked_end(&mut keeping, &mut w, &account).expect("kept");
        assert_eq!(make_for(&account).read(item).and_then(|p| p.item()), Some(item));
        assert!(!is_on(&account), "the switch stays as it was");
        make_for(&account).ask_end();
        assert!(!make_for(&account).asked());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_run_holds_the_looks_of_the_switch() {
        let (account, _) = store(true);
        let mut w = world_wearing(Uuid::from_u128(ITEM));
        let mut keeping = Keeping::default();
        keeping.hold(true);
        keeping.tick(&mut w, AGAIN, &account, || make_for(&account));
        assert!(keeping.wait().is_none() && files(&account).is_empty());
        keeping.hold(false);
        keeping.tick(&mut w, 1.0, &account, || make_for(&account));
        assert!(keeping.wait().is_some());
        assert_eq!(files(&account).len(), 1);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn after_forget_a_run_writes_nothing() {
        let (account, _) = store(true);
        let w = world_wearing(Uuid::from_u128(ITEM));
        let mut keeping = Keeping::default();
        make_for(&account).ask_begin().expect("begun");
        forget(&account).expect("forgotten");
        assert!(keeping.keep_now(&w, make_for(&account)).is_err());
        // (a write begun before the Forget finds it out itself)
        keep_all(&make_for(&account), &[piece(Uuid::from_u128(ITEM))], true, true).expect("no fault");
        assert!(!account.join(FOLDER).exists());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn a_run_is_told_of_a_write_that_failed() {
        let (account, _) = store(true);
        let mut w = world_wearing(Uuid::from_u128(ITEM));
        make_for(&account).ask_begin().expect("begun");
        // (a file where the grid's folder should be)
        std::fs::write(folder(&account, "agni"), []).expect("file");
        let mut keeping = Keeping::default();
        assert!(keeping.keep_now(&w, make_for(&account)).expect("begins"));
        assert!(asked_end(&mut keeping, &mut w, &account).is_err());
        let _ = std::fs::remove_dir_all(account);
    }

    /// The hat kept: its account, the world wearing it, and its item's id.
    fn with_the_hat_kept() -> (PathBuf, World, Keeping, Uuid) {
        let (account, _) = store(true);
        let item = Uuid::from_u128(ITEM);
        let mut w = world_wearing(item);
        let mut keeping = Keeping::default();
        keeping.tick(&mut w, 1.0, &account, || make_for(&account));
        keeping.wait();
        assert_eq!(files(&account).len(), 1);
        (account, w, keeping, item)
    }

    #[test]
    fn a_piece_that_could_not_be_removed_is_tried_again() {
        let (account, mut w, mut keeping, item) = with_the_hat_kept();
        let make = || make_for(&account);
        // a folder stands where the file was: it cannot be removed as one
        let file = make().file(item);
        std::fs::remove_file(&file).expect("removed");
        std::fs::create_dir(&file).expect("in the way");
        w.inventory.remove(&[item]);
        keeping.tick(&mut w, 1.0, &account, make);
        assert!(matches!(keeping.wait(), Some(Ok(()))), "nothing we wear failed to be kept");
        std::fs::remove_dir(&file).expect("out of the way");
        std::fs::write(&file, []).expect("a file again");
        keeping.tick(&mut w, 1.0, &account, make);
        assert!(keeping.wait().is_none() && file.exists(), "not at once");
        keeping.tick(&mut w, AGAIN, &account, make);
        keeping.wait();
        assert!(!file.exists(), "tried again");
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn an_item_that_came_back_keeps_its_piece() {
        let (account, mut w, mut keeping, item) = with_the_hat_kept();
        let there = w.inventory.items[&item].clone();
        w.inventory.remove(&[item]);
        w.inventory.items.insert(item, there);
        keeping.tick(&mut w, 1.0, &account, || make_for(&account));
        keeping.wait();
        assert_eq!(files(&account).len(), 1);
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn without_a_kept_key_what_is_gone_stays_queued() {
        let (account, mut w, mut keeping, item) = with_the_hat_kept();
        // (a key of this run only names no file of an earlier one)
        let unkept = || PieceStore::new(folder(&account, "agni"), Key::from_bytes([2; 32]), false);
        w.inventory.remove(&[item]);
        keeping.tick(&mut w, 1.0, &account, unkept);
        keeping.wait();
        keeping.tick(&mut w, AGAIN, &account, || make_for(&account));
        keeping.wait();
        assert!(files(&account).is_empty());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn without_a_kept_key_we_are_looked_at_in_our_time_only() {
        let (account, _) = store(true);
        let unkept = || PieceStore::new(folder(&account, "agni"), Key::from_bytes([2; 32]), false);
        let mut w = world_wearing(Uuid::from_u128(ITEM));
        let mut keeping = Keeping::default();
        assert!(matches!(keeping.tick(&mut w, 1.0, &account, unkept), Some(Err(_))));
        assert!(keeping.tick(&mut w, 1.0, &account, unkept).is_none(), "not every second");
        assert!(keeping.tick(&mut w, AGAIN, &account, unkept).is_some());
        let _ = std::fs::remove_dir_all(account);
    }

    #[test]
    fn what_is_queued_is_removed_as_we_leave() {
        let at_most = std::time::Duration::from_secs(5);
        // not yet asked for, queued already, and waiting to be tried again
        for queued in 0..3 {
            let (account, mut w, mut keeping, item) = with_the_hat_kept();
            // nothing gone: no key is made for nothing
            keeping.end(&mut w, &account, || panic!("nothing to remove"), at_most);
            w.inventory.remove(&[item]);
            match queued {
                1 => keeping.gone = w.inventory.take_removed_objects(),
                2 => keeping.stuck = w.inventory.take_removed_objects(),
                _ => {}
            }
            keeping.end(&mut w, &account, || make_for(&account), at_most);
            assert!(files(&account).is_empty(), "{queued}");
            let _ = std::fs::remove_dir_all(account);
        }
    }

    #[test]
    fn what_is_queued_does_not_go_on_to_another_login() {
        let mut keeping = Keeping {
            gone: vec![Uuid::from_u128(1)],
            stuck: vec![Uuid::from_u128(2)],
            ..Keeping::default()
        };
        // the switch or "Forget": the same login
        keeping.reset();
        assert_eq!((keeping.gone.len(), keeping.stuck.len()), (1, 1));
        keeping.forget_login();
        assert!(keeping.gone.is_empty() && keeping.stuck.is_empty());
    }

    #[test]
    fn closing_waits_a_moment_for_a_write_under_way() {
        let mut keeping = Keeping {
            writing: Some(std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(80));
                (Ok(()), Vec::new())
            })),
            ..Keeping::default()
        };
        keeping.wait_briefly(std::time::Duration::from_secs(30));
        assert!(keeping.writing.as_ref().is_some_and(|writing| writing.is_finished()));
        // and not for ever
        let (send, receive) = std::sync::mpsc::channel::<()>();
        keeping.writing = Some(std::thread::spawn(move || {
            let _ = receive.recv();
            (Ok(()), Vec::new())
        }));
        keeping.wait_briefly(std::time::Duration::from_millis(20));
        assert!(keeping.writing.as_ref().is_some_and(|writing| !writing.is_finished()));
        drop(send);
        let _ = keeping.wait();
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
