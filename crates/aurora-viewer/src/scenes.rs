//! Scenes (K-Aurora#14): a saved view. A Scene is where the camera is, how it
//! is turned and what its frustum takes in; it depends on the camera, not on
//! the avatar, whose place is saved only on request. This module is the
//! record (format 1), its checks, and the account's folder of one JSON file
//! per Scene. Restoring is in
//! `app/scenes.rs`.
//!
//! The approach is that of KStorm's Camera Positioning (newview's
//! kscamerapositions.cpp, by Kissmy Spicoli): a named view kept by grid,
//! region, position in the region and yaw, pitch, roll. The code is written
//! anew; none of KStorm's is translated.

use crate::atomic_file::Published;
use crate::settings::GridChoice;
use crossbeam_channel::{Receiver, Sender};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

/// The record format this build writes, and the highest it reads.
pub const FORMAT: u32 = 1;
/// The account's folder of Scenes, inside `settings::account_dir`.
pub const FOLDER: &str = "scenes";
/// The longest name the window takes, in characters.
pub const NAME_LIMIT: usize = 80;
/// A larger file is not a Scene.
const FILE_LIMIT: u64 = 64 * 1024;
/// The longest file name before its number and extension, in bytes.
const STEM_BYTES: usize = 100;
const EXTENSION: &str = "json";

/// The steepest pitch recorded, degrees: the free camera's limit.
pub const PITCH_LIMIT: f64 = 88.8;
pub const FOV_RANGE: std::ops::RangeInclusive<f64> = 5.0..=175.0;
/// The longer side of a window to the shorter one, at most: three wide
/// screens side by side are over 7.
const WIDEST: u64 = 12;
pub const DRAW_DISTANCE_RANGE: std::ops::RangeInclusive<f64> = 32.0..=1024.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub format: u32,
    pub name: String,
    pub camera_specification: CameraSpecification,
    #[serde(default)]
    pub local_only_content: LocalOnlyContent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraSpecification {
    pub camera_location: CameraLocation,
    pub camera_orientation: CameraOrientation,
    /// Degrees, vertical, as rendered.
    pub camera_field_of_view: f64,
    /// Width and height.
    pub frustum_aspect_ratio: [u32; 2],
    /// Metres.
    pub frustum_draw_distance: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraLocation {
    /// `second-life:agni`, `second-life:aditi` or `opensim:host[:port]`.
    pub grid: String,
    /// The region under the camera.
    pub sim: String,
    /// Metres, local to `sim`.
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// Degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraOrientation {
    /// 0 = east, 90 = north.
    pub yaw: f64,
    /// Positive looking up.
    pub pitch: f64,
    /// Positive leaning to the right (right-hand turn about the view).
    pub roll: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalOnlyContent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub me_avatar: Option<AvatarLocation>,
}

/// Where a Scene is restored and a teleport to it lands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place<'a> {
    pub sim: &'a str,
    pub at: [f64; 3],
}

impl Scene {
    /// Where the avatar stood; the camera's point when that was not saved.
    pub fn place(&self) -> Place<'_> {
        let camera = &self.camera_specification.camera_location;
        match &self.local_only_content.me_avatar {
            Some(me) => Place {
                sim: &me.sim,
                at: [me.x, me.y, me.z],
            },
            None => Place {
                sim: &camera.sim,
                at: [camera.x, camera.y, camera.z],
            },
        }
    }

    /// The corner of the camera's sim, metres from that of `place`'s; None
    /// when they are two and the file does not tell, or not credibly.
    pub fn camera_sim_offset(&self) -> Option<[f64; 2]> {
        let camera = &self.camera_specification.camera_location;
        match &self.local_only_content.me_avatar {
            Some(me) if me.sim.to_lowercase() != camera.sim.to_lowercase() => me
                .camera_sim_offset
                .filter(|offset| offset.iter().all(|v| v.is_finite() && v.abs() <= SIM_OFFSET_LIMIT)),
            _ => Some([0.0; 2]),
        }
    }
}

/// The avatar's place, on the camera's grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AvatarLocation {
    pub sim: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    /// From this sim's corner to that of the camera's, metres east and
    /// north, when they are two: the camera's need not be in view later.
    /// Older files lack it. Read through `Scene::camera_sim_offset`.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "offset_or_none")]
    pub camera_sim_offset: Option<[f64; 2]>,
}

/// Whatever is no pair of numbers counts as not there.
fn offset_or_none<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<[f64; 2]>, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).ok())
}

/// Why a record is not a Scene this build takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    Format,
    Name,
    Grid,
    Sim,
    Position,
    Orientation,
    FieldOfView,
    Aspect,
    DrawDistance,
}

impl Scene {
    pub fn check(&self) -> Result<(), Invalid> {
        if self.format == 0 || self.format > FORMAT {
            return Err(Invalid::Format);
        }
        if self.name.trim().is_empty() {
            return Err(Invalid::Name);
        }
        let spec = &self.camera_specification;
        let at = &spec.camera_location;
        if !grid_valid(&at.grid) {
            return Err(Invalid::Grid);
        }
        if at.sim.is_empty() {
            return Err(Invalid::Sim);
        }
        // (bounded, so that no number from a file overflows the camera's f32)
        if ![at.x, at.y, at.z].iter().all(|v| v.abs() <= COORDINATE_LIMIT) {
            return Err(Invalid::Position);
        }
        let o = spec.camera_orientation;
        if !(o.yaw.abs() <= 360.0 && o.pitch.abs() <= PITCH_LIMIT && o.roll.abs() <= 180.0) {
            return Err(Invalid::Orientation);
        }
        if !FOV_RANGE.contains(&spec.camera_field_of_view) {
            return Err(Invalid::FieldOfView);
        }
        let [w, h] = spec.frustum_aspect_ratio.map(u64::from);
        if w == 0 || h == 0 || w > WIDEST * h || h > WIDEST * w {
            return Err(Invalid::Aspect);
        }
        if !DRAW_DISTANCE_RANGE.contains(&spec.frustum_draw_distance) {
            return Err(Invalid::DrawDistance);
        }
        if let Some(me) = &self.local_only_content.me_avatar
            && (me.sim.is_empty() || ![me.x, me.y, me.z].iter().all(|v| v.abs() <= COORDINATE_LIMIT))
        {
            return Err(Invalid::Position);
        }
        Ok(())
    }

    /// The same Scene for the list: one name per grid and region of
    /// `place`, case ignored. (Older files may hold two: both stay.)
    pub fn same_place_and_name(&self, name: &str, grid: &str, sim: &str) -> bool {
        self.camera_specification.camera_location.grid == grid
            && self.place().sim.to_lowercase() == sim.to_lowercase()
            && self.name.to_lowercase() == name.to_lowercase()
    }
}

/// A record read from a file.
pub fn parse(bytes: &[u8]) -> Result<Scene, Invalid> {
    // the format first: a later one may have another shape
    #[derive(Deserialize)]
    struct Head {
        format: u32,
    }
    let head: Head = serde_json::from_slice(bytes).map_err(|_| Invalid::Format)?;
    if head.format > FORMAT {
        return Err(Invalid::Format);
    }
    let scene: Scene = serde_json::from_slice(bytes).map_err(|_| Invalid::Format)?;
    scene.check()?;
    Ok(scene)
}

fn grid_valid(grid: &str) -> bool {
    match grid.split_once(':') {
        Some(("second-life", name)) => name == "agni" || name == "aditi",
        Some(("opensim", host)) => !host.is_empty() && !host.contains(|c: char| c.is_whitespace() || c == '/'),
        _ => false,
    }
}

/// The record's grid. `region_grid` is the OpenSim grid of the camera's
/// region (`World::grid_of`), None on Second Life and, on OpenSim, until the
/// region said which grid it is on: then there is no grid to record.
pub fn grid_id(choice: &GridChoice, login_uri: &str, region_grid: Option<&str>) -> Option<String> {
    if crate::login_accounts::second_life(choice, login_uri) {
        let beta = *choice == GridChoice::SecondLifeBeta
            || (*choice == GridChoice::Custom
                && aurora_net::login::login_authority(login_uri).is_some_and(|host| host.split('.').any(|label| label == "aditi")));
        Some(format!("second-life:{}", if beta { "aditi" } else { "agni" }))
    } else {
        region_grid.map(|host| format!("opensim:{host}"))
    }
}

/// Yaw, pitch and roll, in degrees, of a camera looking along `forward` with
/// `up` upwards (render space: X east, Y north, Z up).
pub fn orientation(forward: Vec3, up: Vec3) -> CameraOrientation {
    let f = forward.as_dvec3().normalize_or(glam::DVec3::X);
    let up = up.as_dvec3().normalize_or(glam::DVec3::Z);
    // straight up or down the heading is the one the top of the picture has
    let flat = if f.x.hypot(f.y) > 1e-4 {
        glam::DVec2::new(f.x, f.y)
    } else {
        glam::DVec2::new(up.x, up.y) * -f.z.signum()
    };
    let yaw = flat.y.atan2(flat.x);
    let level_right = glam::DVec3::new(yaw.sin(), -yaw.cos(), 0.0);
    let level_up = level_right.cross(f).normalize_or(glam::DVec3::Z);
    let roll = level_up.cross(up).dot(f).atan2(level_up.dot(up));
    CameraOrientation {
        yaw: yaw.to_degrees().rem_euclid(360.0),
        pitch: f.z.clamp(-1.0, 1.0).asin().to_degrees().clamp(-PITCH_LIMIT, PITCH_LIMIT),
        roll: roll.to_degrees(),
    }
}

/// The way a camera of that orientation looks: `orientation` read back.
pub fn forward(o: CameraOrientation) -> Vec3 {
    let (sin_yaw, cos_yaw) = o.yaw.to_radians().sin_cos();
    let (sin_pitch, cos_pitch) = o.pitch.to_radians().sin_cos();
    glam::DVec3::new(cos_yaw * cos_pitch, sin_yaw * cos_pitch, sin_pitch).as_vec3()
}

/// The window's shape as the smallest whole numbers.
pub fn aspect(width: u32, height: u32) -> [u32; 2] {
    let (mut a, mut b) = (width, height);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let d = a.max(1);
    [width / d, height / d]
}

/// The file name, without number and extension, for a Scene called `name`,
/// valid on Windows too.
pub fn file_stem(name: &str) -> String {
    let mut stem = String::new();
    for c in name.trim().chars() {
        let c = if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c };
        if stem.len() + c.len_utf8() > STEM_BYTES {
            break;
        }
        stem.push(c);
    }
    let mut stem = stem.trim_end_matches(['.', ' ']).to_owned();
    // CON, NUL, COM1… are devices on Windows, with any extension
    let first = stem.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (first.len() == 4 && (first.starts_with("COM") || first.starts_with("LPT")) && first.ends_with(|c: char| c.is_ascii_digit()));
    if stem.is_empty() || stem.starts_with('.') || device {
        stem.insert(0, '_');
    }
    stem
}

/// A file name no file of `taken` (lower case) has.
fn free_file_name(name: &str, taken: &HashSet<String>) -> String {
    let stem = file_stem(name);
    let mut file = format!("{stem}.{EXTENSION}");
    let mut n = 2;
    while taken.contains(&file.to_lowercase()) {
        file = format!("{stem} {n}.{EXTENSION}");
        n += 1;
    }
    file
}

/// A Scene and the file that holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub file: String,
    pub scene: Scene,
}

/// Why a change was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Another Scene of this grid and region has the name.
    NameTaken(String),
    Invalid(Invalid),
    /// The Scene is no longer in the folder.
    Gone,
    Io(String),
}

impl Refused {
    /// What the log gets: a taken name is a Scene's, and may be a place's.
    pub fn logged(&self) -> String {
        match self {
            Refused::NameTaken(_) => "the name is taken".to_owned(),
            other => format!("{other:?}"),
        }
    }
}

impl From<io::Error> for Refused {
    fn from(e: io::Error) -> Self {
        Refused::Io(e.to_string())
    }
}

/// The folder's Scenes, by name. A file that is not a Scene is logged and
/// left as it is.
pub fn load(dir: &Path) -> io::Result<Vec<Entry>> {
    let files = match std::fs::read_dir(dir) {
        Ok(files) => files,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    for found in files {
        let path = found?.path();
        if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case(EXTENSION)) {
            continue;
        }
        let Some(file) = path.file_name().and_then(|f| f.to_str()).map(str::to_owned) else {
            continue;
        };
        match read(&path) {
            Ok(scene) => entries.push(Entry { file, scene }),
            // (no file name: it is made from the Scene's, often a place)
            Err(why) => log::warn!("scenes: a file is not read: {why}"),
        }
    }
    entries.sort_by_cached_key(|e| (e.scene.name.to_lowercase(), e.file.clone()));
    Ok(entries)
}

/// How the log calls a Scene's file: its path holds the Scene's name, often a
/// place, and the log names neither.
pub const LOG_NAME: &str = "a Scene's file";

fn read(path: &Path) -> Result<Scene, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > FILE_LIMIT {
        return Err(format!("{size} bytes"));
    }
    // (an antivirus may hold a file just written)
    let bytes = match crate::atomic_file::read_published_as(path, LOG_NAME) {
        Published::Bytes(bytes) => bytes,
        Published::Absent => return Err("absent".to_owned()),
        Published::Refused(e) => return Err(e.to_string()),
    };
    parse(&bytes).map_err(|why| format!("{why:?}"))
}

fn write(path: &Path, scene: &Scene) -> Result<(), Refused> {
    let bytes = serde_json::to_vec_pretty(scene).map_err(|e| Refused::Io(e.to_string()))?;
    crate::atomic_file::write_as(path, &bytes, LOG_NAME)?;
    Ok(())
}

/// Write `scene`. A Scene of the same name, grid and region is written over
/// when `replace`, else the save is refused.
pub fn save(dir: &Path, scene: &Scene, replace: bool) -> Result<(), Refused> {
    scene.check().map_err(Refused::Invalid)?;
    std::fs::create_dir_all(dir)?;
    let at = &scene.camera_specification.camera_location;
    let mut same: Vec<Entry> = load(dir)?
        .into_iter()
        .filter(|e| e.scene.same_place_and_name(&scene.name, &at.grid, scene.place().sim))
        .collect();
    // of two in older files, the one whose camera was over the same region
    let nearest = same.iter().position(|e| e.scene.camera_specification.camera_location.sim == at.sim);
    let existing = (!same.is_empty()).then(|| same.swap_remove(nearest.unwrap_or(0)));
    let file = match existing {
        Some(entry) if replace => entry.file,
        Some(entry) => return Err(Refused::NameTaken(entry.scene.name)),
        None => {
            // every file counts, the unreadable ones too
            let taken: HashSet<String> = std::fs::read_dir(dir)?
                .filter_map(|f| f.ok()?.file_name().into_string().ok())
                .map(|f| f.to_lowercase())
                .collect();
            free_file_name(&scene.name, &taken)
        }
    };
    write(&dir.join(file), scene)
}

/// Give the Scene in `file` another name. The file keeps its name: the one
/// inside it is what counts.
pub fn rename(dir: &Path, file: &str, name: &str) -> Result<(), Refused> {
    let entries = load(dir)?;
    let mut scene = entries.iter().find(|e| e.file == file).ok_or(Refused::Gone)?.scene.clone();
    let grid = &scene.camera_specification.camera_location.grid;
    if let Some(other) = entries
        .iter()
        .find(|e| e.file != file && e.scene.same_place_and_name(name.trim(), grid, scene.place().sim))
    {
        return Err(Refused::NameTaken(other.scene.name.clone()));
    }
    scene.name = name.trim().to_owned();
    scene.check().map_err(Refused::Invalid)?;
    write(&dir.join(file), &scene)
}

pub fn delete(dir: &Path, file: &str) -> Result<(), Refused> {
    match std::fs::remove_file(dir.join(file)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Refused::Gone),
        other => Ok(other?),
    }
}

/// The farthest from a region's corner a camera or avatar may be recorded.
const COORDINATE_LIMIT: f64 = 1.0e6;

/// The farthest the corner of the camera's sim is taken to be from that of
/// the avatar's: more than any camera flies ahead, large OpenSim regions
/// included.
pub const SIM_OFFSET_LIMIT: f64 = 1.0e4;

/// The longest grid or region name a file from elsewhere may hold.
const PLACE_LIMIT: usize = 255;

/// Control characters, line separators and what reorders text.
fn hidden_char(c: char) -> bool {
    // (not the joiners U+200C and U+200D: emoji and some scripts need them)
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// `name` on one line, nothing hidden in it, within the window's limit.
pub fn plain_name(name: &str) -> String {
    let name: String = name.trim().chars().filter(|c| !hidden_char(*c)).take(NAME_LIMIT).collect();
    name.trim().to_owned()
}

/// The Scene as a file to hand on: what the record names and no more, the
/// avatar's place only `with_avatar`.
pub fn to_file(scene: &Scene, with_avatar: bool) -> Result<Vec<u8>, Invalid> {
    let mut scene = scene.clone();
    scene.name = plain_name(&scene.name);
    if !with_avatar {
        scene.local_only_content.me_avatar = None;
    }
    scene.check()?;
    serde_json::to_vec_pretty(&scene).map_err(|_| Invalid::Format)
}

/// The Scene a file from elsewhere holds, its name cleaned. Unknown fields
/// are dropped.
pub fn from_file(path: &Path) -> Result<Scene, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(FILE_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err("too large".to_owned());
    }
    let mut scene = parse(&bytes).map_err(|why| format!("{why:?}"))?;
    scene.name = plain_name(&scene.name);
    scene.check().map_err(|why| format!("{why:?}"))?;
    // the places are shown in the list and in notices
    let at = &scene.camera_specification.camera_location;
    let avatar = scene.local_only_content.me_avatar.as_ref().map(|me| me.sim.as_str());
    if [Some(at.grid.as_str()), Some(at.sim.as_str()), avatar]
        .into_iter()
        .flatten()
        .any(|place| place.len() > PLACE_LIMIT || place.contains(hidden_char))
    {
        return Err("a place name".to_owned());
    }
    Ok(scene)
}

/// Keep `scene` beside those saved: none is replaced, a taken name gets a
/// number, and `scene` leaves with the name it was given.
pub fn add(dir: &Path, scene: &mut Scene) -> Result<(), Refused> {
    let name = scene.name.clone();
    let mut n = 1;
    loop {
        match save(dir, scene, false) {
            Err(Refused::NameTaken(_)) => {}
            done => return done,
        }
        n += 1;
        let number = format!(" ({n})");
        let base: String = name.chars().take(NAME_LIMIT - number.len()).collect();
        scene.name = format!("{}{number}", base.trim_end());
    }
}

/// What is asked of the folder.
#[derive(Debug)]
pub enum Request {
    Load,
    Save {
        scene: Box<Scene>,
        replace: bool,
    },
    /// A Scene from a file (`add`); the answer has the name it got.
    Add {
        scene: Box<Scene>,
    },
    Rename {
        file: String,
        name: String,
    },
    Delete {
        file: String,
    },
}

/// What came of a request: the folder as it is now.
pub struct Reply {
    dir: PathBuf,
    pub request: Request,
    pub refused: Option<Refused>,
    entries: Option<Vec<Entry>>,
}

struct Worker {
    requests: Option<Sender<(PathBuf, Request)>>,
    replies: Receiver<Reply>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // the changes asked are made before the viewer ends
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Worker {
    fn start() -> io::Result<Worker> {
        let (requests, asked) = crossbeam_channel::unbounded::<(PathBuf, Request)>();
        let (answer, replies) = crossbeam_channel::unbounded();
        let thread = std::thread::Builder::new().name("aurora-scenes".into()).spawn(move || {
            for (dir, mut request) in asked {
                let done = match &mut request {
                    Request::Load => Ok(()),
                    Request::Save { scene, replace } => save(&dir, scene, *replace),
                    Request::Add { scene } => add(&dir, scene),
                    Request::Rename { file, name } => rename(&dir, file, name),
                    Request::Delete { file } => delete(&dir, file),
                };
                let mut refused = done.err();
                let entries = match load(&dir) {
                    Ok(entries) => Some(entries),
                    Err(e) => {
                        refused.get_or_insert(e.into());
                        None
                    }
                };
                let reply = Reply {
                    dir,
                    request,
                    refused,
                    entries,
                };
                if answer.send(reply).is_err() {
                    break;
                }
            }
        })?;
        Ok(Worker {
            requests: Some(requests),
            replies,
            thread: Some(thread),
        })
    }
}

/// The Scenes of the account logged in, read and written off the frame
/// thread.
#[derive(Default)]
pub struct Store {
    dir: Option<PathBuf>,
    worker: Option<Worker>,
    entries: Vec<Entry>,
    /// The folder could not be read: the next `follow` asks again.
    unread: bool,
}

impl Store {
    /// Use the folder `dir`: read it when it is not the one in use (another
    /// account).
    pub fn follow(&mut self, dir: PathBuf) -> io::Result<()> {
        if self.unread || self.dir.as_ref() != Some(&dir) {
            self.dir = Some(dir);
            self.unread = false;
            self.entries.clear();
            self.ask(Request::Load)?;
        }
        Ok(())
    }

    pub fn ask(&mut self, request: Request) -> io::Result<()> {
        let Some(dir) = self.dir.clone() else {
            return Ok(());
        };
        if self.worker.is_none() {
            self.worker = Some(Worker::start()?);
        }
        let sent = self
            .worker
            .as_ref()
            .and_then(|w| w.requests.as_ref())
            .is_some_and(|r| r.send((dir, request)).is_ok());
        if sent {
            Ok(())
        } else {
            self.worker = None;
            Err(io::Error::other("the Scenes thread stopped"))
        }
    }

    /// The account leaves: its list goes, and what is still answered about it
    /// is not told to the next one. The changes asked are made all the same.
    pub fn session_ended(&mut self) {
        self.dir = None;
        self.entries.clear();
    }

    /// The next answer about the folder in use, its list taken in.
    pub fn poll(&mut self) -> Option<Reply> {
        loop {
            let mut reply = self.worker.as_ref()?.replies.try_recv().ok()?;
            if Some(&reply.dir) != self.dir.as_ref() {
                continue;
            }
            match reply.entries.take() {
                Some(entries) => self.entries = entries,
                None => self.unread = true,
            }
            return Some(reply);
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The avatar in "Avatar Region", the camera over "Example Region".
    fn over_the_neighbour(name: &str, offset: Option<[f64; 2]>) -> Scene {
        let mut scene = scene(name);
        scene.local_only_content.me_avatar = Some(AvatarLocation {
            sim: "Avatar Region".to_owned(),
            x: 10.0,
            y: 20.0,
            z: 30.0,
            camera_sim_offset: offset,
        });
        scene
    }

    #[test]
    fn the_way_to_the_cameras_sim_is_read_as_untrusted() {
        assert_eq!(scene("One").camera_sim_offset(), Some([0.0; 2]));
        let mut one = over_the_neighbour("One", None);
        assert_eq!(one.camera_sim_offset(), None, "an older file");
        one.local_only_content.me_avatar.as_mut().unwrap().sim = "EXAMPLE region".to_owned();
        assert_eq!(one.camera_sim_offset(), Some([0.0; 2]), "one sim for both");
        let kept = over_the_neighbour("One", Some([256.0, -256.0]));
        assert_eq!(kept.camera_sim_offset(), Some([256.0, -256.0]));
        assert_eq!(parse(&to_file(&kept, true).unwrap()), Ok(kept.clone()));
        assert!(!String::from_utf8_lossy(&to_file(&kept, false).unwrap()).contains("offset"));
        for bad in [[f64::NAN, 0.0], [0.0, f64::INFINITY], [-1.0e5, 0.0]] {
            assert_eq!(over_the_neighbour("One", Some(bad)).camera_sim_offset(), None, "{bad:?}");
        }
        for bad in ["\"far\"", "[1]", "[1, 2, 3]", "[1, \"2\"]", "null", "{}"] {
            let mut value = serde_json::to_value(&kept).unwrap();
            value["local_only_content"]["me_avatar"]["camera_sim_offset"] = serde_json::from_str(bad).unwrap();
            let read = parse(&serde_json::to_vec(&value).unwrap());
            assert_eq!(read, Ok(over_the_neighbour("One", None)), "{bad}");
        }
    }

    #[test]
    fn two_older_scenes_of_one_name_and_place_both_stay() {
        let dir = Folder::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let first = over_the_neighbour("Harbour", None);
        let mut second = first.clone();
        second.camera_specification.camera_location.sim = "Other Region".to_owned();
        // as an older build wrote them: a name counted by the camera's region
        for (file, scene) in [("Harbour.json", &first), ("Harbour 2.json", &second)] {
            std::fs::write(dir.0.join(file), serde_json::to_vec_pretty(scene).unwrap()).unwrap();
        }
        let bytes = |file: &str| std::fs::read(dir.0.join(file)).unwrap();
        let written = (bytes("Harbour.json"), bytes("Harbour 2.json"));
        assert_eq!(load(&dir.0).unwrap().len(), 2, "both shown");
        // a third of that name is asked about, and nothing is written
        assert!(matches!(save(&dir.0, &second, false), Err(Refused::NameTaken(_))));
        assert_eq!((bytes("Harbour.json"), bytes("Harbour 2.json")), written);
        // "Replace" takes the one of the same camera region
        let mut again = second.clone();
        again.camera_specification.camera_field_of_view = 45.0;
        save(&dir.0, &again, true).unwrap();
        assert_eq!(bytes("Harbour.json"), written.0);
        assert_eq!(parse(&bytes("Harbour 2.json")), Ok(again));
        // each can be renamed and deleted for itself
        rename(&dir.0, "Harbour.json", "Pier").unwrap();
        delete(&dir.0, "Harbour 2.json").unwrap();
        let left = load(&dir.0).unwrap();
        assert_eq!((left.len(), left[0].scene.name.as_str()), (1, "Pier"));
    }

    #[test]
    fn an_answer_about_an_account_left_is_not_told_to_the_next() {
        let (one, other) = (Folder::new(), Folder::new());
        let mut store = Store::default();
        store.follow(one.0.clone()).unwrap();
        for _ in 0..2 {
            let scene = Box::new(scene("Harbour"));
            store.ask(Request::Save { scene, replace: false }).unwrap();
        }
        store.session_ended();
        // (the first frame of the next session, before its folder is known)
        assert!(store.poll().is_none());
        store.follow(other.0.clone()).unwrap();
        let reply = loop {
            if let Some(reply) = store.poll() {
                break reply;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(reply.dir, other.0, "the first answer told is about its own folder");
        assert!(matches!(reply.request, Request::Load) && reply.refused.is_none());
        assert!(store.entries().is_empty() && store.poll().is_none());
        assert_eq!(std::fs::read_dir(&one.0).unwrap().count(), 1, "saved all the same");
    }

    #[test]
    fn a_file_to_hand_on_holds_the_avatar_only_when_asked_and_loads_beside() {
        let dir = Folder::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let mut saved = scene("Har\u{202e}bour");
        saved.local_only_content.me_avatar = Some(AvatarLocation {
            sim: "Elsewhere".to_owned(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            camera_sim_offset: None,
        });
        let path = dir.0.join("handed-on.json");
        let without = to_file(&saved, false).unwrap();
        assert!(!String::from_utf8_lossy(&without).contains("Elsewhere"));
        assert!(String::from_utf8_lossy(&to_file(&saved, true).unwrap()).contains("Elsewhere"));
        std::fs::write(&path, &without).unwrap();
        let folder = dir.0.join("scenes");
        for wanted in ["Harbour", "Harbour (2)", "Harbour (3)"] {
            let mut read = from_file(&path).unwrap();
            add(&folder, &mut read).unwrap();
            assert_eq!(read.name, wanted);
        }
        assert_eq!(load(&folder).unwrap().len(), 3);
        // a long name makes room for its number
        let mut long = scene(&"x".repeat(NAME_LIMIT));
        add(&folder, &mut long.clone()).unwrap();
        add(&folder, &mut long).unwrap();
        assert_eq!(long.name.chars().count(), NAME_LIMIT);
        assert!(long.name.ends_with(" (2)"));
    }

    #[test]
    fn a_file_that_is_not_a_scene_is_not_loaded() {
        let dir = Folder::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("other.json");
        let mut hidden = scene("Fine");
        hidden.camera_specification.camera_location.sim = "Two\nlines".to_owned();
        for bytes in [
            b"{}".to_vec(),
            vec![b' '; FILE_LIMIT as usize + 1],
            serde_json::to_vec(&hidden).unwrap(),
            serde_json::to_vec(&scene("\u{202e}")).unwrap(),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert!(from_file(&path).is_err());
        }
    }

    #[test]
    fn a_file_cut_off_in_the_middle_is_not_loaded() {
        let dir = Folder::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("cut.json");
        let whole = to_file(&scene("Fine"), true).unwrap();
        for end in 0..whole.len() {
            assert!(parse(&whole[..end]).is_err(), "cut at {end}");
        }
        std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
        assert!(from_file(&path).is_err());
        // the same file, whole, is one the viewer reads
        std::fs::write(&path, &whole).unwrap();
        assert!(from_file(&path).is_ok());
    }

    pub(crate) fn scene(name: &str) -> Scene {
        Scene {
            format: FORMAT,
            name: name.to_owned(),
            camera_specification: CameraSpecification {
                camera_location: CameraLocation {
                    grid: "second-life:agni".to_owned(),
                    sim: "Example Region".to_owned(),
                    x: 128.4,
                    y: 64.25,
                    z: 27.1,
                },
                camera_orientation: CameraOrientation {
                    yaw: 90.0,
                    pitch: -5.0,
                    roll: 0.0,
                },
                camera_field_of_view: 60.0,
                frustum_aspect_ratio: [16, 9],
                frustum_draw_distance: 128.0,
            },
            local_only_content: LocalOnlyContent::default(),
        }
    }

    /// A folder of the test's own, removed at its end.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            Folder(std::env::temp_dir().join(format!("aurora-scenes-{}", uuid::Uuid::new_v4())))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_scene_reads_back_as_written() {
        let dir = Folder::new();
        let mut saved = scene("Harbour");
        saved.local_only_content.me_avatar = Some(AvatarLocation {
            sim: "Next Region".to_owned(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            camera_sim_offset: None,
        });
        save(&dir.0, &saved, false).unwrap();
        let entries = load(&dir.0).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file, "Harbour.json");
        assert_eq!(entries[0].scene, saved);
    }

    #[test]
    fn the_file_has_the_record_keys() {
        let text = serde_json::to_string(&scene("a")).unwrap();
        for key in [
            "format",
            "name",
            "camera_specification",
            "camera_location",
            "camera_orientation",
            "camera_field_of_view",
            "frustum_aspect_ratio",
            "frustum_draw_distance",
            "local_only_content",
        ] {
            assert!(text.contains(&format!("\"{key}\"")), "{key}");
        }
        assert!(!text.contains("me_avatar"));
    }

    #[test]
    fn bad_and_out_of_range_records_are_refused() {
        type Spoil = fn(&mut Scene);
        let cases: [(Spoil, Invalid); 13] = [
            (|s| s.format = 2, Invalid::Format),
            (|s| s.name = "  ".to_owned(), Invalid::Name),
            (|s| s.camera_specification.camera_location.grid = "agni".to_owned(), Invalid::Grid),
            (|s| s.camera_specification.camera_location.sim.clear(), Invalid::Sim),
            (|s| s.camera_specification.camera_location.x = f64::NAN, Invalid::Position),
            (|s| s.camera_specification.camera_location.x = 1e300, Invalid::Position),
            (|s| s.camera_specification.camera_orientation.yaw = 1e300, Invalid::Orientation),
            (|s| s.camera_specification.camera_orientation.pitch = 89.0, Invalid::Orientation),
            (|s| s.camera_specification.camera_orientation.roll = 181.0, Invalid::Orientation),
            (|s| s.camera_specification.camera_field_of_view = 4.0, Invalid::FieldOfView),
            (|s| s.camera_specification.frustum_aspect_ratio = [13, 1], Invalid::Aspect),
            (|s| s.camera_specification.frustum_aspect_ratio = [0, 0], Invalid::Aspect),
            (|s| s.camera_specification.frustum_draw_distance = 2000.0, Invalid::DrawDistance),
        ];
        for (spoil, why) in cases {
            let mut s = scene("a");
            spoil(&mut s);
            assert_eq!(s.check(), Err(why));
        }
        assert_eq!(parse(b"not json"), Err(Invalid::Format));
        assert_eq!(parse(br#"{"format":2,"something":"else"}"#), Err(Invalid::Format));
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let mut value = serde_json::to_value(scene("a")).unwrap();
        value["later"] = serde_json::json!(1);
        value["local_only_content"]["my_lights"] = serde_json::json!([]);
        assert_eq!(parse(&serde_json::to_vec(&value).unwrap()), Ok(scene("a")));
    }

    /// A Scene file that holds My Lights (made up) opens from its folder
    /// without an error: they are left out, the rest stays.
    #[test]
    fn a_scene_saved_with_my_lights_opens_without_them() {
        let dir = Folder::new();
        let mut saved = scene("Harbour");
        saved.local_only_content.me_avatar = Some(AvatarLocation {
            sim: "Next Region".to_owned(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            camera_sim_offset: None,
        });
        let mut value = serde_json::to_value(&saved).unwrap();
        value["local_only_content"]["my_lights"] = serde_json::json!([{"id": 1, "name": "made up"}]);
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("Harbour.json"), serde_json::to_vec(&value).unwrap()).unwrap();
        let entries = load(&dir.0).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].scene, saved);
    }

    #[test]
    fn the_log_does_not_get_a_taken_name() {
        assert!(!Refused::NameTaken("Harbour".to_owned()).logged().contains("Harbour"));
        assert!(Refused::Gone.logged().contains("Gone"));
    }

    #[test]
    fn a_name_is_used_once_per_grid_and_region() {
        let dir = Folder::new();
        save(&dir.0, &scene("Harbour"), false).unwrap();
        assert_eq!(
            save(&dir.0, &scene("HARBOUR"), false),
            Err(Refused::NameTaken("Harbour".to_owned()))
        );
        let mut elsewhere = scene("Harbour");
        elsewhere.camera_specification.camera_location.sim = "Other".to_owned();
        save(&dir.0, &elsewhere, false).unwrap();
        let mut again = scene("harbour");
        again.camera_specification.camera_field_of_view = 45.0;
        save(&dir.0, &again, true).unwrap();
        let entries = load(&dir.0).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|e| e.file == "Harbour.json" && e.scene == again));
        assert!(entries.iter().any(|e| e.file == "Harbour 2.json" && e.scene == elsewhere));
    }

    #[test]
    fn rename_and_delete() {
        let dir = Folder::new();
        save(&dir.0, &scene("One"), false).unwrap();
        save(&dir.0, &scene("Two"), false).unwrap();
        assert_eq!(rename(&dir.0, "One.json", "two"), Err(Refused::NameTaken("Two".to_owned())));
        assert_eq!(rename(&dir.0, "One.json", " "), Err(Refused::Invalid(Invalid::Name)));
        rename(&dir.0, "One.json", "one").unwrap();
        rename(&dir.0, "One.json", "Three").unwrap();
        let names: Vec<_> = load(&dir.0).unwrap().into_iter().map(|e| (e.file, e.scene.name)).collect();
        assert_eq!(
            names,
            [
                ("One.json".to_owned(), "Three".to_owned()),
                ("Two.json".to_owned(), "Two".to_owned())
            ]
        );
        delete(&dir.0, "One.json").unwrap();
        assert_eq!(delete(&dir.0, "One.json"), Err(Refused::Gone));
        assert_eq!(rename(&dir.0, "One.json", "x"), Err(Refused::Gone));
        assert_eq!(load(&dir.0).unwrap().len(), 1);
    }

    #[test]
    fn an_unreadable_file_is_neither_listed_nor_written_over() {
        let dir = Folder::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("Harbour.json"), "broken").unwrap();
        assert!(load(&dir.0).unwrap().is_empty());
        save(&dir.0, &scene("Harbour"), false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.0.join("Harbour.json")).unwrap(), "broken");
        assert_eq!(load(&dir.0).unwrap()[0].file, "Harbour 2.json");
    }

    #[test]
    fn file_names_are_valid_on_windows() {
        assert_eq!(file_stem(r#"a<b>c:d"e/f\g|h?i*j"#), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(file_stem("dots... "), "dots");
        assert_eq!(file_stem("con"), "_con");
        assert_eq!(file_stem("Com1.backup"), "_Com1.backup");
        assert_eq!(file_stem("Console"), "Console");
        assert_eq!(file_stem("..."), "_");
        assert_eq!(file_stem(".."), "_");
        assert!(file_stem(&"é".repeat(200)).len() <= STEM_BYTES);
    }

    #[test]
    fn grid_identity() {
        let uri = "http://grid.example:8002/";
        assert_eq!(grid_id(&GridChoice::SecondLife, "", None).as_deref(), Some("second-life:agni"));
        assert_eq!(grid_id(&GridChoice::SecondLifeBeta, "", None).as_deref(), Some("second-life:aditi"));
        assert_eq!(
            grid_id(&GridChoice::Custom, "https://login.aditi.lindenlab.com/cgi-bin/login.cgi", None).as_deref(),
            Some("second-life:aditi")
        );
        assert_eq!(
            grid_id(&GridChoice::Custom, uri, Some("grid.example:8002")).as_deref(),
            Some("opensim:grid.example:8002")
        );
        // OpenSim before the region said its grid: never taken for Second Life
        assert_eq!(grid_id(&GridChoice::Custom, uri, None), None);
    }

    #[test]
    fn orientation_reads_back_yaw_pitch_and_roll() {
        for (yaw, pitch, roll) in [(0.0, 0.0, 0.0), (90.0, -5.0, 10.0), (225.0, 45.0, -120.0), (359.0, -80.0, 179.0)] {
            let (y, p) = (f32::to_radians(yaw), f32::to_radians(pitch));
            let forward = Vec3::new(y.cos() * p.cos(), y.sin() * p.cos(), p.sin());
            let right = Vec3::new(y.sin(), -y.cos(), 0.0);
            let level_up = right.cross(forward);
            // Camera::view_up: the roll turns the up vector about the view
            let up = glam::Quat::from_axis_angle(forward, f32::to_radians(roll)) * level_up;
            let o = orientation(forward, up);
            assert!((o.yaw - f64::from(yaw)).abs() < 0.01, "{o:?}");
            assert!((o.pitch - f64::from(pitch)).abs() < 0.01, "{o:?}");
            assert!((o.roll - f64::from(roll)).abs() < 0.01, "{o:?}");
        }
        // straight down, the top of the picture to the north
        let o = orientation(Vec3::NEG_Z, Vec3::Y);
        assert!((o.yaw - 90.0).abs() < 0.01 && o.pitch == -PITCH_LIMIT, "{o:?}");
    }

    #[test]
    fn a_folder_that_could_not_be_read_is_asked_for_again() {
        let answer = |store: &mut Store| {
            let start = std::time::Instant::now();
            loop {
                match store.poll() {
                    Some(reply) => return reply.refused,
                    None => std::thread::yield_now(),
                }
                assert!(start.elapsed().as_secs() < 20, "no answer");
            }
        };
        let dir = Folder::new();
        // a file where the folder should be
        std::fs::write(&dir.0, b"").unwrap();
        let mut store = Store::default();
        store.follow(dir.0.clone()).unwrap();
        assert!(matches!(answer(&mut store), Some(Refused::Io(_))));
        std::fs::remove_file(&dir.0).unwrap();
        save(&dir.0, &scene("a"), false).unwrap();
        store.follow(dir.0.clone()).unwrap();
        assert_eq!(answer(&mut store), None);
        assert_eq!(store.entries().len(), 1);
    }

    #[test]
    fn aspect_is_reduced() {
        assert_eq!(aspect(1920, 1080), [16, 9]);
        assert_eq!(aspect(1280, 1024), [5, 4]);
        assert_eq!(aspect(0, 0), [0, 0]);
    }

    #[test]
    fn the_store_answers_with_the_folder() {
        let dir = Folder::new();
        let mut store = Store::default();
        store.follow(dir.0.clone()).unwrap();
        store
            .ask(Request::Save {
                scene: Box::new(scene("a")),
                replace: false,
            })
            .unwrap();
        let mut replies = 0;
        let start = std::time::Instant::now();
        while replies < 2 && start.elapsed().as_secs() < 20 {
            match store.poll() {
                Some(reply) => {
                    assert_eq!(reply.refused, None);
                    replies += 1;
                }
                None => std::thread::yield_now(),
            }
        }
        assert_eq!(store.entries().len(), 1);
    }
}
