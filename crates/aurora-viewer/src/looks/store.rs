//! The saved looks, one file each in the `looks` folder beside
//! settings.json: not inside it, where an older build, rewriting the file,
//! would drop what it does not know of them.

use crate::atomic_file::Published;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// The layout of a look file.
pub const FORMAT: u32 = 1;

/// A look file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LookFile {
    pub format: u32,
    pub name: String,
    /// The version of the Calibration Reference it differs from.
    pub base: u32,
    pub differences: Map<String, Value>,
    /// The sky the look was saved with (as `SavedLook::sky`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<String>,
}

/// The looks read at start, and where they are written. The default one has
/// no folder: it keeps them in memory.
///
/// The files are written and deleted off the frame thread (saves.rs), one
/// queue for the folder; `poll` says how each went.
#[derive(Debug, Default)]
pub struct Store {
    dir: Option<PathBuf>,
    /// By name, each with its files: the one read first, and any other that
    /// carries the name, gone at the next save or delete.
    looks: BTreeMap<String, (Vec<PathBuf>, LookFile)>,
    /// The files that are no look this build reads; left as they are.
    pub unread: Vec<String>,
    /// False: files are read, never written or deleted.
    writable: bool,
    done: Option<(Sender<Done>, Receiver<Done>)>,
}

/// How a save or a delete went.
#[derive(Debug)]
pub struct Done {
    pub name: String,
    /// A save, else a delete.
    pub saved: bool,
    pub result: std::io::Result<()>,
}

impl Store {
    pub fn load(dir: PathBuf, writable: bool) -> Store {
        let mut store = Store {
            writable,
            ..Default::default()
        };
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
            .collect();
        files.sort();
        for path in files {
            // another program may hold a file for an instant
            let look = match crate::atomic_file::read_published(&path) {
                Published::Bytes(bytes) => serde_json::from_slice::<LookFile>(&bytes).ok(),
                Published::Absent | Published::Refused(_) => None,
            }
            .filter(|look| look.format == FORMAT && !look.name.trim().is_empty());
            let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            match look {
                Some(look) => match store.looks.get_mut(&look.name) {
                    Some((paths, _)) => {
                        log::warn!("look file with a name already read: {file}");
                        paths.push(path);
                        store.unread.push(file);
                    }
                    None => {
                        store.looks.insert(look.name.clone(), (vec![path], look));
                    }
                },
                None => {
                    log::warn!("look file not read: {file}");
                    store.unread.push(file);
                }
            }
        }
        store.dir = Some(dir);
        store
    }

    pub fn get(&self, name: &str) -> Option<&LookFile> {
        self.looks.get(name).map(|(_, look)| look)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.looks.keys().map(String::as_str)
    }

    /// Keep `look`, in place of one of its name.
    pub fn put(&mut self, look: LookFile) {
        let name = look.name.clone();
        let mut paths = self.looks.remove(&name).map(|(paths, _)| paths).unwrap_or_default();
        let target = self.dir.clone().filter(|_| self.writable).map(|dir| {
            let to = match paths.first() {
                Some(path) => path.clone(),
                None => self.free_path(&dir, &name),
            };
            let others: Vec<PathBuf> = paths.drain(..).filter(|path| *path != to).collect();
            paths.push(to.clone());
            (dir, to, others)
        });
        let bytes = serde_json::to_vec_pretty(&look);
        self.looks.insert(name.clone(), (paths, look));
        let done = self.sender();
        let Some((dir, to, others)) = target else {
            // kept in memory only: what settings.json holds stays
            return;
        };
        crate::saves::in_turn(dir.clone(), move || {
            let result = bytes.map_err(std::io::Error::from).and_then(|bytes| {
                std::fs::create_dir_all(&dir)?;
                crate::atomic_file::write(&to, &bytes)?;
                others.iter().try_for_each(|path| delete(path))
            });
            let _ = done.send(Done { name, saved: true, result });
        });
    }

    pub fn remove(&mut self, name: &str) {
        let Some((paths, _)) = self.looks.remove(name) else {
            return;
        };
        let Some(dir) = self.dir.clone().filter(|_| self.writable) else {
            return;
        };
        let (done, name) = (self.sender(), name.to_owned());
        crate::saves::in_turn(dir, move || {
            let result = paths.iter().try_for_each(|path| delete(path));
            let _ = done.send(Done {
                name,
                saved: false,
                result,
            });
        });
    }

    /// The saves and deletes finished since the last call.
    pub fn poll(&mut self) -> Vec<Done> {
        self.done.as_ref().map(|(_, done)| done.try_iter().collect()).unwrap_or_default()
    }

    /// Until the files are written, `timeout` at most: before they are read
    /// back.
    pub fn wait(dir: &Path, timeout: Duration) {
        if !crate::saves::wait_for(dir, timeout) {
            log::warn!("looks: files still being written");
        }
    }

    fn sender(&mut self) -> Sender<Done> {
        self.done.get_or_insert_with(channel).0.clone()
    }

    /// A file name for the look `name` that no look has: its letters and
    /// digits, after a prefix that keeps it from being a device name of
    /// Windows. A file not yet written counts, and so does another case.
    fn free_path(&self, dir: &Path, name: &str) -> PathBuf {
        let slug: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).take(40).collect();
        let taken = |path: &Path| {
            let lower = |p: &Path| p.to_string_lossy().to_lowercase();
            path.exists() || self.looks.values().any(|(paths, _)| paths.iter().any(|p| lower(p) == lower(path)))
        };
        let mut path = dir.join(format!("look-{slug}.json"));
        let mut n = 1;
        while taken(&path) {
            n += 1;
            path = dir.join(format!("look-{slug}-{n}.json"));
        }
        path
    }
}

/// Delete a file that may be gone already.
fn delete(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(name: &str) -> LookFile {
        LookFile {
            format: FORMAT,
            name: name.to_owned(),
            base: 1,
            differences: Map::new(),
            sky: None,
        }
    }

    /// An empty folder of this test's own.
    fn folder(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aurora-looks-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The folder's files, once its writes are done.
    fn reread(dir: &Path) -> Store {
        Store::wait(dir, Duration::from_secs(10));
        Store::load(dir.to_owned(), true)
    }

    #[test]
    fn looks_come_back_from_their_files() {
        let dir = folder("back");
        let mut store = Store::load(dir.clone(), true);
        for name in ["A b", "a b", "a/b", "CON", "夕方"] {
            store.put(look(name));
        }
        store.put(look("a/b"));
        assert!(store.poll().iter().all(|done| done.result.is_ok()));
        let mut back = reread(&dir);
        assert_eq!(back.names().count(), 5);
        assert!(back.unread.is_empty());
        back.remove("a/b");
        assert_eq!(reread(&dir).names().count(), 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_is_no_look_is_named_and_left() {
        let dir = folder("unread");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("look-x.json"), "{").unwrap();
        let mut store = Store::load(dir.clone(), true);
        assert_eq!(store.unread, ["look-x.json"]);
        store.put(look("x"));
        Store::wait(&dir, Duration::from_secs(10));
        assert_eq!(std::fs::read_to_string(dir.join("look-x.json")).unwrap(), "{");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_file_of_a_name_goes_with_it() {
        let dir = folder("twice");
        std::fs::create_dir_all(&dir).unwrap();
        for file in ["a.json", "b.json"] {
            std::fs::write(dir.join(file), serde_json::to_vec(&look("x")).unwrap()).unwrap();
        }
        let mut store = Store::load(dir.clone(), true);
        assert_eq!(store.unread, ["b.json"]);
        store.remove("x");
        assert_eq!(reread(&dir).names().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_read_only_store_leaves_the_folder_alone() {
        let dir = folder("read-only");
        Store::load(dir.clone(), true).put(look("Mine"));
        Store::wait(&dir, Duration::from_secs(10));
        let mut store = Store::load(dir.clone(), false);
        store.put(look("Other"));
        assert!(store.get("Other").is_some());
        store.remove("Mine");
        assert_eq!(reread(&dir).names().collect::<Vec<_>>(), ["Mine"]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
