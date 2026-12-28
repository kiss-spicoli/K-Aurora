//! Stand-ins kept on disk: one file per account and grid, each entry saying
//! its region, so that they are found again there. Aurora's own.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 2: each entry names its outfit. 3: each may hold a pose. 4: a held joint may
/// be locked. 5: the outfit files are sealed. A build that knows only an
/// earlier version leaves the file as it is.
pub const VERSION: u32 = 5;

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
    /// The pose it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<super::held::HeldPose>,
}

pub enum Loaded {
    /// What the file holds; nothing when there is none.
    Ok(Saved),
    /// It did not parse: set aside, a new one may be written.
    SetAside,
    /// Written by a newer version, or not readable: nothing is written.
    LeaveAlone,
}

pub fn path(account_dir: &Path, grid: &str) -> PathBuf {
    account_dir.join("standins").join(format!("{grid}.json"))
}

pub fn load(path: &Path) -> Loaded {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Ok(Saved::default()),
        Err(e) => {
            log::warn!("stand-ins not read: {e}");
            return Loaded::LeaveAlone;
        }
    };
    #[derive(Deserialize)]
    struct Head {
        version: u32,
    }
    let version = serde_json::from_str::<Head>(&text).map(|h| h.version);
    if version.as_ref().is_ok_and(|v| *v > VERSION) {
        return Loaded::LeaveAlone;
    }
    match serde_json::from_str::<Saved>(&text) {
        // an older build shows nothing of a file this one has written: its
        // own is kept beside, the first one of each version
        Ok(saved) => {
            if saved.version < VERSION
                && let Err(e) = keep_copy(path, saved.version)
            {
                log::warn!("older stand-ins file not copied: {e}");
                return Loaded::LeaveAlone;
            }
            Loaded::Ok(saved)
        }
        Err(e) => {
            log::warn!("stand-ins file set aside: {e}");
            match std::fs::rename(path, path.with_extension("bad")) {
                Ok(()) => Loaded::SetAside,
                Err(_) => Loaded::LeaveAlone,
            }
        }
    }
}

/// Keep the file of an earlier version beside, under its name only when
/// whole; the first one of each version.
fn keep_copy(path: &Path, version: u32) -> std::io::Result<()> {
    let copy = path.with_extension(format!("v{version}"));
    if copy.exists() {
        return Ok(());
    }
    std::fs::copy(path, path.with_extension("tmp"))?;
    std::fs::rename(path.with_extension("tmp"), &copy)
}

/// Whether the list at `path` must be left as it is for now: an earlier
/// version's, with another viewer open that may have it loaded and would
/// write it over, outfits and all.
pub fn must_wait(path: &Path, other_open: bool) -> bool {
    #[derive(Deserialize)]
    struct Head {
        version: u32,
    }
    other_open
        && std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Head>(&text).ok())
            .is_some_and(|head| head.version < VERSION)
}

/// Give a list this version's number before its outfits are sealed, so that
/// an older build leaves it, and them, alone. False when the outfits must be
/// left as they are: the list is newer, or could not be read or rewritten.
pub fn make_current(path: &Path) -> bool {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        // (no list names them)
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    // one that does not parse is followed by no build
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return true;
    };
    let Some(version) = value.get("version").and_then(|v| v.as_u64()) else {
        return true;
    };
    if version >= u64::from(VERSION) {
        return version == u64::from(VERSION);
    }
    value["version"] = VERSION.into();
    let written = keep_copy(path, version as u32)
        .and_then(|()| serde_json::to_string_pretty(&value).map_err(std::io::Error::other))
        .and_then(|text| save(path, &text));
    if let Err(e) = &written {
        log::warn!("stand-ins file not brought up to date: {e}");
    }
    written.is_ok()
}

/// The file's content, leaving the file as it is whatever it holds.
pub fn read(path: &Path) -> Option<Saved> {
    let saved: Saved = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    (saved.version <= VERSION).then_some(saved)
}

/// The other grids' files beside `current`.
pub fn others(account_dir: &Path, current: &str) -> Vec<(String, PathBuf, Saved)> {
    let mine = path(account_dir, current);
    let Ok(folder) = std::fs::read_dir(account_dir.join("standins")) else {
        return Vec::new();
    };
    let mut found: Vec<_> = folder
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json") && *p != mine)
        .filter_map(|p| {
            let saved = read(&p)?;
            Some((p.file_stem()?.to_string_lossy().into_owned(), p, saved))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Written beside, then renamed over: a failed save leaves the old file.
pub fn save(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_file_is_kept_beside_before_it_is_written_over() {
        let folder = crate::settings::account_dir(&uuid::Uuid::new_v4());
        let file = path(&folder, "agni");
        let older = r#"{"version":2,"last_number":7,"standins":[]}"#;
        save(&file, older).expect("written");
        assert!(matches!(load(&file), Loaded::Ok(s) if s.last_number == 7));
        save(&file, r#"{"version":5,"last_number":8,"standins":[]}"#).expect("written");
        assert!(matches!(load(&file), Loaded::Ok(s) if s.last_number == 8));
        assert_eq!(std::fs::read_to_string(file.with_extension("v2")).expect("kept"), older);
        assert!(!file.with_extension("v5").exists());
        // not taken for another grid's file
        assert!(others(&folder, "agni").is_empty());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_file_of_the_version_before_locks_loads_with_its_poses() {
        let folder = crate::settings::account_dir(&uuid::Uuid::new_v4());
        let file = path(&folder, "agni");
        let older = r#"{"version":3,"last_number":1,"standins":[{"number":1,"name":null,"hidden":false,
            "follows":false,"region":0,"position":[1,2,3],"yaw":0,"flying":false,"view":null,
            "held":{"rights":"Free","joints":[{"name":"mPelvis","rotation":[0,0,0,1],
            "offset":[0,0,0],"scale":[1,1,1]}]}}]}"#;
        save(&file, older).expect("written");
        let Loaded::Ok(saved) = load(&file) else { panic!("loads") };
        let held = saved.standins[0].held.as_ref().expect("its pose");
        assert_eq!(held.rights, super::super::held::Rights::Free);
        assert!(held.joints.len() == 1 && !held.joints[0].locked);
        assert!(file.with_extension("v3").exists());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_bad_file_is_set_aside_and_a_newer_one_left() {
        let folder = crate::settings::account_dir(&uuid::Uuid::new_v4());
        let file = path(&folder, "agni");
        assert!(matches!(load(&file), Loaded::Ok(s) if s.standins.is_empty()));
        save(&file, "{ truncated").expect("written");
        assert!(matches!(load(&file), Loaded::SetAside));
        assert!(!file.exists() && file.with_extension("bad").exists());
        save(&file, r#"{"version":99}"#).expect("written");
        assert!(matches!(load(&file), Loaded::LeaveAlone));
        assert!(file.exists());
        let _ = std::fs::remove_dir_all(folder);
    }
}
