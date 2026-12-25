//! The saved looks, one file each in the `looks` folder beside
//! settings.json: not inside it, where an older build, rewriting the file,
//! would drop what it does not know of them.

use crate::atomic_file::Published;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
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
    /// The water it was saved with, kept under the sky's rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<String>,
    /// The My Lights master switch; None: a load leaves it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub my_lights_on: Option<bool>,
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
    looks: BTreeMap<String, Entry>,
    /// What the files hold, as far as is known: put back when a write or a
    /// delete fails.
    on_disk: BTreeMap<String, Entry>,
    /// The last write or delete asked of each name.
    asked: BTreeMap<String, u64>,
    /// The names whose last write or delete is not yet heard of, and those
    /// whose last one failed.
    writing: std::collections::BTreeSet<String>,
    failed: std::collections::BTreeSet<String>,
    serial: u64,
    /// Counts the changes of the looks held, for what is worked out of them.
    revision: u64,
    /// The writes and deletes that failed.
    failures: Arc<AtomicUsize>,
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
    serial: u64,
    /// The look as its files now hold it, None once deleted.
    entry: Option<Entry>,
    /// The files it deleted.
    removed: Vec<PathBuf>,
}

/// A look and its files.
type Entry = (Vec<PathBuf>, LookFile);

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
        store.on_disk = store.looks.clone();
        store.dir = Some(dir);
        store
    }

    pub fn get(&self, name: &str) -> Option<&LookFile> {
        self.looks.get(name).map(|(_, look)| look)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.looks.keys().map(String::as_str)
    }

    /// How the last write of `name` ended, as [`Self::poll`] heard; None:
    /// it is still under way.
    pub fn outcome(&self, name: &str) -> Option<bool> {
        (!self.writing.contains(name)).then(|| !self.failed.contains(name))
    }

    /// The looks have a folder that is never written.
    pub fn read_only(&self) -> bool {
        self.dir.is_some() && !self.writable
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
            // a duplicate stays listed, so that a delete takes it too
            let others: Vec<PathBuf> = paths.iter().filter(|path| **path != to).cloned().collect();
            if paths.is_empty() {
                paths.push(to.clone());
            }
            (dir, to, others)
        });
        let bytes = serde_json::to_vec_pretty(&look);
        let entry = (paths, look);
        self.looks.insert(name.clone(), entry.clone());
        self.revision += 1;
        let done = self.sender();
        let Some((dir, to, others)) = target else {
            // kept in memory only: what settings.json holds stays
            return;
        };
        let (serial, failures) = self.ask(&name);
        crate::saves::in_turn(dir.clone(), move || {
            let result = bytes.map_err(std::io::Error::from).and_then(|bytes| {
                std::fs::create_dir_all(&dir)?;
                crate::atomic_file::write(&to, &bytes)
            });
            // the look is saved once its own file, the one read first, is:
            // a duplicate left behind does not undo that
            let mut entry = entry;
            let mut removed = Vec::new();
            if result.is_ok() {
                for path in others {
                    match delete(&path) {
                        Ok(()) => removed.push(path),
                        Err(e) => log::warn!("looks: a second file of a look stays: {e}"),
                    }
                }
                // gone: another file may come under that name
                entry.0.retain(|path| !removed.contains(path));
            }
            if result.is_err() {
                failures.fetch_add(1, Ordering::SeqCst);
            }
            let _ = done.send(Done {
                name,
                saved: true,
                result,
                serial,
                entry: Some(entry),
                removed,
            });
        });
    }

    pub fn remove(&mut self, name: &str) {
        let Some((paths, _)) = self.looks.remove(name) else {
            return;
        };
        self.revision += 1;
        let Some(dir) = self.dir.clone().filter(|_| self.writable) else {
            return;
        };
        let (done, name) = (self.sender(), name.to_owned());
        let (serial, failures) = self.ask(&name);
        crate::saves::in_turn(dir, move || {
            // the file read first goes last: a failure on the way leaves it,
            // and with it the look as it is held
            let result = paths.iter().rev().try_for_each(|path| delete(path));
            if result.is_err() {
                failures.fetch_add(1, Ordering::SeqCst);
            }
            let removed = if result.is_ok() { paths } else { Vec::new() };
            let _ = done.send(Done {
                name,
                saved: false,
                result,
                serial,
                entry: None,
                removed,
            });
        });
    }

    /// The saves and deletes finished since the last call. A look whose last
    /// one failed is held as its files are again.
    pub fn poll(&mut self) -> Vec<Done> {
        let finished: Vec<Done> = self.done.as_ref().map(|(_, done)| done.try_iter().collect()).unwrap_or_default();
        for done in &finished {
            if self.asked.get(&done.name) == Some(&done.serial) {
                self.writing.remove(&done.name);
                if done.result.is_err() {
                    self.failed.insert(done.name.clone());
                }
            }
            if done.result.is_ok() {
                self.unread.retain(|file| {
                    !done
                        .removed
                        .iter()
                        .any(|path| path.file_name().is_some_and(|name| name.to_string_lossy() == *file))
                });
                match &done.entry {
                    Some(entry) => {
                        if self.asked.get(&done.name) == Some(&done.serial) {
                            self.looks.insert(done.name.clone(), entry.clone());
                        }
                        self.on_disk.insert(done.name.clone(), entry.clone())
                    }
                    None => self.on_disk.remove(&done.name),
                };
            } else if self.asked.get(&done.name) == Some(&done.serial) {
                match self.on_disk.get(&done.name) {
                    Some(entry) => self.looks.insert(done.name.clone(), entry.clone()),
                    None => self.looks.remove(&done.name),
                };
                self.revision += 1;
            }
        }
        finished
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The count of failed writes and deletes, readable from another thread.
    pub fn failures(&self) -> Arc<AtomicUsize> {
        self.failures.clone()
    }

    fn ask(&mut self, name: &str) -> (u64, Arc<AtomicUsize>) {
        self.serial += 1;
        self.asked.insert(name.to_owned(), self.serial);
        self.writing.insert(name.to_owned());
        self.failed.remove(name);
        (self.serial, self.failures())
    }

    /// Until the files are written, `timeout` at most: before they are read
    /// back. False: some are not yet written.
    pub fn wait(dir: &Path, timeout: Duration) -> bool {
        crate::saves::wait_for(dir, timeout)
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
            water: None,
            my_lights_on: None,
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
        Store::wait(&dir, Duration::from_secs(10));
        assert!(store.poll().iter().all(|done| done.result.is_ok()));
        assert_eq!(store.outcome("a/b"), Some(true));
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
    fn a_look_that_cannot_be_written_is_not_kept() {
        let file = folder("refused");
        std::fs::write(&file, b"no folder").unwrap();
        let mut store = Store::load(file.clone(), true);
        store.put(look("x"));
        assert_eq!(store.outcome("x"), None, "not heard of yet");
        Store::wait(&file, Duration::from_secs(10));
        assert!(store.poll().iter().any(|done| done.result.is_err()));
        assert_eq!(store.outcome("x"), Some(false));
        assert!(store.get("x").is_none());
        assert_eq!(store.failures().load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_file(file);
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
