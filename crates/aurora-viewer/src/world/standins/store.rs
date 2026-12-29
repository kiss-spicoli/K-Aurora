//! Stand-ins kept on disk: one file per account and grid, each entry saying
//! its region, so that they are found again there. The list is sealed with the
//! key the outfits are sealed with, so that the rights of a held pose are not
//! changed by hand; only its version and grid are plain. Aurora's own.

use std::path::{Path, PathBuf};

use aurora_assets::sealed::Key;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};

use super::held::Rights;

/// 2: each entry names its outfit. 3: each may hold a pose. 4: a held joint may
/// be locked. 5: the outfit files are sealed. 6: the list is sealed. A build
/// that knows only an earlier version leaves the file as it is.
pub const VERSION: u32 = 6;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub version: u32,
    /// The grid, as the user writes it.
    #[serde(default)]
    pub grid: String,
    pub last_number: u32,
    pub standins: Vec<SavedStandIn>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedStandIn {
    pub number: u32,
    pub name: Option<String>,
    pub hidden: bool,
    pub follows: bool,
    pub region: u64,
    /// The region's name.
    #[serde(default)]
    pub sim: Option<String>,
    /// In the region's coordinates.
    pub position: [f32; 3],
    pub yaw: f32,
    pub flying: bool,
    /// Camera turn, pitch and zoom, when the view was on the stand-in.
    pub view: Option<[f32; 3]>,
    /// The folder of its outfit (`outfits.rs`).
    #[serde(default)]
    pub outfit: Option<uuid::Uuid>,
    /// A hover height of its own (m).
    #[serde(default)]
    pub hover: Option<f32>,
    /// The "Me" outfit last noted on it (`dress.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub me: Option<uuid::Uuid>,
    /// The pose it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<super::held::HeldPose>,
}

pub enum Loaded {
    /// There is no file: nothing was read.
    Nothing,
    /// What the file holds; nothing when there is none.
    Ok(Saved),
    /// It did not parse: set aside, a new one may be written.
    SetAside,
    /// Written by a newer version, altered, sealed with a key that is not
    /// here, or not readable: nothing is written.
    LeaveAlone,
    /// An earlier version's, and no copy of the folder could be made first:
    /// nothing is converted, nothing is written.
    NoCopy,
}

/// The key the list is sealed with.
#[derive(Clone)]
pub struct Seals {
    pub key: Key,
    /// Whether the key is there next time: without one nothing is written.
    pub kept: bool,
    /// Another key that may open a file.
    pub other: Option<Key>,
    /// Whether another viewer is open: asked again right before an earlier
    /// version's list is written over.
    pub other_open: fn() -> bool,
}

impl Seals {
    /// This installation's (reads the key file).
    pub fn installation() -> Self {
        Self {
            key: crate::cache::key().clone(),
            kept: crate::cache::key_kept(),
            other: crate::cache_key::other(),
            other_open: crate::logging::another_viewer_open,
        }
    }
}

/// What is plain of every version's file.
#[derive(Deserialize)]
struct Head {
    version: u32,
    #[serde(default)]
    grid: String,
    sealed: Option<String>,
}

enum Found {
    Sealed(Saved),
    /// An earlier version's.
    Plain(Saved),
    /// Newer, altered, or under a key that is not here.
    Shut,
    Unparsed(String),
}

fn parse(bytes: &[u8], seals: &Seals) -> Found {
    let head: Head = match serde_json::from_slice(bytes) {
        Ok(head) => head,
        Err(e) => return Found::Unparsed(e.to_string()),
    };
    if head.version > VERSION {
        return Found::Shut;
    }
    if let Some(sealed) = head.sealed {
        let open = |key: &Key| {
            let sealed = BASE64.decode(&sealed).ok()?;
            let saved: Saved = serde_json::from_slice(&key.open(sealed).ok()?).ok()?;
            (saved.version == head.version && saved.grid == head.grid).then_some(saved)
        };
        let saved = open(&seals.key).or_else(|| seals.other.as_ref().and_then(open));
        return saved.map_or(Found::Shut, Found::Sealed);
    }
    // (this version's is never plain)
    if head.version >= VERSION {
        return Found::Shut;
    }
    match serde_json::from_slice::<Saved>(bytes) {
        Ok(mut saved) => {
            // anyone may have written a plain file: what it says may be copied
            // is not taken from it
            for held in saved.standins.iter_mut().filter_map(|s| s.held.as_mut()) {
                if held.rights == Rights::Free {
                    held.rights = Rights::Unknown;
                }
            }
            Found::Plain(saved)
        }
        Err(e) => Found::Unparsed(e.to_string()),
    }
}

/// Whether `bytes` are a list as an earlier version wrote it.
pub(super) fn is_older(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Head>(bytes).is_ok_and(|head| head.version < VERSION && head.sealed.is_none())
}

pub fn path(account_dir: &Path, grid: &str) -> PathBuf {
    account_dir.join("standins").join(format!("{grid}.json"))
}

pub fn load(path: &Path, seals: &Seals) -> Loaded {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Nothing,
        Err(e) => {
            log::warn!("stand-ins not read: {e}");
            return Loaded::LeaveAlone;
        }
    };
    match parse(&bytes, seals) {
        Found::Sealed(saved) => Loaded::Ok(saved),
        // an older build shows nothing of a file this one has written: the
        // folder is copied before anything of it is converted
        Found::Plain(saved) => match seals.kept.then(|| keep_older(path, saved.version)) {
            Some(Err(e)) => {
                log::warn!("older stand-ins not copied: {e}");
                Loaded::NoCopy
            }
            _ => Loaded::Ok(saved),
        },
        Found::Shut => Loaded::LeaveAlone,
        Found::Unparsed(e) => {
            log::warn!("stand-ins file set aside: {e}");
            match set_aside(path) {
                Ok(_) => Loaded::SetAside,
                Err(_) => Loaded::LeaveAlone,
            }
        }
    }
}

/// Rename a file that does not parse to the first free of `.bad`, `.bad2`,
/// and so on: one set aside earlier is never written over.
pub(super) fn set_aside(path: &Path) -> std::io::Result<std::path::PathBuf> {
    let aside = (1..1000)
        .map(|n| path.with_extension(if n == 1 { "bad".to_owned() } else { format!("bad{n}") }))
        .find(|aside| !aside.exists())
        .ok_or_else(|| std::io::Error::other("no name left"))?;
    std::fs::rename(path, &aside)?;
    Ok(aside)
}

/// Whether the list at `path` is sealed and opens here.
pub fn opens(path: &Path, seals: &Seals) -> bool {
    std::fs::read(path).is_ok_and(|bytes| matches!(parse(&bytes, seals), Found::Sealed(_)))
}

/// Before an earlier version's file is written over: its whole folder is
/// copied, and the file kept beside itself, the first one of each version.
fn keep_older(path: &Path, version: u32) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        super::backup::back_up(folder)?;
    }
    let copy = path.with_extension(format!("v{version}"));
    if copy.exists() {
        return Ok(());
    }
    put(&copy, &std::fs::read(path)?)
}

/// Whether the list at `path` must be left as it is for now: an earlier
/// version's, with another viewer open that may have it loaded and would
/// write it over, outfits and all.
pub fn must_wait(path: &Path, other_open: bool) -> bool {
    other_open
        && std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Head>(&bytes).ok())
            .is_some_and(|head| head.version < VERSION)
}

/// Give a list this version's form before its outfits are sealed, so that an
/// older build leaves it, and them, alone. False when the outfits must be
/// left as they are: the list is newer or does not open, or could not be
/// copied or rewritten.
pub fn make_current(path: &Path, seals: &Seals) -> bool {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        // (no list names them)
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    match parse(&bytes, seals) {
        // one that does not parse is followed by no build
        Found::Sealed(_) | Found::Unparsed(_) => true,
        Found::Shut => false,
        Found::Plain(saved) => {
            // the copy takes a while, and an older viewer may have been
            // opened meanwhile: asked between it and the writing
            let warn = |e: std::io::Error| log::warn!("stand-ins file not brought up to date: {e}");
            seals.kept
                && keep_older(path, saved.version).map_err(warn).is_ok()
                && !(seals.other_open)()
                && save(path, &saved, seals).map_err(warn).is_ok()
        }
    }
}

/// The file's content, leaving the file as it is whatever it holds.
pub fn read(path: &Path, seals: &Seals) -> Option<Saved> {
    match parse(&std::fs::read(path).ok()?, seals) {
        Found::Sealed(saved) | Found::Plain(saved) => Some(saved),
        _ => None,
    }
}

/// Bring an account's kept stand-ins to this version's form and read the list
/// of `grid`: the list, and whether it waits for another viewer to close.
/// Off the frame thread: it copies and seals folders.
pub fn open_account(accounts: &Path, account: &Path, grid: &str, seals: &Seals, other_open: bool) -> (Loaded, bool) {
    super::outfits::seal_all(accounts, seals, other_open);
    let current = path(account, grid);
    // every grid's: a delete from here writes another's, and a copy goes only
    // once each list in it has a sealed one
    if seals.kept {
        for list in std::fs::read_dir(account.join("standins")).into_iter().flatten().flatten() {
            let list = list.path();
            if list.extension().is_some_and(|x| x == "json") && !must_wait(&list, other_open) {
                make_current(&list, seals);
            }
        }
    }
    // (asked anew: one may have been opened while the folders were copied)
    let other_open = other_open || (seals.other_open)();
    if must_wait(&current, other_open) {
        return (Loaded::LeaveAlone, true);
    }
    let loaded = load(&current, seals);
    // (only when a list was really read, and no other viewer may be in the
    // middle of a copy)
    if matches!(loaded, Loaded::Ok(_)) && !other_open {
        super::backup::expire(account, std::time::SystemTime::now(), |list| opens(list, seals));
    }
    (loaded, false)
}

/// The other grids' files beside `current`.
pub fn others(account_dir: &Path, current: &str, seals: &Seals) -> Vec<(String, PathBuf, Saved)> {
    let mine = path(account_dir, current);
    let Ok(folder) = std::fs::read_dir(account_dir.join("standins")) else {
        return Vec::new();
    };
    let mut found: Vec<_> = folder
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json") && *p != mine)
        .filter_map(|p| {
            let saved = read(&p, seals)?;
            Some((p.file_stem()?.to_string_lossy().into_owned(), p, saved))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Sealed and written over the file at `path`, on the disk before it replaces
/// it and read back: a failed save leaves the old file. A file that does not
/// open is never written over.
pub fn save(path: &Path, saved: &Saved, seals: &Seals) -> std::io::Result<()> {
    let refused = |why: &str| Err(std::io::Error::other(why.to_owned()));
    if !seals.kept {
        return refused("no key is kept to seal the stand-ins with");
    }
    match std::fs::read(path) {
        Ok(bytes) => match parse(&bytes, seals) {
            Found::Sealed(_) => {}
            Found::Plain(older) => keep_older(path, older.version)?,
            Found::Shut | Found::Unparsed(_) => return refused("the file there is not one to write over"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut saved = saved.clone();
    saved.version = VERSION;
    let body = serde_json::to_vec(&saved).map_err(std::io::Error::other)?;
    let sealed = seals.key.seal(&body)?;
    if seals.key.open(sealed.clone())? != body {
        return refused("what was sealed does not read back");
    }
    let text = serde_json::json!({
        "version": VERSION,
        "grid": saved.grid,
        "sealed": BASE64.encode(sealed),
    });
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    put(path, text.to_string().as_bytes())
}

/// A file of the stand-ins written flushed, under a temporary name of its own,
/// and read back.
pub(super) fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(test)]
    if cut::now() {
        return Err(std::io::Error::new(std::io::ErrorKind::StorageFull, "cut off here"));
    }
    crate::atomic_file::write(path, bytes)?;
    match crate::atomic_file::read_published(path) {
        crate::atomic_file::Published::Bytes(back) if back == bytes => Ok(()),
        _ => Err(std::io::Error::other("what was written does not read back")),
    }
}

/// Tests: every write from the `n`th on fails, as on a full disk or a cut.
#[cfg(test)]
pub mod cut {
    use std::cell::Cell;

    thread_local!(static LEFT: Cell<Option<u32>> = const { Cell::new(None) });

    pub fn after(writes: Option<u32>) {
        LEFT.set(writes);
    }

    pub(super) fn now() -> bool {
        match LEFT.get() {
            Some(0) => true,
            Some(n) => {
                LEFT.set(Some(n - 1));
                false
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup;
    use super::*;

    fn seals(n: u8) -> Seals {
        Seals {
            key: Key::from_bytes([n; 32]),
            kept: true,
            other: None,
            other_open: || false,
        }
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().expect("folder")).expect("made");
        std::fs::write(path, text).expect("written");
    }

    fn account() -> PathBuf {
        std::env::temp_dir().join(format!("standin-store-{}", uuid::Uuid::new_v4()))
    }

    const OLDER: &str = r#"{"version":4,"grid":"agni","last_number":1,"standins":[{"number":1,"name":null,
        "hidden":false,"follows":false,"region":0,"position":[1,2,3],"yaw":0,"flying":false,"view":null,
        "held":{"rights":"Free","joints":[{"name":"mPelvis","rotation":[0,0,0,1],
        "offset":[0,0,0],"scale":[1,1,1]}]}}]}"#;

    fn refused() -> Saved {
        let mut saved: Saved = serde_json::from_str(OLDER).expect("parses");
        saved.standins[0].held.as_mut().expect("held").rights = Rights::Refused("made up".into());
        saved
    }

    fn rights(loaded: Loaded) -> Rights {
        let Loaded::Ok(saved) = loaded else { panic!("loads") };
        saved.standins[0].held.clone().expect("its pose").rights
    }

    #[test]
    fn the_list_is_sealed_and_an_altered_one_is_left_as_it_is() {
        let folder = account();
        let file = path(&folder, "agni");
        save(&file, &refused(), &seals(1)).expect("written");
        let text = std::fs::read_to_string(&file).expect("there");
        assert!(!text.contains("made up") && !text.contains("mPelvis"), "{text}");
        assert_eq!(rights(load(&file, &seals(1))), Rights::Refused("made up".into()));

        let sealed = text.split(r#""sealed":""#).nth(1).expect("sealed");
        let at = text.len() - sealed.len() / 2;
        let other = if &text[at..=at] == "A" { "B" } else { "A" };
        for altered in [
            format!("{}{other}{}", &text[..at], &text[at + 1..]),
            text.replace(r#""grid":"agni""#, r#""grid":"aditi""#),
            text.replace(r#""version":6"#, r#""version":5"#),
            r#"{"version":6,"grid":"agni","last_number":1,"standins":[]}"#.to_owned(),
        ] {
            assert_ne!(altered, text);
            write(&file, &altered);
            assert!(matches!(load(&file, &seals(1)), Loaded::LeaveAlone), "{altered}");
            assert!(save(&file, &refused(), &seals(1)).is_err(), "never written over");
            assert!(!make_current(&file, &seals(1)));
            assert_eq!(std::fs::read_to_string(&file).expect("there"), altered);
        }
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_list_under_another_key_waits_for_it() {
        let folder = account();
        let file = path(&folder, "agni");
        save(&file, &refused(), &seals(1)).expect("written");
        let before = std::fs::read(&file).expect("there");
        assert!(matches!(load(&file, &seals(2)), Loaded::LeaveAlone));
        assert!(save(&file, &Saved::default(), &seals(2)).is_err());
        assert_eq!(std::fs::read(&file).expect("there"), before);
        let both = Seals {
            other: Some(seals(1).key),
            ..seals(2)
        };
        assert!(matches!(load(&file, &both), Loaded::Ok(_)));
        let unkept = Seals { kept: false, ..seals(1) };
        assert!(save(&file, &Saved::default(), &unkept).is_err());
        assert_eq!(std::fs::read(&file).expect("there"), before);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn what_a_plain_file_says_may_be_copied_is_not_taken_from_it() {
        let folder = account();
        let file = path(&folder, "agni");
        write(&file, OLDER);
        assert_eq!(rights(load(&file, &seals(1))), Rights::Unknown);
        let _ = std::fs::remove_dir_all(folder);
    }

    /// What the build before this one does with the file: it must leave it.
    #[test]
    fn an_earlier_build_takes_the_sealed_file_for_a_newer_one() {
        let folder = account();
        let file = path(&folder, "agni");
        save(&file, &refused(), &seals(1)).expect("written");
        #[derive(Deserialize)]
        struct Earlier {
            version: u32,
        }
        let text = std::fs::read_to_string(&file).expect("there");
        assert!(serde_json::from_str::<Earlier>(&text).expect("a head").version > 5);
        let _ = std::fs::remove_dir_all(folder);
    }

    fn older_folder() -> (PathBuf, PathBuf, PathBuf) {
        let folder = account();
        let file = path(&folder, "agni");
        write(&file, OLDER);
        let outfit = folder.join("standins/agni.outfits/one/outfit.json");
        write(&outfit, "a made-up outfit");
        (folder, file, outfit)
    }

    #[test]
    fn cut_off_at_any_write_the_older_folder_is_whole_and_the_next_try_succeeds() {
        for writes in 0.. {
            let (folder, file, outfit) = older_folder();
            cut::after(Some(writes));
            let done = make_current(&file, &seals(1));
            cut::after(None);
            if !done {
                assert_eq!(std::fs::read_to_string(&file).expect("there"), OLDER, "{writes}");
                assert_eq!(std::fs::read_to_string(&outfit).expect("there"), "a made-up outfit");
                for copy in backup::copies(&folder) {
                    assert_eq!(std::fs::read_to_string(copy.join("agni.json")).expect("whole"), OLDER);
                }
                assert!(make_current(&file, &seals(1)), "after {writes}");
            }
            let copies = backup::copies(&folder);
            assert_eq!(copies.len(), 1, "after {writes}");
            assert_eq!(std::fs::read_to_string(copies[0].join("agni.json")).expect("kept"), OLDER);
            let kept = copies[0].join("agni.outfits/one/outfit.json");
            assert_eq!(std::fs::read_to_string(kept).expect("kept"), "a made-up outfit");
            assert_eq!(std::fs::read_to_string(file.with_extension("v4")).expect("kept"), OLDER);
            assert!(matches!(load(&file, &seals(1)), Loaded::Ok(s) if s.version == VERSION));
            let _ = std::fs::remove_dir_all(folder);
            if done {
                // (the outfit, the list, the date, the .v4 and the new list)
                assert!(writes >= 5, "{writes}");
                break;
            }
        }
    }

    #[test]
    fn with_no_copy_nothing_is_converted() {
        let (folder, file, outfit) = older_folder();
        // every write fails, as on a full disk
        cut::after(Some(0));
        assert!(matches!(load(&file, &seals(1)), Loaded::NoCopy));
        assert!(!make_current(&file, &seals(1)));
        assert!(save(&file, &Saved::default(), &seals(1)).is_err());
        assert_eq!(std::fs::read_to_string(&file).expect("there"), OLDER);
        // nor by the pass at startup, which seals the outfits
        let accounts = folder.join("accounts");
        let list = accounts.join("one/standins/agni.json");
        let other = accounts.join("one/standins/agni.outfits/one/outfit.json");
        write(&list, OLDER);
        write(&other, "a made-up outfit");
        crate::world::standins::outfits::seal_all(&accounts, &seals(1), false);
        cut::after(None);
        for (path, was) in [(&list, OLDER), (&other, "a made-up outfit"), (&outfit, "a made-up outfit")] {
            assert_eq!(std::fs::read_to_string(path).expect("there"), was, "{path:?}");
        }
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_failed_save_leaves_the_list() {
        let folder = account();
        let file = path(&folder, "agni");
        save(&file, &refused(), &seals(1)).expect("written");
        let before = std::fs::read(&file).expect("there");
        cut::after(Some(0));
        let failed = save(&file, &Saved::default(), &seals(1));
        cut::after(None);
        assert!(failed.is_err());
        assert_eq!(std::fs::read(&file).expect("there"), before);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn going_back_and_coming_again_takes_a_new_copy() {
        let (folder, file, _) = older_folder();
        assert!(make_current(&file, &seals(1)));
        // the user goes back, and the older build writes its file again
        let later = OLDER.replace(r#""last_number":1"#, r#""last_number":2"#);
        write(&file, &later);
        // (the marks of the copy came back with it)
        for mark in ["made.txt", "told.txt"] {
            write(&folder.join("standins").join(mark), "1");
        }
        assert!(make_current(&file, &seals(1)));
        assert!(backup::untold(&folder).is_some());
        assert!(!backup::copies(&folder)[1].join("told.txt").exists(), "not yet told of the new one");
        let copies = backup::copies(&folder);
        assert_eq!(copies.len(), 2);
        assert_eq!(std::fs::read_to_string(copies[1].join("agni.json")).expect("kept"), later);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn the_copy_goes_after_its_days_or_at_a_press() {
        use std::time::{Duration, SystemTime};
        let sealed = |list: &Path| opens(list, &seals(1));
        let (folder, file, _) = older_folder();
        assert!(make_current(&file, &seals(1)));
        // one not yet told of stays however long it waits
        let now = SystemTime::now();
        backup::expire(&folder, now + 3 * backup::KEPT, sealed);
        assert_eq!(backup::copies(&folder).len(), 1);
        assert!(backup::untold(&folder).is_some());
        // its days start when the user is told
        let told = now + 2 * backup::KEPT;
        backup::told(&folder, told);
        assert!(backup::untold(&folder).is_none());
        backup::expire(&folder, told + backup::KEPT - Duration::from_secs(60), sealed);
        assert_eq!(backup::copies(&folder).len(), 1);
        // a list in the copy with no sealed one beside it keeps the copy
        let kept_list = file.with_extension("v4");
        assert!(kept_list.exists());
        let sealed_bytes = std::fs::read(&file).expect("there");
        write(&file, "{ not it");
        backup::expire(&folder, told + backup::KEPT + Duration::from_secs(60), sealed);
        assert_eq!(backup::copies(&folder).len(), 1);
        assert!(kept_list.exists());
        std::fs::write(&file, sealed_bytes).expect("back");
        backup::expire(&folder, told + backup::KEPT + Duration::from_secs(60), sealed);
        assert!(backup::copies(&folder).is_empty());
        assert!(!kept_list.exists(), "the older list goes with the copy");
        write(&file, OLDER);
        assert!(make_current(&file, &seals(1)));
        // what a cut copy left goes too; folders without our mark are not ours
        let left = folder.join("standins-before-update-7.partial");
        let theirs = ["standins-before-update-8", "standins-before-update-9.partial"];
        write(&left.join("made.txt"), "1");
        write(&left.join("agni.json"), OLDER);
        for name in theirs {
            write(&folder.join(name).join("agni.json"), OLDER);
        }
        backup::remove(&folder).expect("removed");
        assert!(backup::copies(&folder).is_empty() && file.exists());
        assert!(!left.exists() && !file.with_extension("v4").exists());
        assert!(theirs.iter().all(|name| folder.join(name).join("agni.json").exists()));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn the_copy_stays_until_a_list_is_really_read() {
        let (folder, file, _) = older_folder();
        let accounts = folder.join("no-accounts");
        let other = path(&folder, "aditi");
        write(&other, &OLDER.replace("agni", "aditi"));
        // one never logged in to is converted all the same
        assert!(matches!(
            open_account(&accounts, &folder, "agni", &seals(1), false),
            (Loaded::Ok(_), false)
        ));
        assert!(opens(&file, &seals(1)) && opens(&other, &seals(1)));
        let long_ago = std::time::SystemTime::now() - 2 * backup::KEPT;
        backup::told(&folder, long_ago);
        // a grid with no list of its own reads nothing, so removes nothing
        assert!(matches!(
            open_account(&accounts, &folder, "other", &seals(1), false),
            (Loaded::Nothing, false)
        ));
        assert_eq!(backup::copies(&folder).len(), 1);
        assert!(matches!(
            open_account(&accounts, &folder, "agni", &seals(1), false),
            (Loaded::Ok(_), false)
        ));
        assert!(backup::copies(&folder).is_empty());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_bad_file_is_set_aside_and_a_newer_one_left() {
        let folder = account();
        let file = path(&folder, "agni");
        assert!(matches!(load(&file, &seals(1)), Loaded::Nothing));
        write(&file, "{ truncated");
        assert!(matches!(load(&file, &seals(1)), Loaded::SetAside));
        assert!(!file.exists() && file.with_extension("bad").exists());
        write(&file, "{ truncated again");
        assert!(matches!(load(&file, &seals(1)), Loaded::SetAside));
        assert!(file.with_extension("bad2").exists());
        assert_eq!(std::fs::read_to_string(file.with_extension("bad")).expect("kept"), "{ truncated");
        write(&file, r#"{"version":99}"#);
        assert!(matches!(load(&file, &seals(1)), Loaded::LeaveAlone));
        assert!(save(&file, &Saved::default(), &seals(1)).is_err());
        assert!(others(&folder, "aditi", &seals(1)).is_empty());
        let _ = std::fs::remove_dir_all(folder);
    }

    /// A folder of the account's holding an earlier version's list.
    fn older_account(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let accounts = std::env::temp_dir().join(format!("aurora-standins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&accounts);
        let folder = accounts.join("someone");
        let file = path(&folder, "agni");
        std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        std::fs::write(&file, br#"{"version":4,"grid":"agni","last_number":0,"standins":[]}"#).expect("written");
        (accounts, folder, file)
    }

    #[test]
    fn an_older_viewer_opened_while_the_folder_is_copied_stops_the_conversion() {
        use crate::world::standins::backup;
        let (accounts, folder, file) = older_account("late");
        let before = std::fs::read(&file).expect("there");
        let late = Seals {
            other_open: || true,
            ..seals(1)
        };
        assert!(matches!(
            open_account(&accounts, &folder, "agni", &late, false),
            (Loaded::LeaveAlone, true)
        ));
        assert_eq!(std::fs::read(&file).expect("there"), before);
        assert_eq!(backup::copies(&folder).len(), 1);
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn a_half_made_copy_stays_while_another_viewer_is_open() {
        use crate::world::standins::backup;
        let (accounts, folder, file) = older_account("half-made");
        assert!(make_current(&file, &seals(1)));
        let copy = backup::copies(&folder).pop().expect("a copy");
        let half = folder.join(format!("{}.partial", backup::NAME));
        std::fs::rename(&copy, &half).expect("renamed");
        let opened = open_account(&accounts, &folder, "agni", &seals(1), true);
        assert!(matches!(opened, (Loaded::Ok(_), false)));
        assert!(half.exists());
        open_account(&accounts, &folder, "agni", &seals(1), false);
        assert!(!half.exists());
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[test]
    fn what_a_cut_removal_left_is_no_copy_and_goes_with_the_next_expiry() {
        use crate::world::standins::backup;
        let (accounts, folder, file) = older_account("cut-removal");
        backup::back_up(file.parent().expect("folder")).expect("copied");
        let copy = backup::copies(&folder).pop().expect("a copy");
        let left = folder.join(format!("{}.partial", backup::NAME));
        std::fs::rename(&copy, &left).expect("renamed");
        assert!(backup::copies(&folder).is_empty());
        backup::expire(&folder, std::time::SystemTime::now(), |_| true);
        assert!(!left.exists());
        let _ = std::fs::remove_dir_all(accounts);
    }

    #[cfg(windows)]
    #[test]
    fn a_copy_that_cannot_be_renamed_is_left_whole() {
        use crate::world::standins::backup;
        use std::os::windows::fs::OpenOptionsExt;
        let (accounts, folder, file) = older_account("held");
        backup::back_up(file.parent().expect("folder")).expect("copied");
        let copy = backup::copies(&folder).pop().expect("a copy");
        let list = copy.join(file.file_name().expect("name"));
        // (shared for reading only: not for removing or renaming)
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&list).expect("opened");
        assert!(backup::remove(&folder).is_err());
        drop(held);
        assert_eq!(backup::copies(&folder), vec![copy]);
        assert!(list.is_file());
        let _ = std::fs::remove_dir_all(accounts);
    }
}
