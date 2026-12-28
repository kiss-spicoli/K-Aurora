//! The outfits of stand-ins kept on disk, so that each comes back dressed as
//! it was: one folder per outfit beside the grid's stand-ins file, holding
//! what is worn and a copy of the baked textures. The region serves a bake of
//! the avatar as it is now, so an earlier one is only had from our copy; the
//! copies are the cache's own sealed files, under the same names. The
//! description is sealed with the same key, and not written at all when no
//! key could be kept. Aurora's own.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aurora_assets::sealed::{Key, is_sealed};
use uuid::Uuid;

use super::Outfit;

const FILE: &str = "outfit.json";

/// The kinds of cache file a texture is kept in, whole or partial.
const KINDS: [&str; 2] = ["j2c", "part"];

/// The folder of the outfits of the stand-ins file `standins`
/// (`<grid>.json`).
pub fn folder(standins: &Path) -> PathBuf {
    standins.with_extension("outfits")
}

/// The names an outfit's description is found under: itself, one set aside,
/// and one a save left half made.
const DESCRIPTIONS: [&str; 3] = [FILE, "outfit.bad", "outfit.tmp"];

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
    /// The key and whether it is kept, when not the installation's.
    seal: Option<(Key, bool)>,
}

impl Keeper {
    #[cfg(test)]
    pub fn with(key: Key, kept: bool) -> Self {
        Self {
            seal: Some((key, kept)),
            ..Self::default()
        }
    }

    fn seal(&self) -> (Key, bool) {
        self.seal
            .clone()
            .unwrap_or_else(|| (crate::cache::key().clone(), crate::cache::key_kept()))
    }

    /// Write the outfits not yet on disk, and copy the bakes the cache has
    /// got since. False when one is not saved because no key is kept.
    pub fn keep(&mut self, folder: &Path, cache: &Path, outfits: &[Arc<Outfit>]) -> bool {
        let mut all = true;
        for outfit in outfits {
            let dir = folder.join(outfit.id.to_string());
            if !self.written.contains(&outfit.id) {
                let (key, kept) = self.seal();
                if !kept {
                    all = false;
                    continue;
                }
                match write(&dir, outfit, &key) {
                    Ok(()) => {
                        self.written.insert(outfit.id);
                    }
                    Err(e) => {
                        log::warn!("outfit of a stand-in not saved: {e}");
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

    /// Remove the folders of outfits no stand-in wears any more. Only those
    /// written or read this login: one that did not read stays for a human.
    pub fn forget(&mut self, folder: &Path, worn: &[Arc<Outfit>]) {
        let worn: HashSet<Uuid> = worn.iter().map(|o| o.id).collect();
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
            match e.kind() {
                std::io::ErrorKind::NotFound => Unread::Lost,
                _ => Unread::Locked,
            }
        })?;
        let (key, kept) = self.seal();
        let sealed = is_sealed(&bytes);
        let plain = if sealed {
            key.open(bytes).map_err(|e| {
                log::warn!("outfit of a stand-in does not open: {e}");
                Unread::Locked
            })?
        } else {
            bytes
        };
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
                if std::fs::rename(&file, file.with_extension("bad")).is_ok() && kept {
                    seal_file(&file.with_extension("bad"), &key);
                }
                return Err(Unread::Lost);
            }
        };
        if !sealed && kept {
            seal_file(&file, &key);
        }
        for texture in outfit.bakes.iter().flatten() {
            restore_bake(cache, &dir, texture);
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

/// Sealed beside, read back, then renamed over: the file under its name is
/// the old one or one known to open.
fn write_sealed(path: &Path, plain: &[u8], key: &Key) -> std::io::Result<()> {
    let temp = path.with_extension("sealing");
    let made = key.seal(plain).and_then(|sealed| {
        std::fs::write(&temp, sealed)?;
        if key.open(std::fs::read(&temp)?)? != plain {
            return Err(std::io::Error::other("what was sealed does not read back"));
        }
        std::fs::rename(&temp, path)
    });
    if made.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    made
}

/// Seal a plain file in place; one already sealed, or none, is left.
fn seal_file(path: &Path, key: &Key) {
    let sealed = match std::fs::read(path) {
        Ok(bytes) if !is_sealed(&bytes) => write_sealed(path, &bytes, key),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(e) = sealed {
        log::warn!("outfit of a stand-in not sealed: {e}");
    }
}

/// Seal every outfit description still plain, of every account and grid under
/// `accounts`. Each list gets this version's number first
/// ([`super::store::make_current`]). Nothing is touched without a kept key.
pub fn seal_all(accounts: &Path, key: &Key, kept: bool) {
    if !kept {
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
            if !super::store::make_current(&outfits.with_extension("json")) {
                continue;
            }
            for dir in entries(&outfits) {
                for name in DESCRIPTIONS {
                    seal_file(&dir.join(name), key);
                }
            }
        }
    }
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
