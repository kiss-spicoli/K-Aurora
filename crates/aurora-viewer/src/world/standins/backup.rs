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
    // (one a cut left is made again; a folder of that name that is not
    // ours is left, and the next name taken)
    let name = (1..1000)
        .map(|n| if n == 1 { NAME.to_owned() } else { format!("{NAME}-{n}") })
        .find(|name| {
            let partial = account.join(format!("{name}{PARTIAL}"));
            !account.join(name).exists() && (!partial.exists() || remove_marked(&partial).is_ok())
        })
        .ok_or_else(|| io::Error::other("no name left"))?;
    let partial = account.join(format!("{name}{PARTIAL}"));
    std::fs::create_dir_all(&partial)?;
    // first, so that what a cut leaves is known for ours
    let made = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_secs();
    store::put(&partial.join(MADE), made.to_string().as_bytes())?;
    copy_folder(standins, &partial)?;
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

/// Remove a folder of ours, its mark last so that a cut removal is finished
/// another time. One without the mark is removed only when empty.
fn remove_marked(folder: &Path) -> io::Result<()> {
    if folder.join(MADE).is_file() {
        let folder = &set_aside(folder)?;
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_name() == MADE {
                continue;
            }
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(entry.path())?;
            } else {
                std::fs::remove_file(entry.path())?;
            }
        }
        std::fs::remove_file(folder.join(MADE))?;
        return std::fs::remove_dir(folder);
    }
    std::fs::remove_dir(folder)
}

/// A whole copy takes a cut one's name before anything of it is removed, so
/// that half of one is never taken for a way back. Failing that, it stays as
/// it is.
fn set_aside(folder: &Path) -> io::Result<PathBuf> {
    let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if name.ends_with(PARTIAL) {
        return Ok(folder.to_owned());
    }
    let partial = folder.with_file_name(format!("{name}{PARTIAL}"));
    if partial.exists() {
        remove_marked(&partial)?;
    }
    rename_patiently(folder, &partial)?;
    Ok(partial)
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

/// What a cut copy left, by its mark: unsealed like the copies.
fn partials(account: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(account)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(PARTIAL)).is_some_and(is_copy))
        .map(|e| e.path())
        .filter(|p| p.join(MADE).is_file())
        .collect()
}

/// The lists kept beside themselves before a conversion (`<grid>.v4`): as
/// plain as the copies, and gone with them.
fn remove_kept_lists(account: &Path) -> io::Result<()> {
    let Ok(entries) = std::fs::read_dir(account.join("standins")) else {
        return Ok(());
    };
    for entry in entries {
        let path = entry?.path();
        let kept = path
            .extension()
            .and_then(|x| x.to_str())
            .and_then(|x| x.strip_prefix('v'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if kept && path.is_file() {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// Remove every copy, at the user's press.
pub fn remove(account: &Path) -> io::Result<()> {
    remove_kept_lists(account)?;
    for folder in copies(account) {
        remove_marked(&folder)?;
    }
    // (listed after: removing a copy clears a cut one of its name)
    for folder in partials(account) {
        remove_marked(&folder)?;
    }
    Ok(())
}

/// Remove the copies the user was told of [`KEPT`] ago: called once a list
/// has been read. One not yet told of stays, and so does one holding a list
/// for which `opens` finds no sealed one in `standins`.
pub fn expire(account: &Path, now: SystemTime, opens: impl Fn(&Path) -> bool) {
    let seen_long_ago = |copy: &PathBuf| {
        let told = std::fs::read_to_string(copy.join(TOLD))
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok());
        told.is_some_and(|told| {
            now.duration_since(UNIX_EPOCH + Duration::from_secs(told))
                .is_ok_and(|age| age >= KEPT)
        })
    };
    let all_open = |copy: &PathBuf| {
        std::fs::read_dir(copy).is_ok_and(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .all(|e| opens(&account.join("standins").join(e.file_name())))
        })
    };
    let all = copies(account);
    let due: Vec<_> = all.iter().filter(|c| seen_long_ago(c) && all_open(c)).collect();
    // (what a cut left, of a copy or of its removal, goes here too)
    let partials = partials(account);
    if due.is_empty() && partials.is_empty() {
        return;
    }
    // (first, so that a failure is tried again while a copy is still there)
    if !due.is_empty()
        && due.len() == all.len()
        && let Err(e) = remove_kept_lists(account)
    {
        log::warn!("the older stand-in lists not removed: {e}");
        return;
    }
    for folder in due.into_iter().chain(&partials) {
        if let Err(e) = remove_marked(folder) {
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
