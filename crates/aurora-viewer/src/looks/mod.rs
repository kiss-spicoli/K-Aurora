//! Looks: named sets of the settings that decide how the 3D view is drawn,
//! and the Calibration Reference, which fixes the ones that decide a still
//! picture and is switched on over the user's values and off again
//! (ui/looks_window.rs).
//!
//! A look holds every render setting but the particle ones, which it leaves
//! as they are. It is saved as its differences from a version of the
//! Reference (`differences`), in a file of its own (`store`).

mod differences;
mod fixed;
pub mod share;
pub mod store;

pub use differences::Held;

use crate::settings::Settings;
use crate::world::eep::{SkyFrame, WaterFrame};
use serde_json::{Map, Value};
use store::{LookFile, Store};
use uuid::Uuid;

/// The version of the Reference a look saved now is a difference from: these
/// values, the [`fixed::FIXED`] ones among them, and
/// [`reference_environment`]. A change to what either shows, or to what is
/// fixed, is a new version, and [`base`] goes on giving the older ones; a
/// setting added at the value it had all along is not. Version 1 has not been
/// released: its list of fixed values may still be settled.
pub(crate) const REFERENCE_VERSION: u32 = 1;

/// Every field of [`KEYS`]: the start of every look, and where the Reference
/// takes its fixed values from.
const REFERENCE: &str = include_str!("reference.json");

/// A sun or ambient gain stays in this range.
pub const GAIN_RANGE: std::ops::RangeInclusive<f32> = 0.0..=3.0;

macro_rules! look_fields {
    ($($field:ident),* $(,)?) => {
        /// The settings a look holds.
        #[cfg(test)]
        pub const KEYS: &[&str] = &[$(stringify!($field),)* LENS_FOV];

        /// The look `s` shows now.
        pub fn read(s: &Settings) -> Map<String, Value> {
            let mut look = Map::new();
            $(
                if let Ok(v) = serde_json::to_value(&s.$field) {
                    look.insert(stringify!($field).to_owned(), v);
                }
            )*
            read_lens(s, &mut look);
            look
        }

        /// Write `look` in `s`; a field it lacks, or that this build cannot
        /// read, is left as it is.
        pub fn write(s: &mut Settings, look: &Map<String, Value>) {
            $(
                if let Some(v) = look.get(stringify!($field))
                    && let Ok(v) = serde_json::from_value(v.clone())
                {
                    s.$field = v;
                }
            )*
            write_lens(s, look);
        }

        /// Whether this build reads `value` as the look field `key`.
        fn accepts(key: &str, value: &Value) -> bool {
            $(
                if key == stringify!($field) {
                    let mut probe = Settings::default();
                    return match serde_json::from_value(value.clone()) {
                        Ok(v) => {
                            probe.$field = v;
                            true
                        }
                        Err(_) => false,
                    };
                }
            )*
            key == LENS_FOV && value.as_f64().is_some_and(f64::is_finite)
        }
    };
}

/// The look key of the field of view: a member of `camera`, which as a whole
/// (offsets, distance, smoothing) is the person's placement and no look.
const LENS_FOV: &str = "camera.fov";

fn read_lens(s: &Settings, look: &mut Map<String, Value>) {
    look.insert(LENS_FOV.to_owned(), Value::from(f64::from(s.camera.fov)));
}

/// A look without the key, or with a value that is no number, leaves the
/// person's field of view; the range is the camera's own.
fn write_lens(s: &mut Settings, look: &Map<String, Value>) {
    if let Some(fov) = look.get(LENS_FOV).and_then(Value::as_f64)
        && fov.is_finite()
    {
        s.camera.fov = fov as f32;
        s.camera = std::mem::take(&mut s.camera).sanitized();
    }
}

look_fields!(
    // light balance and image
    sun_gain,
    ambient_gain,
    reflection_gain,
    exposure,
    tonemapper,
    tonemap_mix,
    sharpen,
    glow,
    bloom,
    bloom_strength,
    hdr_emissive,
    color_blindness,
    color_blindness_strength,
    world_look,
    dof,
    motion_blur,
    // shadows, occlusion, indirect light, reflections
    shadows,
    shadow_quality,
    shadow_softness,
    projector_shadows,
    projector_shadow_limit,
    ssao,
    ao_method,
    gtao_quality,
    ssr,
    reflection_probes,
    probe_count,
    probe_range,
    water_reflections,
    mirrors,
    // sampling and scaling
    anisotropy,
    antialiasing,
    specular_aa,
    normal_precision,
    render_scale_percent,
    fsr_sharpness,
    dlss,
    dlss_model,
    dlss_rr,
    dlss_rr_model,
    metalfx,
    metalfx_reactive,
    // ray tracing
    ray_tracing,
    rt_quality,
    // detail and distance
    draw_distance,
    lod_factor,
    tree_lod_factor,
    smooth_lod,
    object_fade,
    occlusion_culling,
    max_avatars,
    loading_avatars,
    local_light_count,
    max_complexity,
    max_attachment_area,
    max_texture_resolution,
    adaptive_texture_loading,
    prioritize_world_textures,
    pbr_enabled,
    avatar_loading_mode,
    light_priority_by_aim,
    metalfx_fg,
    texture_budget_auto,
    texture_budget_mb,
    blend_order,
    render_exceptions,
    large_surface_protection,
    large_surface_prim_threshold,
    large_surface_sculpt_threshold,
    large_surface_frame_max,
    autotune,
    // sky, water, weather
    reference_sky,
    time_of_day,
    force_midday,
    colored_sky_ambient,
    volumetric_clouds,
    sun_rays,
    sun_rays_strength,
    planet_curvature,
    planet_radius_km,
    far_terrain,
    far_objects,
    night_sky,
    water_effects,
    sea,
    weather,
    // motion that shows in a still
    avatar_physics,
    avatar_physics_detail,
    reduce_motion,
    stage_light,
    // the rest of the reference's fields
    contact_shadows,
    shadow_intensity,
    soft_shadows,
    screen_indirect_light,
    screen_indirect_intensity,
    render_scale_auto,
    fsr_quality,
    fsr_fg,
    dlss_fg,
    rt_gi_probes,
    rt_lamp_softness,
    rt_shadow_lamps,
    rt_sun_softness,
    far_terrain_km,
    night_sky_gain,
    night_sky_hour,
    night_sky_latitude,
    night_sky_longitude,
    night_sky_milky_way,
    night_sky_place,
    lod_lighten,
    lod_repair,
    lod_worn_distance,
    lod_worn_original,
    others_attached_lights,
    draw_distance_stepping,
    distance_bands,
);

/// A look the user saved.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SavedLook {
    pub values: Map<String, Value>,
    /// The sky the look was saved with (LLSD notation of
    /// `SkyFrame::settings_llsd`), only when [`sky_to_keep`] allows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<String>,
}

/// May settings with these flags be stored: copy, modify and transfer (the
/// strictest rule of AGENTS.md section 2). False with the rights unknown.
pub fn full_rights(flags: Option<u32>) -> bool {
    flags.is_some_and(|flags| {
        let rights = crate::world::env_edit::Rights::from_flags(flags);
        rights.save && rights.copy && rights.modify && rights.transfer
    })
}

/// The sky to store in a look, None when it may not be kept: without full
/// rights. `flags` are the settings flags of the shown sky's source. The
/// stored sky always states its probe ambiance: a classic sky (none) is kept
/// with the value it reads with, and loads as a sky that is not classic.
pub fn sky_to_keep(sky: &SkyFrame, flags: Option<u32>) -> Option<String> {
    let stated = SkyFrame {
        can_auto_adjust: false,
        ..*sky
    };
    full_rights(flags).then(|| aurora_llsd::to_notation(&stated.settings_llsd()))
}

/// The water to store in a look, under the sky's rights rule.
pub fn water_to_keep(water: &WaterFrame, flags: Option<u32>) -> Option<String> {
    full_rights(flags).then(|| aurora_llsd::to_notation(&water.settings_llsd()))
}

fn parse_sky(text: &str) -> Option<SkyFrame> {
    let map = aurora_llsd::from_notation(text.as_bytes()).ok()?;
    crate::world::eep::sky_frame_over(&SkyFrame::default(), &map)
}

fn parse_water(text: &str) -> Option<WaterFrame> {
    let map = aurora_llsd::from_notation(text.as_bytes()).ok()?;
    crate::world::eep::water_frame(&map)
}

/// The sky and water stored in the saved look `name`.
pub fn kept(s: &Settings, store: &Store, name: &str) -> (Option<SkyFrame>, Option<WaterFrame>) {
    let (sky, water) = match store.get(name) {
        Some(look) => (look.sky.as_deref(), look.water.as_deref()),
        None => (s.looks.get(name).and_then(|look| look.sky.as_deref()), None),
    };
    (sky.and_then(parse_sky), water.and_then(parse_water))
}

/// Which of the sky and water the saved look `name` lacks, though it does not
/// show the Reference's own: the server's or the person's, which was not kept.
pub fn not_kept(s: &Settings, store: &Store, name: &str) -> (bool, bool) {
    stated(s, store, name).map_or((false, false), |look| look.not_kept())
}

/// The values of the Reference's version `version`, as a look reads them.
/// None: a version this build does not have.
fn base(version: u32) -> Option<Map<String, Value>> {
    (version == REFERENCE_VERSION).then(|| {
        let mut s = Settings::default();
        write(&mut s, &reference());
        read(&s)
    })
}

fn reference() -> Map<String, Value> {
    static PARSED: std::sync::LazyLock<Map<String, Value>> =
        std::sync::LazyLock::new(|| serde_json::from_str(REFERENCE).unwrap_or_default());
    PARSED.clone()
}

/// The time of day the environment panels take over after a look was loaded
/// (they write theirs back to the settings later in the frame), `before` being
/// the one they hold. None for a look's Reference sky while the Reference does
/// not hold the environment: loading that preset would replace the sky.
pub(crate) fn time_of_day_for_panels(before: u8, s: &Settings, reference_live: bool) -> Option<u8> {
    (s.time_of_day != before && (!s.reference_sky || reference_live)).then_some(s.time_of_day)
}

/// Is the Calibration Reference on?
pub fn reference_on(s: &Settings) -> bool {
    s.look_held.is_some()
}

/// The look's values on screen, without what the photo quality, the draw
/// distance stepping or Autotune hold over them.
pub(crate) fn at_rest(s: &Settings) -> Map<String, Value> {
    let mut copy = s.clone();
    copy.end_passing_holds();
    read(&copy)
}

/// Switch the Calibration Reference on (the user's look is kept aside) or off (it
/// comes back, and what was changed meanwhile is dropped).
pub fn set_reference(s: &mut Settings, on: bool) {
    if on == reference_on(s) {
        return;
    }
    // the user's own values, without what the photo quality, the draw
    // distance stepping, Autotune or a test variable hold over them: what is
    // kept here may be written to the file, so a variable's value never is
    let held = if on { Some(read(&s.to_saved())) } else { None };
    let now = at_rest(s);
    let restore = s.look_held.take();
    s.photo_held = None;
    s.draw_stepping = None;
    s.autotune_hold = None;
    match held {
        Some(held) => {
            write(s, &fixed::over_own(now, &reference()));
            s.look_held = Some(Box::new(held));
        }
        None => {
            if let Some(mine) = restore {
                write(s, &fixed::keep_live(*mine, &now));
            }
        }
    }
}

/// The user's own values `mine`, held under the Reference, put back in a copy
/// of the settings; what the Reference never takes stays as the copy has it.
pub(crate) fn put_back(copy: &mut Settings, mine: &Map<String, Value>) {
    let now = read(copy);
    write(copy, &fixed::keep_live(mine.clone(), &now));
}

/// What a look load replaced: the values then shown and, when the Reference
/// was on, the person's own values held under it.
#[derive(Debug, Clone, PartialEq)]
pub struct LookUndo {
    values: Map<String, Value>,
    held: Option<Box<Map<String, Value>>>,
}

/// The look shown now, without what the photo quality, the draw distance
/// stepping or Autotune hold over it; a Reference's tuning stays.
fn shown(s: &Settings) -> LookUndo {
    let mut copy = s.clone();
    copy.look_undo = None;
    let held = copy.look_held.take();
    let values = read(&copy.to_saved());
    LookUndo { values, held }
}

/// Keep what is shown, before a load replaces it.
fn keep_for_undo(s: &mut Settings) {
    s.look_undo = Some(Box::new(shown(s)));
}

/// Put back what the last load replaced, and keep what is shown now, so
/// that a second call goes forward again. False with nothing kept.
pub fn undo_load(s: &mut Settings) -> bool {
    let Some(before) = s.look_undo.take() else {
        return false;
    };
    let now = shown(s);
    s.photo_held = None;
    s.draw_stepping = None;
    s.autotune_hold = None;
    write(s, &fixed::keep_live(before.values, &now.values));
    s.look_held = before.held;
    s.look_undo = Some(Box::new(now));
    true
}

/// Load the shared environment over the Reference: the Reference's values
/// are written (the person's are held, as for the toggle), then the sky
/// comes from the server and the day cycle from time of day 0 (the caller
/// also sends `EnvAction::Shared`, which acts on the world). The weather and
/// the sea are left as they are, with the weather switched off so the
/// server's shows; the person's own come back with `set_reference(false)`.
/// There is no undo of the load itself.
pub fn load_shared(s: &mut Settings) {
    keep_for_undo(s);
    let (weather, sea) = (s.weather.clone(), s.sea.clone());
    if let Some(mine) = s.look_held.clone() {
        // already on: start again from the Reference, not from what was tuned
        let now = at_rest(s);
        write(s, &fixed::over_own(fixed::keep_live(*mine, &now), &reference()));
    } else {
        set_reference(s, true);
    }
    s.weather = weather;
    s.sea = sea;
    s.reference_sky = false;
    s.time_of_day = 0;
    s.weather.enabled = false;
}

/// The saved looks' names: those in files, and those still in settings.json.
pub fn names(s: &Settings, store: &Store) -> Vec<String> {
    let mut names: std::collections::BTreeSet<&str> = s.looks.keys().map(String::as_str).collect();
    names.extend(store.names());
    names.into_iter().map(str::to_owned).collect()
}

/// Keep the look shown as `name` (a known name is replaced) in its file.
/// The one in settings.json goes once the file is written (`written`).
pub fn save(s: &Settings, store: &mut Store, name: &str, sky: Option<String>, water: Option<String>) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let mut values = if reference_on(s) { at_rest(s) } else { read(&s.to_saved()) };
    let Some(base) = base(REFERENCE_VERSION) else {
        return;
    };
    // a look carries the dials of the features that are on in it; the other
    // dials, and what is live, are stated by nobody
    fixed::leave_unnamed(&mut values, &base, &[]);
    store.put(LookFile {
        format: store::FORMAT,
        name: name.to_owned(),
        base: REFERENCE_VERSION,
        differences: differences::between(&base, &values),
        sky,
        water,
        my_lights_on: None,
    });
}

/// The files written and deleted since the last call: a look now in its file
/// leaves settings.json. Returns what failed, and whether the settings
/// changed.
pub fn written(s: &mut Settings, store: &mut Store) -> (Vec<store::Done>, bool) {
    let (mut failed, mut changed) = (Vec::new(), false);
    for done in store.poll() {
        if done.result.is_err() {
            failed.push(done);
        } else if done.saved {
            changed |= s.looks.remove(&done.name).is_some();
        }
    }
    (failed, changed)
}

/// What two saved looks, or a look and the Reference, do not hold alike.
#[derive(Debug, Clone, PartialEq)]
pub struct Compared {
    pub rows: Vec<differences::Row>,
    /// The sky, the water the first look lacks ([`not_kept`]).
    pub not_kept: (bool, bool),
}

/// Compare the saved look `name` with the saved look `other`, or with the
/// Reference (None).
pub fn compare(s: &Settings, store: &Store, name: &str, other: Option<&str>) -> Result<Compared, NotLoaded> {
    let left = stated(s, store, name)?;
    // one version of the Reference for now: both sides are over it
    let right = other.map(|other| stated(s, store, other)).transpose()?;
    let mut rows = differences::rows(&left.base, &left.side, right.as_ref().map(|look| &look.side));
    // what is live is the person's own: a file of an older build may state
    // it, and loading leaves it
    rows.retain(|row| !fixed::live(&row.path));
    rows.extend(frame_rows(&left, right.as_ref()));
    let lights = |look: &str| store.get(look).and_then(|look| look.my_lights_on);
    let theirs = other.map_or(Some(false), lights);
    if let Some((mine, theirs)) = lights(name).zip(theirs)
        && mine != theirs
    {
        rows.push(differences::Row {
            path: "my_lights_on".to_owned(),
            left: Held::Value(mine.into()),
            right: Held::Value(theirs.into()),
        });
    }
    Ok(Compared {
        rows,
        not_kept: left.not_kept(),
    })
}

/// The sky and water values two sides do not hold alike, named one by one
/// (`right` None: the Reference). A side that holds none has nothing to
/// compare.
fn frame_rows(left: &Stated, right: Option<&Stated>) -> Vec<differences::Row> {
    let (reference_sky, reference_water) = reference_environment();
    let mine = left.frames();
    let theirs = right.map_or((Some(reference_sky), Some(reference_water)), Stated::frames);
    let mut rows = Vec::new();
    // between two looks, a sky or water only one of them holds is listed
    // too; against the Reference it is "not kept" instead
    let both_looks = right.is_some();
    match (mine.0, theirs.0) {
        (Some(a), Some(b)) => value_rows(&mut rows, "sky", sky_values(&a), sky_values(&b)),
        (Some(a), None) if both_looks => one_sided(&mut rows, "sky", sky_values(&a), true),
        (None, Some(b)) if both_looks => one_sided(&mut rows, "sky", sky_values(&b), false),
        _ => {}
    }
    match (mine.1, theirs.1) {
        (Some(a), Some(b)) => value_rows(&mut rows, "water", water_values(&a), water_values(&b)),
        (Some(a), None) if both_looks => one_sided(&mut rows, "water", water_values(&a), true),
        (None, Some(b)) if both_looks => one_sided(&mut rows, "water", water_values(&b), false),
        _ => {}
    }
    rows
}

/// One value of a sky or water. A picture is only compared: its id is never
/// shown (AGENTS.md, creators' permissions).
enum Part {
    Value(Value),
    /// The picture's id and the one a settings without its own has.
    Picture(Uuid, Uuid),
}

fn sky_values(sky: &SkyFrame) -> Vec<(&'static str, Part)> {
    use crate::world::eep;
    let mut found: Vec<(&'static str, Part)> = crate::demo_control::SKY_FIELDS
        .into_iter()
        .filter_map(|field| Some((field, Part::Value(crate::demo_control::get_sky(sky, field).ok()?.0))))
        .collect();
    found.extend([
        ("dome_offset", Part::Value(f64::from(sky.dome_offset).into())),
        ("dome_radius", Part::Value(f64::from(sky.dome_radius).into())),
        ("glow_offset", Part::Value(f64::from(sky.glow.y).into())),
        ("sun_picture", Part::Picture(sky.sun_id, Uuid::nil())),
        ("moon_picture", Part::Picture(sky.moon_id, eep::DEFAULT_MOON_ID)),
        ("cloud_picture", Part::Picture(sky.cloud_id, eep::DEFAULT_CLOUD_ID)),
        ("rainbow_picture", Part::Picture(sky.rainbow_id, eep::DEFAULT_RAINBOW_ID)),
        ("halo_picture", Part::Picture(sky.halo_id, eep::DEFAULT_HALO_ID)),
    ]);
    found
}

fn water_values(water: &WaterFrame) -> Vec<(&'static str, Part)> {
    let mut found: Vec<(&'static str, Part)> = crate::demo_control::WATER_FIELDS
        .into_iter()
        .filter_map(|field| Some((field, Part::Value(crate::demo_control::get_water(water, field).ok()?.0))))
        .collect();
    found.push((
        "normal_picture",
        Part::Picture(water.normal_map, crate::world::eep::DEFAULT_WATER_NORMAL),
    ));
    found
}

/// The rows of the values two skies or waters do not hold alike.
fn value_rows(rows: &mut Vec<differences::Row>, group: &str, a: Vec<(&str, Part)>, b: Vec<(&str, Part)>) {
    for ((field, a), (_, b)) in a.into_iter().zip(b) {
        let (left, right) = match (a, b) {
            (Part::Value(a), Part::Value(b)) if !close(&a, &b) => (Held::Value(a), Held::Value(b)),
            (Part::Picture(a, default), Part::Picture(b, _)) if a != b => {
                let held = |id: Uuid| if id == default { Held::DefaultPicture } else { Held::OwnPicture };
                let right = match held(b) {
                    Held::OwnPicture if a != default => Held::OtherPicture,
                    other => other,
                };
                (held(a), right)
            }
            _ => continue,
        };
        rows.push(differences::Row {
            path: format!("{group}.{field}"),
            left,
            right,
        });
    }
}

/// The rows of a sky or water only one side holds (`left`: the first).
fn one_sided(rows: &mut Vec<differences::Row>, group: &str, values: Vec<(&str, Part)>, left: bool) {
    for (field, part) in values {
        let held = match part {
            Part::Value(value) => Held::Value(value),
            Part::Picture(id, default) if id == default => Held::DefaultPicture,
            Part::Picture(..) => Held::OwnPicture,
        };
        let (a, b) = if left { (held, Held::NotSaved) } else { (Held::NotSaved, held) };
        rows.push(differences::Row {
            path: format!("{group}.{field}"),
            left: a,
            right: b,
        });
    }
}

/// Sky and water values alike but for rounding (an angle set rebuilds the
/// rotation, which moves the last bits of the other angle).
fn close(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap_or_default(), b.as_f64().unwrap_or_default());
            (a - b).abs() <= 1e-4 * a.abs().max(b.abs()).max(1.0e-2)
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| close(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(k, a)| b.get(k).is_some_and(|b| close(a, b))),
        _ => a == b,
    }
}

/// A saved look as read: its base, what loading it gives, and its sky and
/// water.
struct Stated {
    base: Map<String, Value>,
    side: differences::Side,
    sky: Option<String>,
    water: Option<String>,
}

impl Stated {
    /// The sky and water it holds: its own, or the Reference's where it is
    /// under the Reference's and keeps none.
    fn frames(&self) -> (Option<SkyFrame>, Option<WaterFrame>) {
        let reference = (self.side.get("reference_sky") == Some(&Value::Bool(true))).then(reference_environment);
        (
            self.sky.as_deref().map_or(reference.map(|r| r.0), parse_sky),
            self.water.as_deref().map_or(reference.map(|r| r.1), parse_water),
        )
    }

    fn not_kept(&self) -> (bool, bool) {
        let shared = self.side.get("reference_sky") == Some(&Value::Bool(false));
        (shared && self.sky.is_none(), shared && self.water.is_none())
    }
}

/// The saved look `name`: its file's, or one still in settings.json.
fn stated(s: &Settings, store: &Store, name: &str) -> Result<Stated, NotLoaded> {
    if let Some(look) = store.get(name) {
        let base = base(look.base).ok_or(NotLoaded::Base(look.base))?;
        let side = differences::side(&base, &look.differences);
        let (sky, water) = (look.sky.clone(), look.water.clone());
        return Ok(Stated { base, side, sky, water });
    }
    let look = s.looks.get(name).ok_or(NotLoaded::Unknown)?;
    let base = base(REFERENCE_VERSION).ok_or(NotLoaded::Base(REFERENCE_VERSION))?;
    let side = differences::older_side(&base, &look.values);
    let sky = look.sky.clone();
    Ok(Stated {
        base,
        side,
        sky,
        water: None,
    })
}

/// Forget the saved look `name`.
pub fn delete(s: &mut Settings, store: &mut Store, name: &str) {
    store.remove(name);
    s.looks.remove(name);
}

/// Why a saved look was not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotLoaded {
    Unknown,
    /// It differs from a version of the Reference this build does not have.
    Base(u32),
}

/// Make the saved look `name` the user's own values. Returns what it states
/// that was left out: settings this build does not know, or that no look
/// sets.
pub fn apply(s: &mut Settings, store: &Store, name: &str) -> Result<Vec<String>, NotLoaded> {
    // a file's look, else one of the older ones that state every value
    let file = store.get(name);
    let older = if file.is_none() { s.looks.get(name).cloned() } else { None };
    let base = match file {
        Some(look) => Some(base(look.base).ok_or(NotLoaded::Base(look.base))?),
        None if older.is_some() => None,
        None => return Err(NotLoaded::Unknown),
    };
    keep_for_undo(s);
    let mut skipped = Vec::new();
    // what is written is the user's choice, also where a test variable had
    // set that very value
    s.choose(|s| {
        // what is on screen, without what passes: of this copy, so that a
        // test variable's value is not taken for the user's
        s.end_passing_holds();
        let shown = read(s);
        set_reference(s, false);
        if let (Some(look), Some(base)) = (file, &base) {
            let mine = read(s);
            let (mut values, left_out) = differences::over(base, &mine, &shown, &look.differences);
            skipped = left_out;
            // what neither the Reference nor the look names stays the user's
            let stated: Vec<&str> = look.differences.keys().map(String::as_str).collect();
            fixed::leave_unnamed(&mut values, &mine, &stated);
            write(s, &values);
        } else if let Some(look) = &older {
            // a look that states no field of view leaves the person's own,
            // unless they zoomed away from the Reference's while it was on:
            // then that one stays
            let stated = look.values.get(LENS_FOV).and_then(Value::as_f64).is_some();
            if !stated
                && let Some(fov) = shown.get(LENS_FOV).and_then(Value::as_f64)
                && (fov - f64::from(crate::camera::DEFAULT_FOV)).abs() >= 1e-6
            {
                s.camera.fov = fov as f32;
            }
            let mine = read(s);
            let mut values = fixed::keep_live(look.values.clone(), &mine);
            // the person's, not what was shown: the Reference holds none
            differences::keep_private(&mut values, &mine);
            skipped = differences::unreadable(&look.values);
            write(s, &values);
        }
    });
    Ok(skipped)
}

/// The Calibration Reference's own sky and water: a morning sun due east, 20
/// degrees up, low enough to cast shadows that can be checked, on a sky with a
/// reflection probe ambiance. Nothing in it moves with the clock: the clouds
/// and both water waves have no scroll, so two pictures of the same view are
/// equal.
pub fn reference_environment() -> (SkyFrame, WaterFrame) {
    // x east, z up: cos 20, 0, sin 20
    let sun = glam::Vec3::new(0.939_692_6, 0.0, 0.342_020_15);
    let sky = SkyFrame {
        probe_ambiance: 1.0,
        // a sky with a probe ambiance is not a classic one: left true, the
        // renderer lit it the classic way and the gains did nothing
        can_auto_adjust: false,
        cloud_scroll_rate: glam::Vec2::ZERO,
        ..SkyFrame::with_sun(sun)
    };
    let water = WaterFrame {
        wave1: glam::Vec2::ZERO,
        wave2: glam::Vec2::ZERO,
        ..WaterFrame::default()
    };
    (sky, water)
}

/// The three states of the Calibration Reference.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum ReferenceState {
    /// Off: the person's own settings.
    #[default]
    Prior,
    /// On, nothing changed.
    Reference,
    /// On, something changed.
    Based,
}

impl ReferenceState {
    pub fn name(self) -> String {
        match self {
            ReferenceState::Prior => aurora_i18n::tr!("looks-state-prior").to_string(),
            ReferenceState::Reference => aurora_i18n::tr!("looks-state-reference").to_string(),
            ReferenceState::Based => aurora_i18n::tr!("looks-state-based").to_string(),
        }
    }
}

/// With the Reference on: a setting of the look is not the Reference's. The sky
/// and water are not judged here (`EnvSelector::local_is_reference`).
pub fn changed_from_reference(s: &Settings) -> bool {
    let Some(mine) = s.look_held.as_deref() else {
        return false;
    };
    let now = at_rest(s);
    // what switching it on showed: the user's own under the fixed values,
    // passed through the settings so floats compare alike
    let mut shown = s.clone();
    shown.end_passing_holds();
    write(&mut shown, &fixed::over_own(fixed::keep_live(mine.clone(), &now), &reference()));
    let base = read(&shown);
    let mut values = now;
    // a dial of a feature that is off would not be saved: it is no change
    fixed::leave_unnamed(&mut values, &base, &[]);
    if let Some(stated) = base.get("reference_sky") {
        values.insert("reference_sky".to_owned(), stated.clone());
    }
    // the preset went with a sky of its own, judged with the sky
    if !s.reference_sky
        && let Some(stated) = base.get("time_of_day")
    {
        values.insert("time_of_day".to_owned(), stated.clone());
    }
    !differences::between(&base, &values).is_empty()
}

/// Sunlight over ambient light, in stops, from the two gains: how far they
/// move the contrast between lit and shadowed surfaces.
pub fn contrast_stops(sun: f32, ambient: f32) -> Option<f32> {
    (sun > 0.0 && ambient > 0.0).then(|| (sun / ambient).log2())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panels_follow_a_looks_time_of_day_only_where_it_would_not_replace_the_reference_sky() {
        let mut s = Settings {
            time_of_day: 3,
            ..Default::default()
        };
        let before = s.time_of_day;
        set_reference(&mut s, true);
        // the Reference's sky while nothing holds the environment for it
        assert_eq!(time_of_day_for_panels(before, &s, false), None);
        // while it does, the panels follow
        assert_eq!(time_of_day_for_panels(before, &s, true), Some(s.time_of_day));
        set_reference(&mut s, false);
        assert_eq!(time_of_day_for_panels(before, &s, false), None);
        // an ordinary look's time of day
        s.time_of_day = 4;
        assert_eq!(time_of_day_for_panels(before, &s, false), Some(4));
    }

    /// A store that keeps its looks in memory.
    fn memory() -> Store {
        Store::default()
    }

    /// A look as builds before the files saved it: every value.
    fn older_look(s: &Settings) -> SavedLook {
        SavedLook {
            values: read(s),
            sky: None,
        }
    }

    /// Every value the Reference leaves alone, away from `reference.json`
    /// (far.py), and two of the fixed ones too.
    fn far_profile() -> (Settings, Vec<(String, Value)>) {
        fn leaves(path: String, value: &Value, found: &mut Vec<(String, Value)>) {
            match value.as_object() {
                Some(members) => {
                    for (name, member) in members {
                        let path = if path.is_empty() { name.clone() } else { format!("{path}.{name}") };
                        leaves(path, member, found);
                    }
                }
                None => found.push((path, value.clone())),
            }
        }
        let mut moved = Vec::new();
        leaves(String::new(), &serde_json::from_str(include_str!("far.json")).unwrap(), &mut moved);
        let mut look = reference();
        for (path, value) in &moved {
            differences::set(&mut look, path, Some(value));
        }
        let mut s = Settings::default();
        write(&mut s, &look);
        s.exposure = 0.7;
        s.sun_gain = 1.3;
        (s, moved)
    }

    /// The paths of `moved` that `s` does not hold as moved.
    fn not_held<'a>(s: &Settings, moved: &'a [(String, Value)]) -> Vec<&'a str> {
        let look = read(s);
        moved
            .iter()
            .filter(|(path, value)| differences::at(&look, path) != Some(value))
            .map(|(path, _)| path.as_str())
            .collect()
    }

    #[test]
    fn switching_the_reference_on_writes_only_what_it_fixes() {
        let (mut s, moved) = far_profile();
        assert_eq!(not_held(&s.clone().sanitized(), &moved), Vec::<&str>::new());
        assert_eq!(moved.len(), 145);
        let mine = read(&s);
        set_reference(&mut s, true);
        assert_eq!(not_held(&s, &moved), Vec::<&str>::new());
        for path in fixed::FIXED {
            let (on, stated) = (read(&s), reference());
            assert_eq!(differences::at(&on, path), differences::at(&stated, path), "{path}");
        }
        assert!(!changed_from_reference(&s), "the user's own dials are no change");
        assert_eq!(read(&s.to_saved()), mine);
        // saved as it is: nothing of the person's is in the look
        let mut store = memory();
        save(&s, &mut store, "Plain", None, None);
        assert_eq!(store.get("Plain").unwrap().differences, Map::new());
        set_reference(&mut s, false);
        assert_eq!(read(&s), mine);
    }

    #[test]
    fn a_dial_of_a_feature_switched_off_again_is_no_change() {
        let mut s = Settings::default();
        set_reference(&mut s, true);
        s.dof.f_number = 2.0;
        assert!(!s.dof.enabled);
        assert!(!changed_from_reference(&s));
        s.dof.enabled = true;
        assert!(changed_from_reference(&s));
    }

    #[test]
    fn a_look_without_the_references_sky_keeps_its_time_of_day_preset() {
        let base = base(REFERENCE_VERSION).unwrap();
        let loaded = |stated: serde_json::Value| {
            let stated = stated.as_object().cloned().unwrap_or_default();
            differences::side(&base, &stated).get("time_of_day").cloned()
        };
        // saved while the Reference named preset 1, which was left out
        assert_eq!(loaded(serde_json::json!({ "reference_sky": false })), Some(1.into()));
        // under the Reference's own sky there is none
        assert_eq!(loaded(serde_json::json!({})), Some(0.into()));
        for preset in [0, 1, 4] {
            let mut store = memory();
            let mut s = Settings {
                reference_sky: false,
                time_of_day: preset,
                ..Default::default()
            };
            save(&s, &mut store, "Mine", None, None);
            s.time_of_day = 3;
            apply(&mut s, &store, "Mine").unwrap();
            assert_eq!(s.time_of_day, preset);
        }
    }

    #[test]
    fn what_is_live_is_in_no_shared_look() {
        let map = |value: serde_json::Value| value.as_object().cloned().unwrap_or_default();
        let base = map(serde_json::json!({ "exposure": 1.0, "reduce_motion": false }));
        let values = map(serde_json::json!({ "exposure": 1.5, "reduce_motion": true }));
        assert_eq!(differences::between(&base, &values), map(serde_json::json!({ "exposure": 1.5 })));
    }

    #[test]
    fn a_whole_value_stated_keeps_what_is_live_in_it() {
        let map = |value: serde_json::Value| value.as_object().cloned().unwrap_or_default();
        let from = map(serde_json::json!({ "autotune": { "keep_continuous": true, "impostor_distance": 64.0 } }));
        let mut look = map(serde_json::json!({ "autotune": { "keep_continuous": false, "impostor_distance": 8.0 } }));
        fixed::leave_unnamed(&mut look, &from, &["autotune"]);
        assert_eq!(look.get("autotune"), from.get("autotune"));
    }

    #[test]
    fn a_comparison_lists_nothing_that_is_live() {
        let (s, mut store) = (Settings::default(), memory());
        let differences = serde_json::json!({ "exposure": 1.5, "reduce_motion": true });
        store.put(LookFile {
            format: store::FORMAT,
            name: "Old".to_owned(),
            base: 1,
            differences: differences.as_object().cloned().unwrap_or_default(),
            sky: None,
            water: None,
            my_lights_on: None,
        });
        let rows = compare(&s, &store, "Old", None).unwrap().rows;
        assert_eq!(rows.iter().map(|row| row.path.as_str()).collect::<Vec<_>>(), ["exposure"]);
    }

    #[test]
    fn what_is_live_is_not_taken_from_a_look_that_states_it() {
        let mine = read(&Settings::default());
        let mut look = mine.clone();
        differences::set(&mut look, "reduce_motion", Some(&Value::Bool(true)));
        fixed::leave_unnamed(&mut look, &mine, &["reduce_motion"]);
        assert_eq!(look, mine);
    }

    #[test]
    fn what_is_live_is_kept_when_changed_under_the_reference() {
        let mut s = Settings::default();
        set_reference(&mut s, true);
        s.reduce_motion = true;
        s.autotune.keep_continuous = false;
        assert!(!changed_from_reference(&s));
        let saved = s.to_saved();
        assert!(saved.reduce_motion && !saved.autotune.keep_continuous);
        set_reference(&mut s, false);
        assert!(s.reduce_motion && !s.autotune.keep_continuous);
    }

    #[test]
    fn a_look_carries_the_dials_of_what_it_switches_on_and_no_others() {
        let mut store = memory();
        let (mut maker, _) = far_profile();
        set_reference(&mut maker, true);
        maker.weather.enabled = true;
        assert!(changed_from_reference(&maker));
        save(&maker, &mut store, "Fog", None, None);
        let stated = &store.get("Fog").unwrap().differences;
        assert!(stated.keys().any(|path| path.starts_with("weather.fog_density")), "{stated:?}");
        assert!(
            !stated.keys().any(|path| path.starts_with("dof.") || path == "rt_quality"),
            "{stated:?}"
        );
        // another person: the fog as it was made, their own dials of what
        // the look leaves off, and their own motion
        let mut other = Settings::default();
        other.dof.f_number = 2.0;
        other.reduce_motion = true;
        other.weather.fog_density = 0.9;
        assert!(apply(&mut other, &store, "Fog").unwrap().is_empty());
        assert_eq!(other.weather.fog_density, maker.weather.fog_density);
        assert_eq!(other.dof.f_number, 2.0);
        assert!(other.reduce_motion);
        assert_eq!(other.exposure, 1.0, "fixed by the Reference");
        // and a look that switches no fog on leaves theirs
        let mut plain = Settings::default();
        set_reference(&mut plain, true);
        save(&plain, &mut store, "Plain", None, None);
        other.weather.fog_density = 0.9;
        apply(&mut other, &store, "Plain").unwrap();
        assert_eq!(other.weather.fog_density, 0.9);
    }

    #[test]
    fn the_reference_is_complete_and_valid() {
        let reference = reference();
        for key in KEYS {
            assert!(reference.contains_key(*key), "missing {key}");
        }
        assert_eq!(reference.len(), KEYS.len());
        let mut s = Settings::default();
        set_reference(&mut s, true);
        assert_eq!(read(&s.sanitized()), reference);
    }

    #[test]
    fn a_setting_changed_and_put_back_is_the_reference_again() {
        let mut s = Settings {
            exposure: 0.7,
            sun_gain: 1.3,
            time_of_day: 3,
            ..Default::default()
        };
        set_reference(&mut s, true);
        assert!(!changed_from_reference(&s), "just switched on");
        // the app: no time button under the Reference's own sky
        (s.reference_sky, s.time_of_day) = (true, 0);
        assert!(!changed_from_reference(&s), "no preset is the Reference's value");
        let gain = s.sun_gain;
        s.sun_gain = 1.5;
        assert!(changed_from_reference(&s));
        s.sun_gain = gain;
        assert!(!changed_from_reference(&s));
        // saved as it is: nothing of the person's is in the look
        let mut store = Store::default();
        save(&s, &mut store, "Plain", None, None);
        assert_eq!(store.get("Plain").unwrap().differences, Map::new());
    }

    #[test]
    fn switching_off_gives_the_users_look_back() {
        let mut s = Settings {
            exposure: 0.7,
            max_particles: 123,
            ..Default::default()
        };
        let mine = read(&s);
        set_reference(&mut s, true);
        assert_eq!(s.max_particles, 123);
        s.exposure = 1.9;
        // what is saved meanwhile is the user's
        assert_eq!(read(&s.to_saved()), mine);
        set_reference(&mut s, false);
        assert_eq!(read(&s), mine);
    }

    #[test]
    fn a_test_variables_value_is_never_written() {
        let mut store = memory();
        let mut s = Settings::default();
        let users = s.shadows;
        s.hold_over(|s| s.shadows = !users);
        set_reference(&mut s, true);
        crate::settings::registry::set(&mut s, "max_particles", 123.into()).unwrap();
        assert_eq!(s.to_saved().shadows, users);
        save(&s, &mut store, "Mine", None, None);
        set_reference(&mut s, false);
        assert_eq!(s.to_saved().shadows, users);
    }

    #[test]
    fn changing_a_debug_setting_keeps_the_reference_on() {
        let mut s = Settings {
            exposure: 0.7,
            ..Default::default()
        };
        set_reference(&mut s, true);
        crate::settings::registry::set(&mut s, "max_particles", 123.into()).unwrap();
        crate::settings::registry::set(&mut s, "exposure", 1.5.into()).unwrap();
        assert!(reference_on(&s));
        assert_eq!(s.to_saved().exposure, 0.7);
        // the list shows what is on screen
        let defaults = serde_json::to_value(Settings::default()).unwrap();
        let listed = crate::settings::registry::entries(&s, &defaults);
        assert_eq!(listed.iter().find(|e| e.key == "exposure").unwrap().value, Value::from(1.5));
    }

    #[test]
    fn a_reset_keeps_the_saved_looks() {
        let mut s = Settings::default();
        s.looks.insert("Mine".to_owned(), older_look(&s));
        s.reset_keeping_account_holding(None);
        assert!(s.looks.contains_key("Mine"));
    }

    #[test]
    fn a_saved_look_keeps_what_was_changed_over_the_reference() {
        let mut store = memory();
        let mut s = Settings::default();
        set_reference(&mut s, true);
        s.sun_gain = 1.5;
        save(&s, &mut store, " Harder sun ", None, None);
        set_reference(&mut s, false);
        assert_eq!(s.sun_gain, 1.0);
        apply(&mut s, &store, "Harder sun").unwrap();
        assert_eq!((s.sun_gain, s.reference_sky), (1.5, true));
        assert!(!reference_on(&s));
    }

    #[test]
    fn the_reference_sky_is_lit_the_modern_way() {
        // the gains act on a tone mapped sky only; a classic one ignores them
        let (sky, water) = reference_environment();
        let env = crate::world::env::Environment::from_eep(&sky, &water, glam::Vec2::ZERO, 128.0);
        assert!(!env.sky.classic && !env.sky.no_post);
    }

    #[test]
    fn loading_the_shared_environment_starts_from_the_reference() {
        let mut s = Settings {
            reference_sky: true,
            time_of_day: 3,
            sun_gain: 1.7,
            ..Default::default()
        };
        s.weather.enabled = true;
        s.weather.amount = 0.6;
        let mine = (s.weather.clone(), s.sea.clone());
        load_shared(&mut s);
        assert!(reference_on(&s));
        assert_eq!(s.sun_gain, 1.0);
        assert!(!s.reference_sky);
        assert_eq!(s.time_of_day, 0);
        // the weather keeps its values but is off; the sea is untouched
        assert!(!s.weather.enabled);
        assert_eq!(s.weather.amount, 0.6);
        assert_eq!(s.sea, mine.1);
        // the toggle gives the person's own back, the weather included
        set_reference(&mut s, false);
        assert_eq!((s.sun_gain, s.reference_sky, s.time_of_day), (1.7, true, 3));
        assert!(s.weather.enabled);
        assert_eq!(s.weather.amount, mine.0.amount);
    }

    #[test]
    fn a_second_shared_load_drops_the_tuning_but_not_the_persons_values() {
        let mut s = Settings {
            sun_gain: 1.7,
            ..Default::default()
        };
        load_shared(&mut s);
        s.sun_gain = 2.5;
        load_shared(&mut s);
        assert_eq!(s.sun_gain, 1.0);
        set_reference(&mut s, false);
        assert_eq!(s.sun_gain, 1.7);
    }

    #[test]
    fn undoing_a_load_gives_back_what_was_shown_and_redoes() {
        let mut s = Settings {
            sun_gain: 1.7,
            ..Default::default()
        };
        s.camera.fov = 0.8;
        assert!(!undo_load(&mut s));
        load_shared(&mut s);
        s.sun_gain = 2.5;
        assert!(undo_load(&mut s));
        assert!(!reference_on(&s));
        assert_eq!((s.sun_gain, s.camera.fov), (1.7, 0.8));
        // again: forward to the loaded look, with the tuning
        assert!(undo_load(&mut s));
        assert!(reference_on(&s));
        assert_eq!(s.sun_gain, 2.5);
        // and the toggle still gives the person's own values back
        set_reference(&mut s, false);
        assert_eq!(s.sun_gain, 1.7);
    }

    #[test]
    fn a_load_over_the_reference_undoes_to_the_reference_and_its_tuning() {
        let mut store = memory();
        let mut s = Settings {
            exposure: 0.7,
            ..Default::default()
        };
        set_reference(&mut s, true);
        s.sun_gain = 2.0;
        save(&s, &mut store, "Mine", None, None);
        apply(&mut s, &store, "Mine").unwrap();
        assert!(!reference_on(&s));
        assert!(undo_load(&mut s));
        assert!(reference_on(&s));
        assert_eq!(s.sun_gain, 2.0);
        set_reference(&mut s, false);
        assert_eq!(s.exposure, 0.7);
    }

    #[test]
    fn a_second_load_replaces_the_kept_look() {
        let mut store = memory();
        let mut s = Settings {
            sun_gain: 1.2,
            ..Default::default()
        };
        apply_named(&mut s, &mut store, "A", 1.4);
        apply_named(&mut s, &mut store, "B", 1.6);
        // the look before the second load (A's own 1.4 was tuned to 1.6 first)
        assert!(undo_load(&mut s));
        assert_eq!(s.sun_gain, 1.6);
        assert!(undo_load(&mut s));
        assert_eq!(s.sun_gain, 1.6);
    }

    fn apply_named(s: &mut Settings, store: &mut Store, name: &str, sun: f32) {
        s.sun_gain = sun;
        save(s, store, name, None, None);
        apply(s, store, name).unwrap();
    }

    #[test]
    fn a_sky_is_kept_only_with_full_rights() {
        let mut store = memory();
        use crate::world::env_edit::{FLAG_NOCOPY, FLAG_NOMOD, FLAG_NOSAVE, FLAG_NOTRANS};
        let (sky, _) = reference_environment();
        for flags in [FLAG_NOCOPY, FLAG_NOMOD, FLAG_NOTRANS, FLAG_NOSAVE] {
            assert_eq!(sky_to_keep(&sky, Some(flags)), None);
        }
        assert_eq!(sky_to_keep(&sky, None), None);
        let classic = SkyFrame {
            can_auto_adjust: true,
            probe_ambiance: 0.0,
            ..sky
        };
        let s = Settings::default();
        save(&s, &mut store, "Classic", sky_to_keep(&classic, Some(0)), None);
        let back = kept(&s, &store, "Classic").0.expect("the classic sky");
        assert!(!back.can_auto_adjust && back.probe_ambiance == 0.0);

        save(&s, &mut store, "Sky", sky_to_keep(&sky, Some(0)), None);
        let back = kept(&s, &store, "Sky").0.expect("the stored sky");
        assert_eq!((back.probe_ambiance, back.can_auto_adjust), (sky.probe_ambiance, false));
        assert_eq!(back.cloud_scroll_rate, sky.cloud_scroll_rate);
    }

    #[test]
    fn a_look_saved_without_a_sky_loads() {
        let look: SavedLook = serde_json::from_str(r#"{"values":{}}"#).expect("an older look");
        assert_eq!(look.sky, None);
    }

    #[test]
    fn the_reference_sun_is_east_and_20_degrees_up() {
        let (sky, _) = reference_environment();
        let sun = sky.sun_rotation * glam::Vec3::X;
        assert!(sun.y.abs() < 1e-4 && sun.x > 0.0);
        assert!((sun.z.asin().to_degrees() - 20.0).abs() < 0.01);
    }

    #[test]
    fn a_saved_look_states_the_field_of_view_only_when_changed() {
        let mut store = memory();
        let mut s = Settings::default();
        save(&s, &mut store, "Plain", None, None);
        s.camera.fov = 0.8;
        save(&s, &mut store, "Zoomed", None, None);
        apply(&mut s, &store, "Plain").unwrap();
        assert_eq!(s.camera.fov, 0.8);
        s.camera.fov = 1.2;
        apply(&mut s, &store, "Zoomed").unwrap();
        assert_eq!(s.camera.fov, 0.8);
        // over the Reference: the person's own stays, unless they zoomed
        s.camera.fov = 0.5;
        set_reference(&mut s, true);
        apply(&mut s, &store, "Plain").unwrap();
        assert_eq!(s.camera.fov, 0.5);
        set_reference(&mut s, true);
        s.camera.fov = 0.7;
        apply(&mut s, &store, "Plain").unwrap();
        assert_eq!(s.camera.fov, 0.7);
    }

    #[test]
    fn the_reference_environment_does_not_scroll() {
        let (sky, water) = reference_environment();
        assert_eq!(sky.cloud_scroll_rate, glam::Vec2::ZERO);
        assert_eq!((water.wave1, water.wave2), (glam::Vec2::ZERO, glam::Vec2::ZERO));
        // the rest of the water is the default one, and the zero is in range
        assert_eq!(water.validated().wave1, glam::Vec2::ZERO);
    }

    #[test]
    fn the_reference_holds_the_default_lens_and_gives_the_persons_back() {
        let mut s = Settings::default();
        s.camera.fov = 0.5;
        set_reference(&mut s, true);
        assert_eq!(s.camera.fov, crate::camera::DEFAULT_FOV);
        // a zoom made meanwhile is dropped with the rest
        s.camera.fov = 1.2;
        set_reference(&mut s, false);
        assert_eq!(s.camera.fov, 0.5);
    }

    #[test]
    fn a_look_writes_the_field_of_view_and_nothing_else_of_the_camera() {
        let mut s = Settings::default();
        s.camera.camera_offset = [1.0, 2.0, 3.0];
        let mut look = Map::new();
        look.insert(LENS_FOV.to_owned(), Value::from(0.9));
        write(&mut s, &look);
        assert_eq!(s.camera.fov, 0.9);
        assert_eq!(s.camera.camera_offset, [1.0, 2.0, 3.0]);
        // no key, or no number: left as it is
        write(&mut s, &Map::new());
        look.insert(LENS_FOV.to_owned(), Value::from("wide"));
        write(&mut s, &look);
        assert_eq!(s.camera.fov, 0.9);
        // out of range: the camera's own bound
        look.insert(LENS_FOV.to_owned(), Value::from(10.0));
        write(&mut s, &look);
        assert!(s.camera.fov < 10.0);
    }

    #[test]
    fn a_saved_look_keeps_the_field_of_view() {
        let mut store = memory();
        let mut s = Settings::default();
        s.camera.fov = 0.8;
        save(&s, &mut store, "Tele", None, None);
        s.camera.fov = 1.0;
        apply(&mut s, &store, "Tele").unwrap();
        assert_eq!(s.camera.fov, 0.8);
    }

    #[test]
    fn looks_are_compared_with_the_reference_and_each_other() {
        let (mut s, mut store) = (Settings::default(), memory());
        set_reference(&mut s, true);
        save(&s, &mut store, "Plain", None, None);
        s.exposure = 1.5;
        s.weather.enabled = true;
        s.weather.fog_density = 0.9;
        s.draw_distance = 64.0;
        save(&s, &mut store, "Fog", None, None);
        let paths = |found: Compared| found.rows.into_iter().map(|row| row.path).collect::<Vec<_>>();
        assert!(paths(compare(&s, &store, "Plain", None).unwrap()).is_empty());
        let changed = ["draw_distance", "exposure", "weather.enabled", "weather.fog_density"];
        assert_eq!(paths(compare(&s, &store, "Fog", None).unwrap()), changed);
        let found = compare(&s, &store, "Plain", Some("Fog")).unwrap();
        assert_eq!(found.rows[0].left, Held::NotSet);
        assert_eq!(paths(found), changed);
        assert_eq!(compare(&s, &store, "Gone", None), Err(NotLoaded::Unknown));
    }

    #[test]
    fn an_older_look_is_listed_as_it_loads_and_leaves_the_private_values() {
        let (mut s, store) = (Settings::default(), memory());
        let mut look = older_look(&s);
        look.values.insert("motion_blur".into(), serde_json::json!({"enabled": true}));
        s.looks.insert("Old".into(), look);
        let rows = compare(&s, &store, "Old", None).unwrap().rows;
        assert!(rows.iter().any(|row| row.path == "motion_blur.enabled"), "{rows:?}");
        s.weather.debris_pictures_paper = vec!["C:/mine.png".into()];
        apply(&mut s, &store, "Old").unwrap();
        assert!(s.motion_blur.enabled);
        assert_eq!(s.weather.debris_pictures_paper.len(), 1);
        // loaded over the Reference, which holds none of them
        set_reference(&mut s, true);
        apply(&mut s, &store, "Old").unwrap();
        assert_eq!(s.weather.debris_pictures_paper.len(), 1);
    }

    #[test]
    fn an_older_looks_unreadable_value_is_named_as_such() {
        let (mut s, store) = (Settings::default(), memory());
        let mut look = older_look(&s);
        look.values.insert("tonemapper".into(), serde_json::json!("of a newer build"));
        s.looks.insert("Old".into(), look);
        let rows = compare(&s, &store, "Old", None).unwrap().rows;
        assert!(
            rows.iter().any(|row| row.path == "tonemapper" && row.left == Held::Unreadable),
            "{rows:?}"
        );
        assert_eq!(apply(&mut s, &store, "Old"), Ok(vec!["tonemapper".to_owned()]));
    }

    #[test]
    fn water_is_kept_only_with_full_rights_and_its_loss_is_told() {
        let (_, water) = reference_environment();
        for flags in [
            crate::world::env_edit::FLAG_NOCOPY,
            crate::world::env_edit::FLAG_NOMOD,
            crate::world::env_edit::FLAG_NOTRANS,
        ] {
            assert_eq!(water_to_keep(&water, Some(flags)), None);
        }
        assert_eq!(water_to_keep(&water, None), None);
        let (mut s, mut store) = (Settings::default(), memory());
        save(&s, &mut store, "Bare", None, None);
        assert_eq!(not_kept(&s, &store, "Bare"), (true, true));
        save(&s, &mut store, "Wet", None, water_to_keep(&water, Some(0)));
        assert_eq!(not_kept(&s, &store, "Wet"), (true, false));
        assert_eq!(kept(&s, &store, "Wet"), (None, Some(water)));
        let rows = compare(&s, &store, "Bare", Some("Wet")).unwrap().rows;
        let density = rows.iter().find(|row| row.path == "water.fog_density").expect("the water row");
        assert_eq!(density.left, Held::NotSaved);
        assert!(matches!(density.right, Held::Value(_)));
        // the Reference's own sky and water are the look's `reference_sky`
        set_reference(&mut s, true);
        save(&s, &mut store, "Plain", None, None);
        assert_eq!(not_kept(&s, &store, "Plain"), (false, false));
        let old: LookFile = serde_json::from_str(r#"{"format":1,"name":"Old","base":1,"differences":{}}"#).unwrap();
        assert_eq!(old.water, None);
    }

    #[test]
    fn every_sky_and_water_value_that_differs_has_a_row_and_no_picture_id() {
        let (sky, water) = reference_environment();
        let other = Uuid::from_u128(7);
        let changed = SkyFrame {
            dome_offset: 0.5,
            dome_radius: 100.0,
            glow: sky.glow + glam::Vec3::Y,
            sun_id: other,
            moon_id: other,
            cloud_id: other,
            rainbow_id: other,
            halo_id: other,
            gamma: 2.0,
            ..sky
        };
        let mut rows = Vec::new();
        value_rows(&mut rows, "sky", sky_values(&sky), sky_values(&changed));
        value_rows(
            &mut rows,
            "water",
            water_values(&water),
            water_values(&WaterFrame {
                normal_map: other,
                ..water
            }),
        );
        let paths: Vec<&str> = rows.iter().map(|row| row.path.as_str()).collect();
        for path in [
            "sky.dome_offset",
            "sky.dome_radius",
            "sky.glow_offset",
            "sky.sun_picture",
            "sky.moon_picture",
            "sky.cloud_picture",
            "sky.rainbow_picture",
            "sky.halo_picture",
            "sky.gamma",
            "water.normal_picture",
        ] {
            assert!(paths.contains(&path), "{path}: {paths:?}");
        }
        assert_eq!(rows.len(), 10);
        assert!(!format!("{rows:?}").contains(&other.to_string()));
    }

    #[test]
    fn a_look_without_differences_is_the_reference() {
        let (mut s, mut store) = (Settings::default(), memory());
        set_reference(&mut s, true);
        save(&s, &mut store, "Plain", None, None);
        assert!(store.get("Plain").unwrap().differences.is_empty());
        set_reference(&mut s, false);
        s.exposure = 0.7;
        s.draw_distance = 96.0;
        assert_eq!(apply(&mut s, &store, "Plain"), Ok(Vec::new()));
        let mut expected = base(1).unwrap();
        // the two optional ones stay the person's own
        expected.insert("draw_distance".to_owned(), serde_json::to_value(96.0_f32).unwrap());
        assert_eq!(read(&s), expected);
    }

    #[test]
    fn a_look_states_only_what_differs() {
        let (mut s, mut store) = (Settings::default(), memory());
        set_reference(&mut s, true);
        s.weather.enabled = true;
        s.weather.fog_density = 0.9;
        s.exposure = 1.5;
        save(&s, &mut store, "Fog", None, None);
        let look = store.get("Fog").unwrap();
        let stated: Vec<&str> = look.differences.keys().map(String::as_str).collect();
        assert_eq!(stated, ["exposure", "weather.enabled", "weather.fog_density"]);
        set_reference(&mut s, false);
        assert_eq!(apply(&mut s, &store, "Fog"), Ok(Vec::new()));
        assert_eq!((s.weather.fog_density, s.exposure), (0.9, 1.5));
    }

    #[test]
    fn moving_and_private_values_are_not_saved_and_the_private_ones_stay() {
        let (mut s, mut store) = (Settings::default(), memory());
        s.weather.enabled = true;
        s.weather.precipitation_on = true;
        s.weather.wind_on = true;
        s.motion_blur.enabled = true;
        s.water_effects.enabled = true;
        s.weather.debris_pictures_paper = vec!["C:/mine.png".into()];
        save(&s, &mut store, "Still", None, None);
        let stated = &store.get("Still").unwrap().differences;
        for path in ["weather.precipitation_on", "weather.wind_on", "motion_blur", "water_effects"] {
            assert!(stated.keys().all(|k| !k.starts_with(path)), "{path} saved: {stated:?}");
        }
        assert!(!serde_json::to_string(stated).unwrap().contains("mine.png"));
        apply(&mut s, &store, "Still").unwrap();
        assert!(!s.weather.precipitation_on && !s.motion_blur.enabled);
        assert_eq!(s.weather.debris_pictures_paper, [std::path::PathBuf::from("C:/mine.png")]);
    }

    #[test]
    fn what_a_look_cannot_set_is_left_out_and_named() {
        let (mut s, mut store) = (Settings::default(), memory());
        let differences = serde_json::json!({
            "exposure": 1.5,
            "from_a_newer_build": true,
            "weather.from_a_newer_build": 1,
            "sun_gain": "bright",
            "weather.precipitation_on": true,
        });
        let look = LookFile {
            format: store::FORMAT,
            name: "New".to_owned(),
            base: 1,
            differences: differences.as_object().unwrap().clone(),
            sky: None,
            water: None,
            my_lights_on: None,
        };
        store.put(look.clone());
        let mut skipped = apply(&mut s, &store, "New").unwrap();
        skipped.sort();
        assert_eq!(
            skipped,
            [
                "from_a_newer_build",
                "sun_gain",
                "weather.from_a_newer_build",
                "weather.precipitation_on"
            ]
        );
        assert_eq!((s.exposure, s.sun_gain, s.weather.precipitation_on), (1.5, 1.0, false));
        let rows = compare(&s, &store, "New", None).unwrap().rows;
        let left_out = |row: &&differences::Row| matches!(row.left, Held::Unreadable | Held::Still);
        assert_eq!(rows.iter().filter(left_out).count(), skipped.len());
        store.put(LookFile { base: 2, ..look });
        s.exposure = 0.7;
        assert_eq!(apply(&mut s, &store, "New"), Err(NotLoaded::Base(2)));
        assert_eq!(s.exposure, 0.7);
    }

    #[test]
    fn an_older_look_applies_as_before_until_saved_again() {
        let (mut s, mut store) = (Settings::default(), memory());
        s.exposure = 1.5;
        s.looks.insert("Old".to_owned(), older_look(&s));
        s.exposure = 0.7;
        assert_eq!(apply(&mut s, &store, "Old"), Ok(Vec::new()));
        assert_eq!(s.exposure, 1.5);
        save(&s, &mut store, "Old", None, None);
        // in memory only, so the one in settings.json stays, behind it
        assert!(!written(&mut s, &mut store).1 && store.get("Old").is_some());
        assert_eq!(names(&s, &store), ["Old"]);
        delete(&mut s, &mut store, "Old");
        assert_eq!(apply(&mut s, &store, "Old"), Err(NotLoaded::Unknown));
    }

    #[test]
    fn a_saved_look_states_the_draw_distance_only_when_changed() {
        let (mut s, mut store) = (Settings::default(), memory());
        s.draw_distance = 128.0;
        save(&s, &mut store, "Plain", None, None);
        s.draw_distance = 64.0;
        save(&s, &mut store, "Near", None, None);
        apply(&mut s, &store, "Plain").unwrap();
        assert_eq!(s.draw_distance, 64.0);
        s.draw_distance = 256.0;
        apply(&mut s, &store, "Near").unwrap();
        assert_eq!(s.draw_distance, 64.0);
    }

    #[test]
    fn contrast_is_zero_at_equal_gains() {
        assert_eq!(contrast_stops(1.0, 1.0), Some(0.0));
        assert_eq!(contrast_stops(2.0, 0.5), Some(2.0));
        assert_eq!(contrast_stops(0.0, 1.0), None);
    }
}
