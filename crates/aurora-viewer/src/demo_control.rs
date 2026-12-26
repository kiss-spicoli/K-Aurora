//! `AURORA_DEMO_CONTROL=<file>`: a running demo viewer takes commands appended
//! to that file, so a test can change a setting and capture the result
//! without a launch per value. Demo mode only, no network port; the settings
//! file is never written while it is on.
//!
//! One command per line, answered in `<file>.out`:
//! `set <dotted.path> <json>`, `sky <field> <json>`, `water <field> <json>`,
//! `look ...` (where the looks are built), `camera aim ...`, `camera move ...`,
//! `get <key>`, `capture <file.png>`, `quit`. `sky` sets one control of the
//! Personal Lighting window. `camera` and `get` name the unit of every number
//! (`yaw_deg=`, `x_m=`); see docs/TESTING.md, AURORA_DEMO_CONTROL.

use std::io::Write;
use std::path::{Path, PathBuf};

use glam::{Vec2, Vec3};

use crate::settings::Settings;
use crate::ui::environment::{SLIDER_SCALE_GLOW_B, SLIDER_SCALE_GLOW_R, azimuth_elevation, rotation_from};
use crate::world::eep::{SkyFrame, WaterFrame};

/// Frames between two looks at the file.
pub const POLL_FRAMES: u64 = 10;

/// Frames drawn after a `capture` command before the picture is taken, for
/// temporal effects to settle.
pub const SETTLE_FRAMES: u64 = 30;

#[derive(Debug, PartialEq)]
pub enum Command {
    Set(String, serde_json::Value),
    Look(LookVerb),
    Sky(String, serde_json::Value),
    Water(String, serde_json::Value),
    Camera(CameraVerb),
    Get(Query),
    Capture(PathBuf),
    Quit,
}

/// What a `look` line asks of the looks (`looks/mod.rs`).
#[derive(Debug, PartialEq)]
pub enum LookVerb {
    /// The Calibration Reference on or off (`set_reference`).
    Reference(bool),
    /// A saved look, by name (`apply`).
    Apply(String),
    /// The shared environment over the Reference (`load_shared`).
    Shared,
    /// What the last load replaced, or the load again (`undo_load`).
    Undo,
    /// The look shown, kept under a name (`save`).
    Save(String),
    /// A saved look forgotten (`delete`).
    Delete(String),
    /// A saved look, saved to this file (`share::export`).
    Export(String, PathBuf),
    /// This look file, loaded into the saved looks (`share::import`).
    Import(PathBuf),
    /// What a saved look changes (`compare`), against another one or the
    /// Reference.
    Differences(String, Option<String>),
    /// The same list, opened in the Looks window.
    Compare(String, Option<String>),
    /// A sky of the demo's inventory by its asset, as the environment
    /// window picks one.
    Sky(uuid::Uuid),
    /// The Reference's state, the time button lit and My Lights.
    State,
    /// A time of day button (`time <1-4>`), or the shared sky (`time 0`).
    Time(u8),
    /// The My Lights switch.
    Lights(bool),
    /// The save question answered: save under a name, skip (`Some(None)`) or
    /// keep the Reference on (None).
    Answer(Option<Option<String>>),
}

/// What a `camera` line asks of the view. Units are in the names: compass
/// degrees for the yaw (0 = north, +y; 90 = east, +x; clockwise seen from
/// above), degrees up for the pitch, metres in the main region's coordinates
/// (x east, y north, z up; the render space while the agent is in it).
#[derive(Debug, PartialEq)]
pub enum CameraVerb {
    Aim(Aim),
    Move(Move),
}

#[derive(Debug, PartialEq)]
pub enum Aim {
    /// `camera aim yaw_deg=<n> pitch_deg=<n>`
    Angles { yaw_deg: f32, pitch_deg: f32 },
    /// `camera aim by yaw_deg=<n> pitch_deg=<n>`: turned from where it looks.
    By { yaw_deg: f32, pitch_deg: f32 },
    /// `camera aim sun|moon`: at the body of the sky drawn.
    Body(Body),
    /// `camera aim point x_m=<n> y_m=<n> z_m=<n>`
    Point(Vec3),
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Body {
    Sun,
    Moon,
}

#[derive(Debug, PartialEq)]
pub enum Move {
    /// `camera move x_m=<n> y_m=<n> z_m=<n>`
    To(Vec3),
    /// `camera move by dx_m=<n> dy_m=<n> dz_m=<n>`
    By(Vec3),
}

/// What a `get` line reads.
#[derive(Debug, PartialEq)]
pub enum Query {
    /// A settings path, as `set` takes it.
    Setting(String),
    /// A sky control, as `sky` takes it.
    Sky(String),
    /// A water control, as `water` takes it.
    Water(String),
    CameraPosition,
    CameraOrientation,
}

pub struct Control {
    file: PathBuf,
    /// Bytes of the file already taken: whole lines only.
    taken: usize,
}

impl Control {
    pub fn from_env() -> Option<Self> {
        std::env::var_os("AURORA_DEMO_CONTROL").map(|f| Self { file: f.into(), taken: 0 })
    }

    /// The commands of the lines completed since the last call; a line that
    /// is none is answered with its error.
    pub fn poll(&mut self) -> Vec<Command> {
        let Ok(bytes) = std::fs::read(&self.file) else {
            return Vec::new();
        };
        let new = bytes.get(self.taken..).unwrap_or_default();
        let Some(end) = new.iter().rposition(|b| *b == b'\n') else {
            return Vec::new();
        };
        let lines = String::from_utf8_lossy(&new[..end]).into_owned();
        self.taken += end + 1;
        let mut commands = Vec::new();
        for line in lines.lines().map(str::trim).filter(|l| !l.is_empty()) {
            match parse(line) {
                Ok(c) => commands.push(c),
                Err(e) => self.answer(&format!("error {line}: {e}")),
            }
        }
        commands
    }

    pub fn answer(&self, line: &str) {
        let mut name = self.file.clone().into_os_string();
        name.push(".out");
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(Path::new(&name))
            .and_then(|mut f| writeln!(f, "{line}"));
        if let Err(e) = written {
            log::warn!("demo control: no answer written: {e}");
        }
    }
}

fn parse(line: &str) -> Result<Command, String> {
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    match verb {
        "set" => {
            let (path, value) = rest.split_once(' ').ok_or("set <path> <json>")?;
            let value = serde_json::from_str(value.trim()).map_err(|e| e.to_string())?;
            Ok(Command::Set(path.to_owned(), value))
        }
        "look" => match rest.split_once(' ').map_or((rest, ""), |(v, n)| (v, n.trim())) {
            ("reference", "on") => Ok(Command::Look(LookVerb::Reference(true))),
            ("reference", "off") => Ok(Command::Look(LookVerb::Reference(false))),
            ("shared", "") => Ok(Command::Look(LookVerb::Shared)),
            ("undo", "") => Ok(Command::Look(LookVerb::Undo)),
            ("state", "") => Ok(Command::Look(LookVerb::State)),
            ("time", n) if n.parse::<u8>().is_ok_and(|n| n <= 4) => Ok(Command::Look(LookVerb::Time(n.parse().unwrap_or_default()))),
            ("lights", "on") => Ok(Command::Look(LookVerb::Lights(true))),
            ("lights", "off") => Ok(Command::Look(LookVerb::Lights(false))),
            ("answer", "skip") => Ok(Command::Look(LookVerb::Answer(Some(None)))),
            ("answer", "cancel") => Ok(Command::Look(LookVerb::Answer(None))),
            ("answer", rest) if rest.starts_with("save ") => Ok(Command::Look(LookVerb::Answer(Some(Some(rest[5..].trim().to_owned()))))),
            ("apply", name) if !name.is_empty() => Ok(Command::Look(LookVerb::Apply(name.to_owned()))),
            ("save", name) if !name.is_empty() => Ok(Command::Look(LookVerb::Save(name.to_owned()))),
            ("delete", name) if !name.is_empty() => Ok(Command::Look(LookVerb::Delete(name.to_owned()))),
            ("export", rest) if rest.contains('|') => {
                let (name, path) = rest.split_once('|').unwrap_or_default();
                Ok(Command::Look(LookVerb::Export(name.trim().to_owned(), PathBuf::from(path.trim()))))
            }
            ("import", path) if !path.is_empty() => Ok(Command::Look(LookVerb::Import(PathBuf::from(path)))),
            ("sky", id) if uuid::Uuid::parse_str(id).is_ok() => Ok(Command::Look(LookVerb::Sky(uuid::Uuid::parse_str(id).unwrap_or_default()))),
            ("compare", names) if !names.is_empty() => {
                let (name, other) = match names.split_once('|') {
                    Some((name, other)) => (name.trim(), Some(other.trim().to_owned())),
                    None => (names, None),
                };
                Ok(Command::Look(LookVerb::Compare(name.to_owned(), other)))
            }
            ("differences", names) if !names.is_empty() => {
                let (name, other) = match names.split_once('|') {
                    Some((name, other)) => (name.trim(), Some(other.trim().to_owned())),
                    None => (names, None),
                };
                Ok(Command::Look(LookVerb::Differences(name.to_owned(), other)))
            }
            _ => Err(
                "look reference on|off, look apply|save|delete <name>, look differences|compare <name> [| <other>], look sky <asset>, look export <name> | <file>, look import <file>, look shared, look undo, look state, look time <0-4>, look lights on|off, look answer save <name>|skip|cancel"
                    .to_owned(),
            ),
        },
        "sky" => {
            let (field, value) = rest.split_once(' ').ok_or("sky <field> <json>")?;
            let value = serde_json::from_str(value.trim()).map_err(|e| e.to_string())?;
            Ok(Command::Sky(field.to_owned(), value))
        }
        "water" => {
            let (field, value) = rest.split_once(' ').ok_or("water <field> <json>")?;
            let value = serde_json::from_str(value.trim()).map_err(|e| e.to_string())?;
            Ok(Command::Water(field.to_owned(), value))
        }
        "camera" => parse_camera(rest).map(Command::Camera),
        "get" => parse_get(rest).map(Command::Get),
        "capture" if !rest.is_empty() => Ok(Command::Capture(rest.into())),
        "quit" => Ok(Command::Quit),
        _ => Err("unknown command".to_owned()),
    }
}

/// `settings` with the value at `path` replaced, then cleaned as a loaded
/// file is. An unknown path or a value of another type changes nothing.
/// Fields that are never saved are carried over at the top level; one nested
/// inside a group comes back as its default.
pub fn set(settings: &Settings, path: &str, value: serde_json::Value) -> Result<Settings, String> {
    let mut document = serde_json::to_value(settings).map_err(|e| e.to_string())?;
    let pointer = format!("/{}", path.replace('.', "/"));
    *document.pointer_mut(&pointer).ok_or("no such setting")? = value;
    let mut new: Settings = serde_json::from_value(document).map_err(|e| e.to_string())?;
    new.keep_unsaved(settings);
    Ok(new.sanitized())
}

fn number(value: &serde_json::Value) -> Result<f32, String> {
    value.as_f64().map(|n| n as f32).ok_or_else(|| "a number is expected".to_owned())
}

fn colour(value: &serde_json::Value) -> Result<Vec3, String> {
    let list = value.as_array().filter(|a| a.len() == 3).ok_or("[r, g, b] is expected")?;
    Ok(Vec3::new(number(&list[0])?, number(&list[1])?, number(&list[2])?))
}

fn asset(value: &serde_json::Value) -> Result<uuid::Uuid, String> {
    let id = value.as_str().and_then(|id| uuid::Uuid::parse_str(id).ok());
    id.ok_or_else(|| "an asset id is expected".to_owned())
}

fn pair(value: &serde_json::Value) -> Result<Vec2, String> {
    let list = value.as_array().filter(|a| a.len() == 2).ok_or("[x, y] is expected")?;
    Ok(Vec2::new(number(&list[0])?, number(&list[1])?))
}

/// One value of the water set on `water`: the fog colour and density, the
/// underwater fog modifier, the fresnel scale and offset, the blur
/// multiplier, the normal scale (`[x, y, z]`) and the two waves' scroll
/// directions (`[x, y]`). The normal map is an asset and has no control.
/// The environment cleans the result as it does a region's water.
pub fn set_water(water: &mut WaterFrame, field: &str, value: &serde_json::Value) -> Result<(), String> {
    match field {
        "fog_color" => water.fog_color = colour(value)?,
        "fog_density" => water.fog_density = number(value)?,
        "underwater_fog_mod" => water.underwater_fog_mod = number(value)?,
        "fresnel_scale" => water.fresnel_scale = number(value)?,
        "fresnel_offset" => water.fresnel_offset = number(value)?,
        "blur_multiplier" => water.blur_multiplier = number(value)?,
        "normal_scale" => water.normal_scale = colour(value)?,
        "wave1" => water.wave1 = pair(value)?,
        "wave2" => water.wave2 = pair(value)?,
        _ => return Err(format!("no water control {field}")),
    }
    Ok(())
}

/// One control of the Personal Lighting window set on `sky`, with the
/// window's own conversions (`ui/environment.rs::show_lighting`). Colours
/// are `[r, g, b]` as the sky holds them; the sun and moon take degrees.
/// A field the window has no control for is an error.
pub fn set_sky(sky: &mut SkyFrame, field: &str, value: &serde_json::Value) -> Result<(), String> {
    match field {
        "ambient" => sky.ambient = colour(value)?,
        "sunlight" => sky.sunlight = colour(value)?,
        "blue_horizon" => sky.blue_horizon = colour(value)?,
        "blue_density" => sky.blue_density = colour(value)?,
        "cloud_color" => sky.cloud_color = colour(value)?,
        "haze_horizon" => sky.haze_horizon = number(value)?,
        "haze_density" => sky.haze_density = number(value)?,
        "cloud_shadow" => sky.cloud_shadow = number(value)?,
        "cloud_scale" => sky.cloud_scale = number(value)?,
        "gamma" => sky.gamma = number(value)?,
        "sun_scale" => sky.sun_scale = number(value)?,
        "star_brightness" => sky.star_brightness = number(value)?,
        // setReflectionProbeAmbiance: the sky is no longer "classic"
        "probe_ambiance" => {
            sky.probe_ambiance = number(value)?;
            sky.can_auto_adjust = false;
        }
        "sun_azimuth" | "sun_elevation" => {
            let (mut az, mut el) = azimuth_elevation(sky.sun_rotation);
            *(if field == "sun_azimuth" { &mut az } else { &mut el }) = number(value)?;
            sky.sun_rotation = rotation_from(az, el);
        }
        "moon_azimuth" | "moon_elevation" => {
            let (mut az, mut el) = azimuth_elevation(sky.moon_rotation);
            *(if field == "moon_azimuth" { &mut az } else { &mut el }) = number(value)?;
            sky.moon_rotation = rotation_from(az, el);
        }
        // the sliders' glare sharpness (-2 to 2) and glow size (0 to 1.99)
        "glare_sharpness" | "glow_size" => {
            let mut focus = sky.glow.z / SLIDER_SCALE_GLOW_B;
            let mut size = 2.0 - sky.glow.x / SLIDER_SCALE_GLOW_R;
            *(if field == "glow_size" { &mut size } else { &mut focus }) = number(value)?;
            sky.glow = Vec3::new((2.0 - size) * SLIDER_SCALE_GLOW_R, 0.0, focus * SLIDER_SCALE_GLOW_B);
        }
        // beyond the Personal Lighting window: what a described sky needs
        "density_multiplier" => sky.density_multiplier = number(value)?,
        "distance_multiplier" => sky.distance_multiplier = number(value)?,
        "max_y" => sky.max_y = number(value)?,
        "moon_brightness" => sky.moon_brightness = number(value)?,
        "moon_scale" => sky.moon_scale = number(value)?,
        "cloud_pos_density1" => sky.cloud_pos_density1 = colour(value)?,
        "cloud_pos_density2" => sky.cloud_pos_density2 = colour(value)?,
        "cloud_scroll_rate" => sky.cloud_scroll_rate = pair(value)?,
        "cloud_variance" => sky.cloud_variance = number(value)?,
        "moisture_level" => sky.moisture_level = number(value)?,
        "droplet_radius" => sky.droplet_radius = number(value)?,
        "ice_level" => sky.ice_level = number(value)?,
        // the sky's own pictures, by asset id (no window of the demo picks them)
        "sun_texture" => sky.sun_id = asset(value)?,
        "moon_texture" => sky.moon_id = asset(value)?,
        "cloud_texture" => sky.cloud_id = asset(value)?,
        _ => return Err("no such sky control".to_owned()),
    }
    Ok(())
}

/// The first word of `text` and the rest, trimmed.
fn first_word(text: &str) -> (&str, &str) {
    text.split_once(' ').map_or((text, ""), |(first, rest)| (first, rest.trim()))
}

fn parse_camera(rest: &str) -> Result<CameraVerb, String> {
    match first_word(rest) {
        ("aim", tail) => parse_aim(tail).map(CameraVerb::Aim),
        ("move", tail) => parse_move(tail).map(CameraVerb::Move),
        _ => Err("camera aim ... or camera move ...".to_owned()),
    }
}

fn parse_aim(tail: &str) -> Result<Aim, String> {
    let (first, rest) = first_word(tail);
    match first {
        "sun" | "moon" if rest.is_empty() => Ok(Aim::Body(if first == "sun" { Body::Sun } else { Body::Moon })),
        "sun" | "moon" => Err(format!("unknown argument {rest}")),
        "point" => {
            let [x, y, z] = named(rest, ["x_m", "y_m", "z_m"])?;
            Ok(Aim::Point(Vec3::new(x, y, z)))
        }
        "by" => {
            let [yaw_deg, pitch_deg] = named(rest, ["yaw_deg", "pitch_deg"])?;
            Ok(Aim::By { yaw_deg, pitch_deg })
        }
        // an angle, or a bare number to be refused for want of its unit
        _ if first.is_empty() || first.contains('=') || first.parse::<f32>().is_ok() => {
            let [yaw_deg, pitch_deg] = named(tail, ["yaw_deg", "pitch_deg"])?;
            check_pitch(pitch_deg)?;
            Ok(Aim::Angles { yaw_deg, pitch_deg })
        }
        _ => Err(format!("unknown target {first}")),
    }
}

fn parse_move(tail: &str) -> Result<Move, String> {
    match first_word(tail) {
        ("by", rest) => {
            let [dx, dy, dz] = named(rest, ["dx_m", "dy_m", "dz_m"])?;
            Ok(Move::By(Vec3::new(dx, dy, dz)))
        }
        _ => {
            let [x, y, z] = named(tail, ["x_m", "y_m", "z_m"])?;
            Ok(Move::To(Vec3::new(x, y, z)))
        }
    }
}

fn parse_get(rest: &str) -> Result<Query, String> {
    let mut words = rest.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some("sky"), Some(field), None) => Ok(Query::Sky(field.to_owned())),
        (Some("water"), Some(field), None) => Ok(Query::Water(field.to_owned())),
        (Some("camera.position"), None, None) => Ok(Query::CameraPosition),
        (Some("camera.orientation"), None, None) => Ok(Query::CameraOrientation),
        (Some(path), None, None) => Ok(Query::Setting(path.to_owned())),
        _ => Err("get <key>, get sky <field> or get water <field>".to_owned()),
    }
}

/// The numbers of `name=<n>` words, in the order of `names`. A bare number is
/// refused, never guessed at; nothing is left out or clamped.
fn named<const N: usize>(text: &str, names: [&str; N]) -> Result<[f32; N], String> {
    let mut found: [Option<f32>; N] = [None; N];
    for word in text.split_whitespace() {
        let Some((name, number)) = word.split_once('=') else {
            return Err(if word.parse::<f32>().is_ok() {
                let missing = found.iter().position(Option::is_none).unwrap_or(0);
                format!("unit missing: write {}=<n>", names[missing])
            } else {
                format!("unknown argument {word}")
            });
        };
        let Some(slot) = names.iter().position(|n| *n == name) else {
            return Err(format!("unknown argument {name}"));
        };
        found[slot] = Some(
            number
                .parse::<f32>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| format!("bad number {number}"))?,
        );
    }
    let mut numbers = [0.0; N];
    for (slot, name) in names.iter().enumerate() {
        numbers[slot] = found[slot].ok_or_else(|| format!("missing argument {name}"))?;
    }
    Ok(numbers)
}

/// The steepest pitch a `camera aim` takes, in degrees.
const MAX_PITCH_DEG: f32 = 89.9;

fn check_pitch(pitch_deg: f32) -> Result<(), String> {
    // (straight up or down has no up direction to look along: refused, not clamped)
    if (-MAX_PITCH_DEG..=MAX_PITCH_DEG).contains(&pitch_deg) {
        Ok(())
    } else {
        Err(format!("pitch_deg out of range -{MAX_PITCH_DEG}..{MAX_PITCH_DEG}"))
    }
}

/// The direction of a compass yaw and a pitch (degrees): yaw 0 looks along +y
/// (north), 90 along +x (east), pitch is up. The viewer's own free camera
/// (`camera/free.rs`) turns the other way: radians, 0 along +x, counter
/// clockwise, which is why its yaw is not used here.
pub fn direction(yaw_deg: f32, pitch_deg: f32) -> Vec3 {
    let (yaw, pitch) = (yaw_deg.to_radians(), pitch_deg.to_radians());
    Vec3::new(yaw.sin() * pitch.cos(), yaw.cos() * pitch.cos(), pitch.sin())
}

/// The compass yaw (0 to 360 degrees, 0 when looking straight up or down) and
/// the pitch of a direction.
pub fn yaw_pitch(direction: Vec3) -> (f32, f32) {
    let d = direction.normalize_or(Vec3::Y);
    let yaw = if d.x.abs() < 1e-6 && d.y.abs() < 1e-6 {
        0.0
    } else {
        d.x.atan2(d.y).to_degrees().rem_euclid(360.0)
    };
    (if yaw >= 360.0 { 0.0 } else { yaw }, d.z.clamp(-1.0, 1.0).asin().to_degrees())
}

/// A number in an answer: three decimals at most, none when whole.
fn num(x: f32) -> String {
    let text = format!("{x:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// The camera after a `camera` line: the eye, the direction it looks in and
/// the answer after `ok `. `sun` and `moon` are the directions of the sky
/// drawn. An angle out of range, a body below the horizon or a point at the
/// camera is an error, and nothing is changed.
pub fn camera_view(verb: &CameraVerb, eye: Vec3, forward: Vec3, sun: Vec3, moon: Vec3) -> Result<(Vec3, Vec3, String), String> {
    match verb {
        CameraVerb::Aim(aim) => {
            let (words, forward) = match aim {
                Aim::Angles { yaw_deg, pitch_deg } => {
                    check_pitch(*pitch_deg)?;
                    (String::new(), direction(*yaw_deg, *pitch_deg))
                }
                Aim::By { yaw_deg, pitch_deg } => {
                    let (yaw, pitch) = yaw_pitch(forward);
                    check_pitch(pitch + pitch_deg)?;
                    ("by ".to_owned(), direction(yaw + yaw_deg, pitch + pitch_deg))
                }
                Aim::Body(body) => {
                    let (name, at) = match body {
                        Body::Sun => ("sun", sun),
                        Body::Moon => ("moon", moon),
                    };
                    if at.z < 0.0 {
                        return Err("target below the horizon".to_owned());
                    }
                    (format!("{name} "), at.normalize_or(Vec3::Y))
                }
                Aim::Point(point) => {
                    let to = *point - eye;
                    if to.length_squared() < 1e-6 {
                        return Err("target is at the camera".to_owned());
                    }
                    ("point ".to_owned(), to.normalize())
                }
            };
            let (yaw, pitch) = yaw_pitch(forward);
            let answer = format!("camera aim {words}yaw_deg={} pitch_deg={}", num(yaw), num(pitch));
            Ok((eye, forward, answer))
        }
        CameraVerb::Move(movement) => {
            let (words, eye) = match movement {
                Move::To(to) => (String::new(), *to),
                Move::By(by) => ("by ".to_owned(), eye + *by),
            };
            let answer = format!("camera move {words}x_m={} y_m={} z_m={}", num(eye.x), num(eye.y), num(eye.z));
            Ok((eye, forward, answer))
        }
    }
}

/// A single-precision number as JSON, as short as it reads (not the longer
/// double the same value widens to).
fn json_f32(x: f32) -> serde_json::Value {
    serde_json::Number::from_f64(format!("{x}").parse::<f64>().unwrap_or(0.0)).map_or(serde_json::Value::Null, serde_json::Value::Number)
}

fn json_vec3(v: Vec3) -> serde_json::Value {
    serde_json::Value::Array(vec![json_f32(v.x), json_f32(v.y), json_f32(v.z)])
}

fn json_vec2(v: Vec2) -> serde_json::Value {
    serde_json::Value::Array(vec![json_f32(v.x), json_f32(v.y)])
}

/// The settings' own single-precision numbers, written short again.
fn tidy(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(list) => list.iter_mut().for_each(tidy),
        serde_json::Value::Object(map) => map.values_mut().for_each(tidy),
        serde_json::Value::Number(n) => {
            let wide = n.as_f64().filter(|_| n.is_f64());
            let single = wide.map(|x| x as f32).filter(|s| Some(f64::from(*s)) == wide);
            if let Some(single) = single {
                *value = json_f32(single);
            }
        }
        _ => {}
    }
}

/// The unit of the answer for a setting; `-` for none.
fn setting_unit(path: &str) -> &'static str {
    match path {
        "camera.fov" => "rad",
        "dof.reference_fov" => "deg",
        "draw_distance" => "m",
        _ => "-",
    }
}

pub(crate) type Reading = Result<(serde_json::Value, &'static str), String>;

/// The value at a settings path, as JSON that `set` takes back, and its unit.
/// Every path `set` takes is read; the live setting, not what the camera or
/// the renderer made of it (`camera.fov` does not follow a zoom).
pub fn get_setting(settings: &Settings, path: &str) -> Reading {
    let mut document = serde_json::to_value(settings).map_err(|e| e.to_string())?;
    let value = document
        .pointer_mut(&format!("/{}", path.replace('.', "/")))
        .ok_or_else(|| format!("unknown key {path}"))?;
    tidy(value);
    Ok((value.clone(), setting_unit(path)))
}

fn reading(x: f32, unit: &'static str) -> Reading {
    Ok((json_f32(x), unit))
}

/// One control of `sky` as `set_sky` takes it (the same names and units).
pub fn get_sky(sky: &SkyFrame, field: &str) -> Reading {
    let angle = |rotation, azimuth: bool| {
        let (az, el) = azimuth_elevation(rotation);
        reading(if azimuth { az } else { el }, "deg")
    };
    match field {
        "ambient" => Ok((json_vec3(sky.ambient), "-")),
        "sunlight" => Ok((json_vec3(sky.sunlight), "-")),
        "blue_horizon" => Ok((json_vec3(sky.blue_horizon), "-")),
        "blue_density" => Ok((json_vec3(sky.blue_density), "-")),
        "cloud_color" => Ok((json_vec3(sky.cloud_color), "-")),
        "haze_horizon" => reading(sky.haze_horizon, "-"),
        "haze_density" => reading(sky.haze_density, "-"),
        "cloud_shadow" => reading(sky.cloud_shadow, "-"),
        "cloud_scale" => reading(sky.cloud_scale, "-"),
        "gamma" => reading(sky.gamma, "-"),
        "sun_scale" => reading(sky.sun_scale, "-"),
        "star_brightness" => reading(sky.star_brightness, "-"),
        "probe_ambiance" => reading(sky.probe_ambiance, "-"),
        "sun_azimuth" => angle(sky.sun_rotation, true),
        "sun_elevation" => angle(sky.sun_rotation, false),
        "moon_azimuth" => angle(sky.moon_rotation, true),
        "moon_elevation" => angle(sky.moon_rotation, false),
        // the sliders' values, as `set_sky` reads them
        "glare_sharpness" => reading(sky.glow.z / SLIDER_SCALE_GLOW_B, "-"),
        "glow_size" => reading(2.0 - sky.glow.x / SLIDER_SCALE_GLOW_R, "-"),
        "density_multiplier" => reading(sky.density_multiplier, "-"),
        "distance_multiplier" => reading(sky.distance_multiplier, "-"),
        "max_y" => reading(sky.max_y, "-"),
        "moon_brightness" => reading(sky.moon_brightness, "-"),
        "moon_scale" => reading(sky.moon_scale, "-"),
        "cloud_pos_density1" => Ok((json_vec3(sky.cloud_pos_density1), "-")),
        "cloud_pos_density2" => Ok((json_vec3(sky.cloud_pos_density2), "-")),
        "cloud_scroll_rate" => Ok((json_vec2(sky.cloud_scroll_rate), "-")),
        "cloud_variance" => reading(sky.cloud_variance, "-"),
        "moisture_level" => reading(sky.moisture_level, "-"),
        "droplet_radius" => reading(sky.droplet_radius, "-"),
        "ice_level" => reading(sky.ice_level, "-"),
        "sun_texture" => Ok((serde_json::Value::String(sky.sun_id.to_string()), "-")),
        "moon_texture" => Ok((serde_json::Value::String(sky.moon_id.to_string()), "-")),
        "cloud_texture" => Ok((serde_json::Value::String(sky.cloud_id.to_string()), "-")),
        _ => Err(format!("unknown key {field}")),
    }
}

/// The sky values `get_sky` and `set_sky` name.
pub const SKY_FIELDS: [&str; 31] = [
    "ambient",
    "sunlight",
    "blue_horizon",
    "blue_density",
    "cloud_color",
    "haze_horizon",
    "haze_density",
    "cloud_shadow",
    "cloud_scale",
    "gamma",
    "sun_scale",
    "star_brightness",
    "probe_ambiance",
    "sun_azimuth",
    "sun_elevation",
    "moon_azimuth",
    "moon_elevation",
    "glare_sharpness",
    "glow_size",
    "density_multiplier",
    "distance_multiplier",
    "max_y",
    "moon_brightness",
    "moon_scale",
    "cloud_pos_density1",
    "cloud_pos_density2",
    "cloud_scroll_rate",
    "cloud_variance",
    "moisture_level",
    "droplet_radius",
    "ice_level",
];

/// The water values `get_water` and `set_water` name.
pub const WATER_FIELDS: [&str; 9] = [
    "fog_color",
    "fog_density",
    "underwater_fog_mod",
    "fresnel_scale",
    "fresnel_offset",
    "blur_multiplier",
    "normal_scale",
    "wave1",
    "wave2",
];

/// One value of `water` as `set_water` takes it.
pub fn get_water(water: &WaterFrame, field: &str) -> Reading {
    match field {
        "fog_color" => Ok((json_vec3(water.fog_color), "-")),
        "fog_density" => reading(water.fog_density, "-"),
        "underwater_fog_mod" => reading(water.underwater_fog_mod, "-"),
        "fresnel_scale" => reading(water.fresnel_scale, "-"),
        "fresnel_offset" => reading(water.fresnel_offset, "-"),
        "blur_multiplier" => reading(water.blur_multiplier, "-"),
        "normal_scale" => Ok((json_vec3(water.normal_scale), "-")),
        "wave1" => Ok((json_vec2(water.wave1), "-")),
        "wave2" => Ok((json_vec2(water.wave2), "-")),
        _ => Err(format!("unknown key {field}")),
    }
}

/// `camera.position` as `get` answers it (metres, region coordinates).
pub fn camera_position(eye: Vec3) -> serde_json::Value {
    serde_json::json!({ "x_m": json_f32(eye.x), "y_m": json_f32(eye.y), "z_m": json_f32(eye.z) })
}

/// `camera.orientation` as `get` answers it (degrees; the camera has no roll
/// here).
pub fn camera_orientation(forward: Vec3) -> serde_json::Value {
    let (yaw, pitch) = yaw_pitch(forward);
    serde_json::json!({ "yaw_deg": json_f32(yaw), "pitch_deg": json_f32(pitch), "roll_deg": 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_read_from_lines() {
        assert_eq!(parse("set camera.fov 1.2"), Ok(Command::Set("camera.fov".into(), 1.2.into())));
        assert_eq!(parse("capture c:/a b.png"), Ok(Command::Capture("c:/a b.png".into())));
        assert_eq!(parse("quit"), Ok(Command::Quit));
        assert_eq!(parse("look reference on"), Ok(Command::Look(LookVerb::Reference(true))));
        assert_eq!(parse("look reference off"), Ok(Command::Look(LookVerb::Reference(false))));
        assert_eq!(
            parse("look apply Harder sun"),
            Ok(Command::Look(LookVerb::Apply("Harder sun".into())))
        );
        assert_eq!(parse("look shared"), Ok(Command::Look(LookVerb::Shared)));
        assert_eq!(parse("look undo"), Ok(Command::Look(LookVerb::Undo)));
        assert_eq!(parse("look state"), Ok(Command::Look(LookVerb::State)));
        assert_eq!(parse("look time 1"), Ok(Command::Look(LookVerb::Time(1))));
        assert_eq!(parse("look lights on"), Ok(Command::Look(LookVerb::Lights(true))));
        assert_eq!(parse("look answer skip"), Ok(Command::Look(LookVerb::Answer(Some(None)))));
        assert_eq!(parse("look answer cancel"), Ok(Command::Look(LookVerb::Answer(None))));
        assert_eq!(
            parse("look answer save My sky"),
            Ok(Command::Look(LookVerb::Answer(Some(Some("My sky".into())))))
        );
        assert!(parse("look time 9").is_err());
        assert_eq!(parse("look save Mine"), Ok(Command::Look(LookVerb::Save("Mine".into()))));
        assert_eq!(parse("look delete Mine"), Ok(Command::Look(LookVerb::Delete("Mine".into()))));
        assert_eq!(
            parse("look compare Mine"),
            Ok(Command::Look(LookVerb::Compare("Mine".into(), None)))
        );
        assert_eq!(
            parse("look compare Mine | Harder sun"),
            Ok(Command::Look(LookVerb::Compare("Mine".into(), Some("Harder sun".into()))))
        );
        assert_eq!(
            parse("look sky 00000000-0000-0000-0000-000000000206"),
            Ok(Command::Look(LookVerb::Sky(uuid::Uuid::from_u128(0x206))))
        );
        assert!(parse("look sky 206").is_err());
        assert_eq!(
            parse("look differences Mine | Harder sun"),
            Ok(Command::Look(LookVerb::Differences("Mine".into(), Some("Harder sun".into()))))
        );
        assert!(parse("look apply").is_err());
        assert_eq!(
            parse("look export Harder sun | C:/a b.json"),
            Ok(Command::Look(LookVerb::Export("Harder sun".into(), "C:/a b.json".into())))
        );
        assert_eq!(
            parse("look import C:/a b.json"),
            Ok(Command::Look(LookVerb::Import("C:/a b.json".into())))
        );
        assert!(parse("look export Harder sun").is_err());
        assert!(parse("look reference").is_err());
        assert!(parse("look bogus").is_err());
        assert!(parse("set camera.fov").is_err());
        assert!(parse("capture").is_err());
        assert!(parse("jump").is_err());
    }

    #[test]
    fn a_setting_is_changed_by_its_path() {
        let old = Settings {
            save_blocked: true,
            ..Settings::default()
        };
        let new = set(&old, "draw_distance", 96.0.into()).expect("known path");
        assert_eq!(new.draw_distance, 96.0);
        assert!(new.save_blocked, "still never written");
        assert!(set(&old, "no_such_setting", 1.into()).is_err());
        assert!(set(&old, "draw_distance", "far".into()).is_err());
    }

    #[test]
    fn a_sky_control_is_set_like_the_window_does() {
        let mut sky = SkyFrame::default();
        set_sky(&mut sky, "gamma", &2.5.into()).expect("number");
        assert_eq!(sky.gamma, 2.5);
        set_sky(&mut sky, "ambient", &serde_json::json!([0.1, 0.2, 0.3])).expect("colour");
        assert_eq!(sky.ambient, Vec3::new(0.1, 0.2, 0.3));
        sky.can_auto_adjust = true;
        set_sky(&mut sky, "probe_ambiance", &1.0.into()).expect("number");
        assert!(!sky.can_auto_adjust, "a probe ambiance ends a classic sky");
        set_sky(&mut sky, "sun_elevation", &40.0.into()).expect("degrees");
        set_sky(&mut sky, "sun_azimuth", &120.0.into()).expect("degrees");
        let (az, el) = azimuth_elevation(sky.sun_rotation);
        assert!((az - 120.0).abs() < 0.01 && (el - 40.0).abs() < 0.01, "{az} {el}");
        let glow = sky.glow;
        set_sky(&mut sky, "glow_size", &1.0.into()).expect("number");
        assert_eq!(sky.glow.x, SLIDER_SCALE_GLOW_R);
        assert_eq!(sky.glow.z, glow.z, "the focus stays");
    }

    #[test]
    fn a_sky_value_beyond_the_window_is_set() {
        let mut sky = SkyFrame::default();
        for (field, value) in [
            ("density_multiplier", 0.5),
            ("distance_multiplier", 2.0),
            ("max_y", 900.0),
            ("moon_brightness", 0.25),
            ("moon_scale", 1.5),
            ("cloud_variance", 0.1),
            ("moisture_level", 0.75),
            ("droplet_radius", 50.0),
            ("ice_level", 0.5),
        ] {
            set_sky(&mut sky, field, &value.into()).expect(field);
        }
        assert_eq!((sky.density_multiplier, sky.distance_multiplier, sky.max_y), (0.5, 2.0, 900.0));
        assert_eq!((sky.moon_brightness, sky.moon_scale, sky.cloud_variance), (0.25, 1.5, 0.1));
        assert_eq!((sky.moisture_level, sky.droplet_radius, sky.ice_level), (0.75, 50.0, 0.5));
        for field in ["cloud_pos_density1", "cloud_pos_density2"] {
            set_sky(&mut sky, field, &serde_json::json!([0.5, 0.25, 1.0])).expect(field);
        }
        assert_eq!(sky.cloud_pos_density1, Vec3::new(0.5, 0.25, 1.0));
        assert_eq!(sky.cloud_pos_density2, Vec3::new(0.5, 0.25, 1.0));
        set_sky(&mut sky, "cloud_scroll_rate", &serde_json::json!([0, 0])).expect("pair");
        assert_eq!(sky.cloud_scroll_rate, Vec2::ZERO);
    }

    #[test]
    fn a_water_control_is_set_and_a_wrong_one_changes_nothing() {
        let mut water = WaterFrame::default();
        set_water(&mut water, "fresnel_scale", &0.5.into()).expect("number");
        assert_eq!(water.fresnel_scale, 0.5);
        set_water(&mut water, "wave1", &serde_json::json!([0, 0])).expect("pair");
        set_water(&mut water, "wave2", &serde_json::json!([0.5, -1.0])).expect("pair");
        assert_eq!((water.wave1, water.wave2), (Vec2::ZERO, Vec2::new(0.5, -1.0)));
        set_water(&mut water, "fog_color", &serde_json::json!([0.1, 0.2, 0.3])).expect("colour");
        assert_eq!(water.fog_color, Vec3::new(0.1, 0.2, 0.3));
        let before = water;
        assert!(set_water(&mut water, "normal_map", &"x".into()).is_err());
        assert!(set_water(&mut water, "wave1", &serde_json::json!([1])).is_err());
        assert!(set_water(&mut water, "fog_density", &"high".into()).is_err());
        assert_eq!(water, before);
        assert_eq!(
            parse("water wave1 [0, 0]"),
            Ok(Command::Water("wave1".into(), serde_json::json!([0, 0])))
        );
        assert!(parse("water wave1").is_err());
    }

    #[test]
    fn a_wrong_sky_control_changes_nothing() {
        let mut sky = SkyFrame::default();
        let before = sky;
        assert!(set_sky(&mut sky, "no_such", &1.into()).is_err());
        assert!(set_sky(&mut sky, "gamma", &"high".into()).is_err());
        assert!(set_sky(&mut sky, "ambient", &serde_json::json!([1, 2])).is_err());
        assert_eq!(sky, before);
        assert_eq!(parse("sky gamma 2"), Ok(Command::Sky("gamma".into(), 2.into())));
        assert!(parse("sky gamma").is_err());
    }

    #[test]
    fn a_camera_line_names_the_unit_of_each_number() {
        let aim = |yaw_deg, pitch_deg| Ok(Command::Camera(CameraVerb::Aim(Aim::Angles { yaw_deg, pitch_deg })));
        assert_eq!(parse("camera aim yaw_deg=90 pitch_deg=-10"), aim(90.0, -10.0));
        assert_eq!(
            parse("camera aim by yaw_deg=-15 pitch_deg=5"),
            Ok(Command::Camera(CameraVerb::Aim(Aim::By {
                yaw_deg: -15.0,
                pitch_deg: 5.0
            })))
        );
        assert_eq!(parse("camera aim sun"), Ok(Command::Camera(CameraVerb::Aim(Aim::Body(Body::Sun)))));
        assert_eq!(
            parse("camera aim moon"),
            Ok(Command::Camera(CameraVerb::Aim(Aim::Body(Body::Moon))))
        );
        assert_eq!(
            parse("camera aim point x_m=1 y_m=2.5 z_m=-3"),
            Ok(Command::Camera(CameraVerb::Aim(Aim::Point(Vec3::new(1.0, 2.5, -3.0)))))
        );
        assert_eq!(
            parse("camera move x_m=128 y_m=100 z_m=30"),
            Ok(Command::Camera(CameraVerb::Move(Move::To(Vec3::new(128.0, 100.0, 30.0)))))
        );
        assert_eq!(
            parse("camera move by dx_m=1 dy_m=0 dz_m=-2"),
            Ok(Command::Camera(CameraVerb::Move(Move::By(Vec3::new(1.0, 0.0, -2.0)))))
        );
        // the words may come in any order
        assert_eq!(parse("camera aim pitch_deg=-10 yaw_deg=90"), aim(90.0, -10.0));
    }

    #[test]
    fn a_camera_line_with_a_fault_says_which() {
        let refused = |line: &str| parse(line).expect_err(line);
        assert_eq!(refused("camera aim 30 10"), "unit missing: write yaw_deg=<n>");
        assert_eq!(refused("camera aim yaw_deg=30 10"), "unit missing: write pitch_deg=<n>");
        assert_eq!(refused("camera aim"), "missing argument yaw_deg");
        assert_eq!(refused("camera aim yaw_deg=30"), "missing argument pitch_deg");
        assert_eq!(refused("camera aim yaw_deg=abc pitch_deg=1"), "bad number abc");
        assert_eq!(refused("camera aim yaw_deg=0 pitch_deg=91"), "pitch_deg out of range -89.9..89.9");
        assert_eq!(refused("camera aim yaw_deg=0 pitch_deg=90"), "pitch_deg out of range -89.9..89.9");
        assert_eq!(refused("camera aim star"), "unknown target star");
        assert_eq!(refused("camera aim yaw_deg=0 pitch_deg=0 roll_deg=1"), "unknown argument roll_deg");
        assert_eq!(refused("camera move x_m=1 y_m=2"), "missing argument z_m");
        assert_eq!(refused("camera move 1 2 3"), "unit missing: write x_m=<n>");
        assert!(parse("camera look").is_err());
        assert!(parse("get").is_err());
    }

    #[test]
    fn a_get_line_names_its_key() {
        assert_eq!(parse("get camera.fov"), Ok(Command::Get(Query::Setting("camera.fov".into()))));
        assert_eq!(parse("get sky sun_elevation"), Ok(Command::Get(Query::Sky("sun_elevation".into()))));
        assert_eq!(parse("get water wave1"), Ok(Command::Get(Query::Water("wave1".into()))));
        assert_eq!(parse("get camera.position"), Ok(Command::Get(Query::CameraPosition)));
        assert_eq!(parse("get camera.orientation"), Ok(Command::Get(Query::CameraOrientation)));
        assert!(parse("get sky a b").is_err());
    }

    #[test]
    fn a_compass_yaw_and_a_pitch_make_a_direction() {
        let close = |a: Vec3, b: Vec3| (a - b).length() < 1e-5;
        assert!(close(direction(0.0, 0.0), Vec3::Y), "north is +y");
        assert!(close(direction(90.0, 0.0), Vec3::X), "east is +x");
        assert!(close(direction(180.0, 0.0), -Vec3::Y));
        assert!(close(direction(270.0, 0.0), -Vec3::X));
        assert!(close(direction(0.0, 90.0), Vec3::Z), "pitch is up");
        for (yaw, pitch) in [(0.0, 0.0), (33.0, 10.0), (270.0, -45.0), (359.0, 80.0)] {
            let (y, p) = yaw_pitch(direction(yaw, pitch));
            assert!((y - yaw).abs() < 1e-3 && (p - pitch).abs() < 1e-3, "{yaw} {pitch} -> {y} {p}");
        }
        let (yaw, pitch) = yaw_pitch(Vec3::Z);
        assert!(yaw == 0.0 && (pitch - 90.0).abs() < 1e-3, "straight up has no heading");
    }

    #[test]
    fn the_sky_azimuth_and_the_compass_yaw_differ_by_a_quarter_turn() {
        // the sky's azimuth 0 is east and grows clockwise (seen from above):
        // compass yaw = azimuth + 90
        for azimuth in [0.0f32, 90.0, 200.0, 300.0] {
            let (yaw, pitch) = yaw_pitch(rotation_from(azimuth, 0.0) * Vec3::X);
            let want = (azimuth + 90.0).rem_euclid(360.0);
            assert!((yaw - want).abs() < 0.1 && pitch.abs() < 0.1, "{azimuth}: {yaw} {pitch}");
        }
    }

    #[test]
    fn the_camera_is_aimed_and_moved_with_its_answer() {
        let (eye, forward) = (Vec3::new(10.0, 20.0, 5.0), Vec3::Y);
        let (sun, moon) = (Vec3::new(0.0, 1.0, 1.0).normalize(), Vec3::new(1.0, 0.0, -0.5).normalize());
        let view = |verb: &str| match parse(verb) {
            Ok(Command::Camera(v)) => camera_view(&v, eye, forward, sun, moon),
            other => panic!("{verb}: {other:?}"),
        };
        let (e, f, answer) = view("camera aim yaw_deg=90 pitch_deg=0").expect("aim");
        assert_eq!((e, answer.as_str()), (eye, "camera aim yaw_deg=90 pitch_deg=0"));
        assert!((f - Vec3::X).length() < 1e-5);
        let (_, f, answer) = view("camera aim by yaw_deg=90 pitch_deg=10").expect("by");
        assert_eq!(answer, "camera aim by yaw_deg=90 pitch_deg=10");
        assert!(f.x > 0.9 && f.z > 0.1);
        assert_eq!(
            view("camera aim by yaw_deg=0 pitch_deg=95").expect_err("past the zenith"),
            "pitch_deg out of range -89.9..89.9"
        );
        let (_, _, answer) = view("camera aim sun").expect("sun");
        assert_eq!(answer, "camera aim sun yaw_deg=0 pitch_deg=45");
        assert_eq!(view("camera aim moon").expect_err("moon"), "target below the horizon");
        let (_, _, answer) = view("camera aim point x_m=10 y_m=120 z_m=5").expect("point");
        assert_eq!(answer, "camera aim point yaw_deg=0 pitch_deg=0");
        assert_eq!(
            view("camera aim point x_m=10 y_m=20 z_m=5").expect_err("at the camera"),
            "target is at the camera"
        );
        let (e, f, answer) = view("camera move by dx_m=1.5 dy_m=0 dz_m=-2").expect("move by");
        assert_eq!(
            (e, f, answer.as_str()),
            (Vec3::new(11.5, 20.0, 3.0), forward, "camera move by x_m=11.5 y_m=20 z_m=3")
        );
        let (e, _, answer) = view("camera move x_m=128 y_m=100 z_m=30").expect("move");
        assert_eq!(
            (e, answer.as_str()),
            (Vec3::new(128.0, 100.0, 30.0), "camera move x_m=128 y_m=100 z_m=30")
        );
    }

    fn close_json(a: &serde_json::Value, b: &serde_json::Value) -> bool {
        match (a, b) {
            (serde_json::Value::Array(x), serde_json::Value::Array(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(p, q)| close_json(p, q))
            }
            _ => matches!((a.as_f64(), b.as_f64()), (Some(p), Some(q)) if (p - q).abs() < 1e-3),
        }
    }

    #[test]
    fn every_sky_control_that_is_set_is_read_back() {
        let colour = serde_json::json!([0.1, 0.2, 0.3]);
        let triple = serde_json::json!([0.5, 0.25, 1.0]);
        let fields = [
            ("ambient", colour.clone()),
            ("sunlight", colour.clone()),
            ("blue_horizon", colour.clone()),
            ("blue_density", colour.clone()),
            ("cloud_color", colour),
            ("haze_horizon", 0.4.into()),
            ("haze_density", 2.0.into()),
            ("cloud_shadow", 0.7.into()),
            ("cloud_scale", 0.3.into()),
            ("gamma", 2.5.into()),
            ("sun_scale", 3.0.into()),
            ("star_brightness", 60.into()),
            ("probe_ambiance", 1.5.into()),
            ("sun_azimuth", 120.0.into()),
            ("sun_elevation", 40.0.into()),
            ("moon_azimuth", 200.0.into()),
            ("moon_elevation", 15.0.into()),
            ("glare_sharpness", 0.5.into()),
            ("glow_size", 1.0.into()),
            ("density_multiplier", 0.5.into()),
            ("distance_multiplier", 2.0.into()),
            ("max_y", 900.0.into()),
            ("moon_brightness", 0.25.into()),
            ("moon_scale", 1.5.into()),
            ("cloud_pos_density1", triple.clone()),
            ("cloud_pos_density2", triple),
            ("cloud_scroll_rate", serde_json::json!([0.1, 0.2])),
            ("cloud_variance", 0.1.into()),
            ("moisture_level", 0.75.into()),
            ("droplet_radius", 50.0.into()),
            ("ice_level", 0.5.into()),
        ];
        for (field, value) in fields {
            let mut sky = SkyFrame::default();
            set_sky(&mut sky, field, &value).expect(field);
            let (got, _) = get_sky(&sky, field).expect(field);
            assert!(close_json(&got, &value), "{field}: set {value}, read {got}");
        }
        assert_eq!(
            get_sky(&SkyFrame::default(), "no_such").expect_err("unknown"),
            "unknown key no_such"
        );
        assert_eq!(get_sky(&SkyFrame::default(), "sun_elevation").expect("angle").1, "deg");
    }

    #[test]
    fn every_water_control_that_is_set_is_read_back() {
        let fields = [
            ("fog_color", serde_json::json!([0.1, 0.2, 0.3])),
            ("fog_density", 4.0.into()),
            ("underwater_fog_mod", 0.5.into()),
            ("fresnel_scale", 0.5.into()),
            ("fresnel_offset", 0.3.into()),
            ("blur_multiplier", 0.1.into()),
            ("normal_scale", serde_json::json!([2.0, 3.0, 4.0])),
            ("wave1", serde_json::json!([0.5, -1.0])),
            ("wave2", serde_json::json!([0, 0])),
        ];
        for (field, value) in fields {
            let mut water = WaterFrame::default();
            set_water(&mut water, field, &value).expect(field);
            let (got, _) = get_water(&water, field).expect(field);
            assert!(close_json(&got, &value), "{field}: set {value}, read {got}");
        }
        assert!(get_water(&WaterFrame::default(), "normal_map").is_err());
    }

    #[test]
    fn a_setting_is_read_as_json_that_set_takes_back() {
        let settings = Settings::default();
        let (fov, unit) = get_setting(&settings, "camera.fov").expect("known path");
        assert_eq!(unit, "rad");
        assert!(
            fov.as_f64().is_some_and(|x| (x - f64::from(settings.camera.fov)).abs() < 1e-6),
            "{fov}"
        );
        assert_eq!(get_setting(&settings, "dof.reference_fov").expect("known path").1, "deg");
        assert_eq!(get_setting(&settings, "draw_distance").expect("known path").1, "m");
        assert_eq!(get_setting(&settings, "dof.f_number").expect("known path").1, "-");
        assert_eq!(
            get_setting(&settings, "no_such_setting").expect_err("unknown"),
            "unknown key no_such_setting"
        );
        // what is read is what `set` writes back, with nothing changed
        let again = set(&settings, "draw_distance", get_setting(&settings, "draw_distance").expect("read").0).expect("set");
        assert_eq!(again.draw_distance, settings.draw_distance);
        let position = camera_position(Vec3::new(1.0, 2.5, 3.0));
        assert_eq!(position.to_string(), r#"{"x_m":1.0,"y_m":2.5,"z_m":3.0}"#);
        let orientation = camera_orientation(Vec3::X);
        assert!((orientation["yaw_deg"].as_f64().expect("number") - 90.0).abs() < 1e-3);
        assert_eq!(orientation["roll_deg"], 0);
    }
}
