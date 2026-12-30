//! The outfits of stand-ins kept on disk, so that each comes back dressed as
//! it was: one folder per outfit beside the grid's stand-ins file, holding
//! what is worn and a copy of the baked textures. The region serves a bake of
//! the avatar as it is now, so an earlier one is only had from our copy; the
//! copies are the cache's own sealed files, under the same names. The
//! description is sealed with the same key, and not written at all when no
//! key could be kept. Aurora's own.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aurora_assets::sealed::{Key, is_sealed};
use uuid::Uuid;

use super::Outfit;
use super::store::{Saved, Seals};

const FILE: &str = "outfit.json";

/// How long a failed write of an outfit waits to be tried again.
const RETRY: Duration = Duration::from_secs(60);
/// The kinds of cache file a texture is kept in, whole or partial.
const KINDS: [&str; 2] = ["j2c", "part"];

/// The folder of the outfits of the stand-ins file `standins`
/// (`<grid>.json`).
pub fn folder(standins: &Path) -> PathBuf {
    standins.with_extension("outfits")
}

/// Why a kept outfit is not had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// Missing, or not an outfit.
    Lost,
    /// There, but it does not open now (another key, or unreadable): left as
    /// it is, to be tried again.
    Locked,
}

/// What has been written or read this login.
#[derive(Default)]
pub struct Keeper {
    /// Outfits with their description on disk.
    written: HashSet<Uuid>,
    /// (outfit, texture) pairs whose whole file has been copied.
    baked: HashSet<(Uuid, Uuid)>,
    /// Outfits on disk that did not open: named still, never written over.
    locked: HashSet<Uuid>,
    /// The outfit on disk the list last named for each stand-in.
    named: HashMap<u32, Uuid>,
    /// What the list names for an outfit not on disk: so does a duplicate.
    instead: HashMap<Uuid, Uuid>,
    /// When a write failed. Flushing and retrying a refused one costs frames,
    /// so it waits before it is tried again.
    failed: HashMap<Uuid, Instant>,
    /// A write failed since this was last asked.
    broke: bool,
    /// The key, whether it is kept, and another that may open a file, when
    /// not the installation's.
    seal: Option<(Key, bool, Option<Key>)>,
}

impl Keeper {
    #[cfg(test)]
    pub fn with(key: Key, kept: bool) -> Self {
        Self {
            seal: Some((key, kept, None)),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn also_trying(mut self, other: Key) -> Self {
        if let Some(seal) = &mut self.seal {
            seal.2 = Some(other);
        }
        self
    }

    fn seal(&self) -> (Key, bool) {
        match &self.seal {
            Some((key, kept, _)) => (key.clone(), *kept),
            None => (crate::cache::key().clone(), crate::cache::key_kept()),
        }
    }

    /// Another key that may open a file (reads the key file).
    fn other(&self) -> Option<Key> {
        match &self.seal {
            Some((_, _, other)) => other.clone(),
            None => crate::cache_key::other(),
        }
    }

    /// The last save of a session does not wait: true when a write was.
    pub fn try_again(&mut self) -> bool {
        let waiting = !self.failed.is_empty();
        self.failed.clear();
        waiting
    }

    /// Whether a write has failed since this was last asked.
    pub fn take_failure(&mut self) -> bool {
        std::mem::take(&mut self.broke)
    }

    /// Whether every write since the last failure has succeeded.
    pub fn all_written(&self) -> bool {
        self.failed.is_empty()
    }

    /// The list as it may be written: it names only outfits that are on disk.
    /// One that could not be written leaves the stand-in with the one it had.
    pub fn name(&mut self, list: &mut Saved) {
        for standin in &mut list.standins {
            let Some(id) = standin.outfit else { continue };
            if self.written.contains(&id) || self.locked.contains(&id) {
                self.named.insert(standin.number, id);
            } else {
                let held = self.named.get(&standin.number).or_else(|| self.instead.get(&id)).copied();
                if let Some(held) = held {
                    self.instead.insert(id, held);
                }
                standin.outfit = held;
            }
        }
    }

    /// Write the outfits not yet on disk, and copy the bakes the cache has
    /// got since. False when one is not saved because no key is kept.
    pub fn keep(&mut self, folder: &Path, cache: &Path, outfits: &[Arc<Outfit>]) -> bool {
        let mut all = true;
        // (one no longer worn is no longer waited for)
        self.failed.retain(|id, _| outfits.iter().any(|o| o.id == *id));
        for outfit in outfits {
            let dir = folder.join(outfit.id.to_string());
            let (key, kept) = self.seal();
            if !kept {
                // (nothing is copied under a key that will be gone either)
                all &= self.written.contains(&outfit.id);
                continue;
            }
            if !self.written.contains(&outfit.id) {
                if self.failed.get(&outfit.id).is_some_and(|at| at.elapsed() < RETRY) {
                    continue;
                }
                match write(&dir, outfit, &key) {
                    Ok(()) => {
                        self.written.insert(outfit.id);
                        self.failed.remove(&outfit.id);
                    }
                    Err(e) => {
                        log::warn!("outfit of a stand-in not saved: {e}");
                        self.broke = true;
                        self.failed.insert(outfit.id, Instant::now());
                        continue;
                    }
                }
            }
            for texture in outfit.bakes.iter().flatten() {
                if !self.baked.contains(&(outfit.id, *texture)) && copy_bake(cache, &dir, texture) {
                    self.baked.insert((outfit.id, *texture));
                }
            }
        }
        all
    }

    /// Remove the folders of outfits the written `list` no longer names. Only
    /// those written or read this login: one that did not read stays for a
    /// human.
    pub fn forget(&mut self, folder: &Path, list: &Saved) {
        let worn: HashSet<Uuid> = list.standins.iter().filter_map(|s| s.outfit).collect();
        self.written.retain(|id| {
            if worn.contains(id) {
                return true;
            }
            if let Err(e) = std::fs::remove_dir_all(folder.join(id.to_string()))
                && e.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("outfit of a deleted stand-in not removed: {e}");
            }
            false
        });
        self.baked.retain(|(id, _)| worn.contains(id));
    }

    /// Read an outfit and put its bakes back in the cache. A file that opens
    /// and is not an outfit is set aside; one as earlier builds wrote it,
    /// plain, is sealed.
    pub fn read(&mut self, folder: &Path, cache: &Path, id: Uuid) -> Result<Arc<Outfit>, Unread> {
        let dir = folder.join(id.to_string());
        let file = dir.join(FILE);
        let bytes = std::fs::read(&file).map_err(|e| {
            log::warn!("outfit of a stand-in not read: {e}");
            if e.kind() == std::io::ErrorKind::NotFound {
                return Unread::Lost;
            }
            self.locked.insert(id);
            Unread::Locked
        })?;
        let (key, kept) = self.seal();
        let other = self.other();
        let (bake_key, bake_other) = (key.clone(), other.clone());
        // (whether the file is to be sealed with the key, after it is read)
        let mut reseal = !is_sealed(&bytes);
        let plain = if reseal {
            bytes
        } else {
            match key.open(bytes.clone()) {
                Ok(plain) => plain,
                // sealed while the other place of the key was in use
                Err(e) => match other.and_then(|other| other.open(bytes).ok()) {
                    Some(plain) => {
                        reseal = true;
                        plain
                    }
                    None => {
                        log::warn!("outfit of a stand-in does not open: {e}");
                        self.locked.insert(id);
                        return Err(Unread::Locked);
                    }
                },
            }
        };
        // never sealed while an older build would still follow the list
        let seals = Seals {
            key: key.clone(),
            kept,
            other: bake_other.clone(),
            // (a test never looks at the programs of this computer)
            other_open: if cfg!(test) {
                || false
            } else {
                crate::logging::another_viewer_open
            },
        };
        let may_seal = || kept && super::store::make_current(&folder.with_extension("json"), &seals);
        let outfit = serde_json::from_slice::<Outfit>(&plain)
            .map_err(|e| e.to_string())
            .and_then(|outfit| match outfit.id == id && outfit.parts.is_sound() {
                true => Ok(outfit),
                false => Err("not what its folder says".to_owned()),
            });
        let outfit = match outfit {
            Ok(outfit) => outfit,
            Err(e) => {
                log::warn!("outfit of a stand-in set aside: {e}");
                if let Ok(aside) = super::store::set_aside(&file)
                    && may_seal()
                {
                    seal_file(&aside, &key);
                }
                return Err(Unread::Lost);
            }
        };
        if reseal
            && may_seal()
            && let Err(e) = write_sealed(&file, &plain, &key)
        {
            log::warn!("outfit of a stand-in not sealed: {e}");
        }
        for texture in outfit.bakes.iter().flatten() {
            restore_bake(cache, &dir, texture);
            if let Some(other) = &bake_other {
                restore_other_bake(cache, &dir, texture, &bake_key, other);
            }
        }
        self.written.insert(id);
        Ok(Arc::new(outfit))
    }
}

fn write(dir: &Path, outfit: &Outfit, key: &Key) -> std::io::Result<()> {
    let text = serde_json::to_vec(outfit).map_err(std::io::Error::other)?;
    std::fs::create_dir_all(dir)?;
    write_sealed(&dir.join(FILE), &text, key)
}

/// Sealed, read back, then published over the old file, on the disk before
/// it replaces it.
pub(super) fn write_sealed(path: &Path, plain: &[u8], key: &Key) -> std::io::Result<()> {
    let sealed = key.seal(plain)?;
    if key.open(sealed.clone())? != plain {
        return Err(std::io::Error::other("what was sealed does not read back"));
    }
    super::store::put(path, &sealed)
}

/// Whether the file starts as a sealed one, without reading the rest.
fn sealed_already(path: &Path) -> std::io::Result<bool> {
    let mut head = Vec::new();
    std::fs::File::open(path)?.take(256).read_to_end(&mut head)?;
    Ok(is_sealed(&head))
}

/// Seal a plain file in place; one already sealed, or none, is left.
fn seal_file(path: &Path, key: &Key) {
    let sealed = sealed_already(path).and_then(|done| match done {
        true => Ok(()),
        false => write_sealed(path, &std::fs::read(path)?, key),
    });
    match sealed {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => log::warn!("outfit of a stand-in not sealed: {e}"),
        _ => {}
    }
}

/// Seal every outfit description still plain, of every account and grid under
/// `accounts`. Each list gets this version's number first
/// ([`super::store::make_current`]). Nothing is touched without a kept key,
/// nor, with another viewer open, under an earlier version's list.
pub fn seal_all(accounts: &Path, seals: &Seals, other_open: bool) {
    if !seals.kept {
        log::warn!("outfits of stand-ins left as they are: no key could be kept");
        return;
    }
    let entries = |dir: &Path| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect::<Vec<_>>()
    };
    for account in entries(accounts) {
        for outfits in entries(&account.join("standins")) {
            if !outfits.is_dir() || outfits.extension().is_none_or(|x| x != "outfits") {
                continue;
            }
            let list = outfits.with_extension("json");
            if super::store::must_wait(&list, other_open) || !super::store::make_current(&list, seals) {
                continue;
            }
            for dir in entries(&outfits) {
                for file in entries(&dir).into_iter().filter(|f| describes(f)) {
                    seal_file(&file, &seals.key);
                }
            }
        }
    }
}

/// Whether the file in an outfit's folder holds its description, one set
/// aside included.
fn describes(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    name == FILE || name == "outfit.tmp" || name.starts_with("outfit.bad")
}

fn name(texture: &Uuid, kind: &str) -> String {
    format!("{}.{kind}", crate::cache::file_name(texture))
}

/// Copy a texture's cache file beside the outfit: true once the whole one is
/// there.
fn copy_bake(cache: &Path, dir: &Path, texture: &Uuid) -> bool {
    let kept = dir.join("tex");
    for kind in KINDS {
        let from = crate::cache::path(cache, "tex", texture, kind);
        if !from.exists() {
            continue;
        }
        let to = kept.join(name(texture, kind));
        // (a partial one grows: copied again until the whole one is there)
        if let Err(e) = std::fs::create_dir_all(&kept).and_then(|()| std::fs::copy(&from, &to).map(|_| ())) {
            log::warn!("a bake of a stand-in not copied: {e}");
            return false;
        }
        return kind == KINDS[0];
    }
    false
}

/// Put a kept bake back where the textures are read from, when the cache has
/// not got it whole.
fn restore_bake(cache: &Path, dir: &Path, texture: &Uuid) {
    if crate::cache::path(cache, "tex", texture, KINDS[0]).exists() {
        return;
    }
    for kind in KINDS {
        let from = dir.join("tex").join(name(texture, kind));
        if !from.exists() {
            continue;
        }
        let to = crate::cache::path(cache, "tex", texture, kind);
        let made = to.parent().map_or(Ok(()), std::fs::create_dir_all);
        if let Err(e) = made.and_then(|()| std::fs::copy(&from, &to).map(|_| ())) {
            log::warn!("a bake of a stand-in not put back: {e}");
        }
        return;
    }
}

/// A bake kept while the other place of the key was in use: under that key's
/// name and seal, put back under this one's.
fn restore_other_bake(cache: &Path, dir: &Path, texture: &Uuid, key: &Key, other: &Key) {
    let to = crate::cache::path(cache, "tex", texture, KINDS[0]);
    if to.exists() {
        return;
    }
    // (a partial one is left: it is no more than a part of a download)
    let from = dir.join("tex").join(format!("{}.{}", other.names().name(texture), KINDS[0]));
    let put = std::fs::read(from).and_then(|kept| {
        let sealed = key.seal(&other.open(kept)?)?;
        to.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        // (a cache file: whole or not there, not worth a flush on this thread)
        crate::atomic_file::publish(&to, &sealed)
    });
    match put {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => log::warn!("a bake of a stand-in not put back: {e}"),
        _ => {}
    }
}
