//! The outfits of stand-ins kept on disk, so that each comes back dressed as
//! it was: one folder per outfit beside the grid's stand-ins file, holding
//! what is worn and a copy of the baked textures. The region serves a bake of
//! the avatar as it is now, so an earlier one is only had from our copy; the
//! copies are the cache's own sealed files, under the same names. Aurora's
//! own.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

/// What has been written or read this login.
#[derive(Default)]
pub struct Keeper {
    /// Outfits with their description on disk.
    written: HashSet<Uuid>,
    /// (outfit, texture) pairs whose whole file has been copied.
    baked: HashSet<(Uuid, Uuid)>,
}

impl Keeper {
    /// Write the outfits not yet on disk, and copy the bakes the cache has
    /// got since.
    pub fn keep(&mut self, folder: &Path, cache: &Path, outfits: &[Arc<Outfit>]) {
        for outfit in outfits {
            let dir = folder.join(outfit.id.to_string());
            if !self.written.contains(&outfit.id) {
                match write(&dir, outfit) {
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

    /// Read an outfit and put its bakes back in the cache. None when it is
    /// missing or does not read; the file that does not read is set aside.
    pub fn read(&mut self, folder: &Path, cache: &Path, id: Uuid) -> Option<Arc<Outfit>> {
        let dir = folder.join(id.to_string());
        let file = dir.join(FILE);
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) => {
                log::warn!("outfit of a stand-in not read: {e}");
                return None;
            }
        };
        let outfit: Outfit = match serde_json::from_str(&text) {
            Ok(outfit) => outfit,
            Err(e) => {
                log::warn!("outfit of a stand-in set aside: {e}");
                let _ = std::fs::rename(&file, file.with_extension("bad"));
                return None;
            }
        };
        if outfit.id != id || !outfit.parts.is_sound() {
            log::warn!("outfit of a stand-in set aside: not what its folder says");
            let _ = std::fs::rename(&file, file.with_extension("bad"));
            return None;
        }
        for texture in outfit.bakes.iter().flatten() {
            restore_bake(cache, &dir, texture);
        }
        self.written.insert(id);
        Some(Arc::new(outfit))
    }
}

fn write(dir: &Path, outfit: &Outfit) -> std::io::Result<()> {
    let text = serde_json::to_string(outfit).map_err(std::io::Error::other)?;
    super::store::save(&dir.join(FILE), &text)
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
