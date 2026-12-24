//! The saved looks, one file each in the `looks` folder beside
//! settings.json: not inside it, where an older build, rewriting the file,
//! would drop what it does not know of them.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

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
#[derive(Debug, Default)]
pub struct Store {
    dir: Option<PathBuf>,
    /// By name, each with its file.
    looks: BTreeMap<String, (Option<PathBuf>, LookFile)>,
    /// The files that are no look this build reads; left as they are.
    pub unread: Vec<String>,
    /// False: files are read, never written or deleted.
    writable: bool,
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
            let look = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<LookFile>(&bytes).ok())
                .filter(|look| look.format == FORMAT && !look.name.trim().is_empty());
            match look {
                Some(look) if !store.looks.contains_key(&look.name) => {
                    store.looks.insert(look.name.clone(), (Some(path), look));
                }
                _ => {
                    let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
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
    pub fn put(&mut self, look: LookFile) -> std::io::Result<()> {
        let mut path = self.looks.get(&look.name).and_then(|(path, _)| path.clone());
        if let Some(dir) = self.dir.as_ref().filter(|_| self.writable) {
            let to = path.take().unwrap_or_else(|| free_path(dir, &look.name));
            std::fs::create_dir_all(dir)?;
            crate::atomic_file::write(&to, &serde_json::to_vec_pretty(&look)?)?;
            path = Some(to);
        }
        self.looks.insert(look.name.clone(), (path, look));
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> std::io::Result<()> {
        if self.writable
            && let Some((Some(path), _)) = self.looks.get(name)
        {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        self.looks.remove(name);
        Ok(())
    }
}

/// A file name for the look `name` that no file has: its letters and digits,
/// after a prefix that keeps it from being a device name of Windows.
fn free_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let slug: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).take(40).collect();
    let mut path = dir.join(format!("look-{slug}.json"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("look-{slug}-{n}.json"));
    }
    path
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

    #[test]
    fn looks_come_back_from_their_files() {
        let dir = folder("back");
        let mut store = Store::load(dir.clone(), true);
        for name in ["A b", "a b", "a/b", "CON", "夕方"] {
            store.put(look(name)).unwrap();
        }
        store.put(look("a/b")).unwrap();
        let mut back = Store::load(dir.clone(), true);
        assert_eq!(back.names().count(), 5);
        assert!(back.unread.is_empty());
        back.remove("a/b").unwrap();
        assert_eq!(Store::load(dir.clone(), true).names().count(), 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_is_no_look_is_named_and_left() {
        let dir = folder("unread");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("look-x.json"), "{").unwrap();
        let mut store = Store::load(dir.clone(), true);
        assert_eq!(store.unread, ["look-x.json"]);
        store.put(look("x")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("look-x.json")).unwrap(), "{");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_read_only_store_leaves_the_folder_alone() {
        let dir = folder("read-only");
        Store::load(dir.clone(), true).put(look("Mine")).unwrap();
        let mut store = Store::load(dir.clone(), false);
        store.put(look("Other")).unwrap();
        assert!(store.get("Other").is_some());
        store.remove("Mine").unwrap();
        assert_eq!(Store::load(dir.clone(), true).names().collect::<Vec<_>>(), ["Mine"]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
