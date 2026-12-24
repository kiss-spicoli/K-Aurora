//! Stand-ins kept on disk: one file per account and grid, each entry saying
//! its region, so that they are found again there. Aurora's own.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 2: each entry names its outfit. 3: each may hold a pose. A build that knows
/// only an earlier version leaves the file as it is.
pub const VERSION: u32 = 3;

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
    if serde_json::from_str::<Head>(&text).is_ok_and(|h| h.version > VERSION) {
        return Loaded::LeaveAlone;
    }
    match serde_json::from_str(&text) {
        Ok(saved) => Loaded::Ok(saved),
        Err(e) => {
            log::warn!("stand-ins file set aside: {e}");
            match std::fs::rename(path, path.with_extension("bad")) {
                Ok(()) => Loaded::SetAside,
                Err(_) => Loaded::LeaveAlone,
            }
        }
    }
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
