//! Before stand-ins an earlier version kept are converted, their folder is
//! copied whole beside itself, flushed and read back, so that there is a way
//! back: the copy renamed to the folder's name is what the earlier version
//! wrote. Kept for [`KEPT`], or until removed at a press. Aurora's own.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::store;

/// The copy's name beside `standins`; a later one takes a number.
pub const NAME: &str = "standins-before-update";
/// In a copy: when it was made (seconds since 1970).
const MADE: &str = "made.txt";
/// In a copy: the user has been told of it.
const TOLD: &str = "told.txt";
const PARTIAL: &str = ".partial";
pub const KEPT: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Copy the account's `standins` folder unless every list an earlier version
/// wrote there is in a copy already, as it is now. Ok only when such a copy is
/// whole on disk: what is not copied is not converted.
pub fn back_up(standins: &Path) -> io::Result<()> {
    let older = older_lists(standins)?;
    if older.is_empty() {
        return Ok(());
    }
    let account = standins.parent().ok_or_else(|| io::Error::other("no folder above"))?;
    let holds_them = |copy: &PathBuf| {
        older
            .iter()
            .all(|(name, bytes)| std::fs::read(copy.join(name)).is_ok_and(|kept| kept == *bytes))
    };
    if copies(account).iter().any(holds_them) {
        return Ok(());
    }
    let name = (1..)
        .map(|n| if n == 1 { NAME.to_owned() } else { format!("{NAME}-{n}") })
        .find(|name| !account.join(name).exists())
        .ok_or_else(|| io::Error::other("no name left"))?;
    let partial = account.join(format!("{name}{PARTIAL}"));
    // (one a cut left is made again)
    gone(std::fs::remove_dir_all(&partial))?;
    copy_folder(standins, &partial)?;
    let made = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_secs();
    store::put(&partial.join(MADE), made.to_string().as_bytes())?;
    rename_patiently(&partial, &account.join(name))
}

/// A scanner may still hold a file just written, which on Windows refuses the
/// rename of its folder for a moment.
fn rename_patiently(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..20 {
        if std::fs::rename(from, to).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::fs::rename(from, to)
}

/// The lists of `standins` as an earlier version wrote them: (name, content).
fn older_lists(standins: &Path) -> io::Result<Vec<(std::ffi::OsString, Vec<u8>)>> {
    let entries = match std::fs::read_dir(standins) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut older = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|x| x == "json") && path.is_file() {
            let bytes = std::fs::read(&path)?;
            if store::is_older(&bytes) {
                older.push((path.file_name().unwrap_or_default().to_owned(), bytes));
            }
        }
    }
    Ok(older)
}

fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (name, path) = (entry.file_name(), entry.path());
        if entry.file_type()?.is_dir() {
            copy_folder(&path, &to.join(name))?;
        // (our own marks of a copy the user went back to stay behind)
        } else if !crate::atomic_file::is_temporary(&name) && name != MADE && name != TOLD {
            store::put(&to.join(name), &std::fs::read(&path)?)?;
        }
    }
    Ok(())
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn is_copy(name: &str) -> bool {
    name.strip_prefix(NAME).is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('-')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The whole copies in the account's folder.
pub fn copies(account: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(account)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_copy))
        .map(|e| e.path())
        .filter(|p| p.join(MADE).is_file())
        .collect();
    found.sort();
    found
}

/// What a cut copy or a cut removal left: a `.partial`, or a copy's name
/// without its date. Unsealed like the copies, so they go too.
fn leftovers(account: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(account)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let Some(name) = name.to_str() else { return false };
            match name.strip_suffix(PARTIAL) {
                Some(name) => is_copy(name),
                None => is_copy(name) && !e.path().join(MADE).is_file(),
            }
        })
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// Remove every copy.
pub fn remove(account: &Path) -> io::Result<()> {
    for copy in copies(account).into_iter().chain(leftovers(account)) {
        std::fs::remove_dir_all(copy)?;
    }
    Ok(())
}

/// Remove the copies the user was told of [`KEPT`] ago, and any leftovers:
/// called once the lists have loaded. One not yet told of stays.
pub fn expire(account: &Path, now: SystemTime) {
    let seen_long_ago = |copy: &PathBuf| {
        let told = std::fs::read_to_string(copy.join(TOLD))
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok());
        told.is_some_and(|told| {
            now.duration_since(UNIX_EPOCH + Duration::from_secs(told))
                .is_ok_and(|age| age >= KEPT)
        })
    };
    for copy in copies(account).into_iter().filter(seen_long_ago).chain(leftovers(account)) {
        if let Err(e) = std::fs::remove_dir_all(&copy) {
            log::warn!("the old copy of the stand-ins not removed: {e}");
        }
    }
}

/// A copy the user has not been told of yet.
pub fn untold(account: &Path) -> Option<PathBuf> {
    copies(account).into_iter().find(|copy| !copy.join(TOLD).exists())
}

/// The user has seen that the copies are there: their days start.
pub fn told(account: &Path, now: SystemTime) {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).to_string();
    for copy in copies(account) {
        if !copy.join(TOLD).exists()
            && let Err(e) = std::fs::write(copy.join(TOLD), &secs)
        {
            log::warn!("the copy of the stand-ins not marked: {e}");
        }
    }
}
