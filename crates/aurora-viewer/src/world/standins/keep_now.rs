//! "Keep now": we wear the marked outfits one after another, so that their
//! pieces are kept for stand-ins. Before the first of them what we wear is
//! noted on disk, sealed, so that it can be put on again after a run that
//! broke off. The note is beside `standin-pieces`, not in it: "Forget kept
//! pieces" leaves it. It holds inventory ids only. Aurora's own.

use std::io;
use std::path::{Path, PathBuf};

use aurora_assets::sealed::Key;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const FOLDER: &str = "standin-keep-now";

/// What we wore as the run began.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    pub outfit: Uuid,
    /// The body parts worn: an outfit without one keeps those of the outfit
    /// before.
    pub parts: Vec<Uuid>,
}

/// The note as it is sealed.
#[derive(Serialize, Deserialize)]
struct Sealed {
    account: Uuid,
    grid: String,
    start: Start,
}

/// What is on disk of an account on a grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// No run is open.
    None,
    /// A run has not put this back.
    Open(Start),
    /// There, but it does not open as this account's: left as it is until it
    /// is pressed away.
    Shut,
}

/// The note of one account on one grid.
pub struct NoteFile {
    file: PathBuf,
    account: Uuid,
    grid: String,
}

impl NoteFile {
    /// `folder`: the account's.
    pub fn new(folder: &Path, account: Uuid, grid: &str) -> Self {
        Self {
            file: folder.join(FOLDER).join(format!("{grid}.start")),
            account,
            grid: grid.to_owned(),
        }
    }

    /// Whether a note is there, whether or not it opens.
    pub fn there(&self) -> bool {
        self.file.try_exists().unwrap_or(true)
    }

    pub fn read(&self, key: &Key, other: Option<&Key>) -> Note {
        let bytes = match std::fs::read(&self.file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Note::None,
            Err(_) => return Note::Shut,
        };
        let open = |key: &Key| {
            let sealed: Sealed = serde_json::from_slice(&key.open(bytes.clone()).ok()?).ok()?;
            (sealed.account == self.account && sealed.grid == self.grid).then_some(sealed.start)
        };
        open(key).or_else(|| other.and_then(open)).map_or(Note::Shut, Note::Open)
    }

    /// Note `start` before the first wear. Refused while a note is there (it
    /// holds what we really started from) and without a kept key.
    pub fn write(&self, start: &Start, key: &Key, kept: bool) -> io::Result<()> {
        if !kept {
            return Err(io::Error::other("no key is kept"));
        }
        if self.file.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let sealed = Sealed {
            account: self.account,
            grid: self.grid.clone(),
            start: start.clone(),
        };
        let plain = serde_json::to_vec(&sealed).map_err(io::Error::other)?;
        if let Some(folder) = self.file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        super::outfits::write_sealed(&self.file, &plain, key)
    }

    /// The outfit is back, or the note is pressed away.
    pub fn remove(&self) -> io::Result<()> {
        match std::fs::remove_file(&self.file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("standin-keep-now-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&folder).expect("folder");
        folder
    }

    fn key() -> Key {
        Key::from_bytes([7; 32])
    }

    fn start(n: u128) -> Start {
        Start {
            outfit: Uuid::from_u128(n),
            parts: vec![Uuid::from_u128(n + 1), Uuid::from_u128(n + 2)],
        }
    }

    fn note(folder: &Path) -> NoteFile {
        NoteFile::new(folder, Uuid::from_u128(1), "agni")
    }

    #[test]
    fn what_we_started_from_is_sealed_and_reads_back() {
        let folder = account();
        assert_eq!(note(&folder).read(&key(), None), Note::None);
        note(&folder).write(&start(10), &key(), true).expect("write");
        assert_eq!(note(&folder).read(&key(), None), Note::Open(start(10)));
        let bytes = std::fs::read(&note(&folder).file).expect("file");
        let id = start(10).outfit.to_string();
        assert!(!bytes.windows(id.len()).any(|w| w == id.as_bytes()));
        note(&folder).remove().expect("remove");
        assert_eq!(note(&folder).read(&key(), None), Note::None);
        note(&folder).remove().expect("nothing to remove is fine");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn an_open_note_is_never_written_over() {
        let folder = account();
        note(&folder).write(&start(10), &key(), true).expect("write");
        let again = note(&folder).write(&start(20), &key(), true);
        assert_eq!(again.map_err(|e| e.kind()), Err(io::ErrorKind::AlreadyExists));
        assert_eq!(note(&folder).read(&key(), None), Note::Open(start(10)));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn without_a_kept_key_or_a_folder_to_write_in_there_is_no_note() {
        let folder = account();
        assert!(note(&folder).write(&start(10), &key(), false).is_err());
        assert_eq!(note(&folder).read(&key(), None), Note::None);
        // (a file where the folder should be)
        std::fs::write(folder.join(FOLDER), []).expect("file");
        assert!(note(&folder).write(&start(10), &key(), true).is_err());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_note_of_another_account_grid_or_key_does_not_open() {
        let folder = account();
        note(&folder).write(&start(10), &key(), true).expect("write");
        let other_key = Key::from_bytes([8; 32]);
        assert_eq!(note(&folder).read(&other_key, None), Note::Shut);
        assert_eq!(note(&folder).read(&other_key, Some(&key())), Note::Open(start(10)));
        assert_eq!(NoteFile::new(&folder, Uuid::from_u128(2), "agni").read(&key(), None), Note::Shut);
        assert_eq!(NoteFile::new(&folder, Uuid::from_u128(1), "aditi").read(&key(), None), Note::None);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn forgetting_the_kept_pieces_leaves_the_note() {
        let folder = account();
        note(&folder).write(&start(10), &key(), true).expect("write");
        crate::world::standins::pieces::forget(&folder).expect("forget");
        assert_eq!(note(&folder).read(&key(), None), Note::Open(start(10)));
        let _ = std::fs::remove_dir_all(folder);
    }
}
