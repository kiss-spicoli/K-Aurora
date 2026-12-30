//! Looks: named sets of the settings that decide how the 3D view is drawn,
//! and the Calibration Reference, a complete one that is switched on over
//! the user's values and off again (ui/looks_window.rs).
//!
//! A look holds every render setting but the particle ones, which it leaves
//! as they are.

use crate::settings::Settings;
use crate::world::eep::{SkyFrame, WaterFrame};
use serde_json::{Map, Value};

/// The Calibration Reference, every field of [`KEYS`].
const REFERENCE: &str = include_str!("reference.json");

/// A sun or ambient gain stays in this range.
pub const GAIN_RANGE: std::ops::RangeInclusive<f32> = 0.0..=3.0;

/// "Light balance"'s gains of sunlight, ambient light and reflections as
/// drawn: within their range, and none while @setenv holds the environment
/// (`held`), as the distances.
pub fn drawn_gains(set: [f32; 3], held: bool) -> [f32; 3] {
    if held {
        return [1.0; 3];
    }
    set.map(|gain| gain.clamp(0.0, *GAIN_RANGE.end()))
}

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

/// The sky to store in a look, None when it may not be kept: rights unknown
/// or less than copy, modify and transfer (the strictest rule of AGENTS.md
/// section 2), or a classic sky (no probe ambiance). `flags` are the settings
/// flags of the shown sky's source.
pub fn sky_to_keep(sky: &SkyFrame, flags: Option<u32>) -> Option<String> {
    let rights = crate::world::env_edit::Rights::from_flags(flags?);
    let full = rights.save && rights.copy && rights.modify && rights.transfer;
    (full && !sky.can_auto_adjust).then(|| aurora_llsd::to_notation(&sky.settings_llsd()))
}

/// The sky stored in the saved look `name`.
pub fn kept_sky(s: &Settings, name: &str) -> Option<SkyFrame> {
    let text = s.looks.get(name)?.sky.as_ref()?;
    let map = aurora_llsd::from_notation(text.as_bytes()).ok()?;
    crate::world::eep::sky_frame_over(&SkyFrame::default(), &map)
}

fn reference() -> Map<String, Value> {
    serde_json::from_str(REFERENCE).unwrap_or_default()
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
    let restore = s.look_held.take();
    s.photo_held = None;
    s.draw_stepping = None;
    s.autotune_hold = None;
    match held {
        Some(held) => {
            write(s, &reference());
            s.look_held = Some(Box::new(held));
        }
        None => {
            if let Some(mine) = restore {
                write(s, &mine);
            }
        }
    }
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

/// What a test run gives back when it ends (app/test_pictures.rs).
pub(crate) fn before_run(s: &Settings) -> LookUndo {
    shown(s)
}

/// Put back what `before_run` kept, the Reference's tuning with it.
pub(crate) fn after_run(s: &mut Settings, kept: LookUndo) {
    s.photo_held = None;
    s.draw_stepping = None;
    s.autotune_hold = None;
    write(s, &kept.values);
    s.look_held = kept.held;
}

/// The user's own never-draw list and large-surface protection, which the
/// Reference's set empties and switches off: a test run keeps them as they are.
pub(crate) fn own_protections(s: &Settings) -> Map<String, Value> {
    let mut own = s.look_held.as_deref().cloned().unwrap_or_else(|| read(&s.to_saved()));
    own.retain(|key, _| key == "render_exceptions" || key.starts_with("large_surface_"));
    own
}

pub(crate) fn keep_protections(s: &mut Settings, own: &Map<String, Value>) {
    write(s, own);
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
    write(s, &before.values);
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
    if reference_on(s) {
        // already on: start again from the Reference, not from what was tuned
        write(s, &reference());
    } else {
        set_reference(s, true);
    }
    s.weather = weather;
    s.sea = sea;
    s.reference_sky = false;
    s.time_of_day = 0;
    s.weather.enabled = false;
}

/// Keep the look shown as `name` (a known name is replaced).
pub fn save(s: &mut Settings, name: &str, sky: Option<String>) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let mut values = if reference_on(s) { read(s) } else { read(&s.to_saved()) };
    // the field of view is optional in a saved look: one left at the default
    // is not stated (`apply` says what is then shown)
    // (with room for the last bit of a zoom in and back out)
    let default = f64::from(crate::camera::DEFAULT_FOV);
    if values
        .get(LENS_FOV)
        .and_then(Value::as_f64)
        .is_some_and(|v| (v - default).abs() < 1e-6)
    {
        values.remove(LENS_FOV);
    }
    s.looks.insert(name.to_owned(), SavedLook { values, sky });
}

/// Make the saved look `name` the user's own values.
pub fn apply(s: &mut Settings, name: &str) {
    let Some(look) = s.looks.get(name).cloned() else {
        return;
    };
    keep_for_undo(s);
    // a look that states no field of view leaves the person's own, unless they
    // zoomed away from the Reference's while it was on: then that one stays
    let shown_fov = s.camera.fov;
    set_reference(s, false);
    let stated = look.values.get(LENS_FOV).and_then(Value::as_f64).is_some();
    if !stated && (shown_fov - crate::camera::DEFAULT_FOV).abs() >= 1e-6 {
        s.camera.fov = shown_fov;
    }
    s.photo_held = None;
    s.draw_stepping = None;
    s.autotune_hold = None;
    write(s, &look.values);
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

/// Sunlight over ambient light, in stops, from the two gains: how far they
/// move the contrast between lit and shadowed surfaces.
pub fn contrast_stops(sun: f32, ambient: f32) -> Option<f32> {
    (sun > 0.0 && ambient > 0.0).then(|| (sun / ambient).log2())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_balance_is_held_with_the_environment() {
        assert_eq!(super::drawn_gains([2.0, 0.5, 9.0], false), [2.0, 0.5, *super::GAIN_RANGE.end()]);
        assert_eq!(super::drawn_gains([2.0, 0.5, 3.0], true), [1.0; 3]);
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
        let mut s = Settings::default();
        let users = s.shadows;
        s.hold_over(|s| s.shadows = !users);
        set_reference(&mut s, true);
        crate::settings::registry::set(&mut s, "max_particles", 123.into()).unwrap();
        assert_eq!(s.to_saved().shadows, users);
        save(&mut s, "Mine", None);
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
        save(&mut s, "Mine", None);
        s.reset_keeping_account_holding(None);
        assert!(s.looks.contains_key("Mine"));
    }

    #[test]
    fn a_saved_look_keeps_what_was_changed_over_the_reference() {
        let mut s = Settings::default();
        set_reference(&mut s, true);
        s.sun_gain = 1.5;
        save(&mut s, " Harder sun ", None);
        set_reference(&mut s, false);
        assert_eq!(s.sun_gain, 1.0);
        apply(&mut s, "Harder sun");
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
        let mut s = Settings {
            exposure: 0.7,
            ..Default::default()
        };
        set_reference(&mut s, true);
        s.sun_gain = 2.0;
        save(&mut s, "Mine", None);
        apply(&mut s, "Mine");
        assert!(!reference_on(&s));
        assert!(undo_load(&mut s));
        assert!(reference_on(&s));
        assert_eq!(s.sun_gain, 2.0);
        set_reference(&mut s, false);
        assert_eq!(s.exposure, 0.7);
    }

    #[test]
    fn a_second_load_replaces_the_kept_look() {
        let mut s = Settings {
            sun_gain: 1.2,
            ..Default::default()
        };
        apply_named(&mut s, "A", 1.4);
        apply_named(&mut s, "B", 1.6);
        // the look before the second load (A's own 1.4 was tuned to 1.6 first)
        assert!(undo_load(&mut s));
        assert_eq!(s.sun_gain, 1.6);
        assert!(undo_load(&mut s));
        assert_eq!(s.sun_gain, 1.6);
    }

    fn apply_named(s: &mut Settings, name: &str, sun: f32) {
        s.sun_gain = sun;
        save(s, name, None);
        apply(s, name);
    }

    #[test]
    fn a_sky_is_kept_only_with_full_rights_and_an_ambiance() {
        use crate::world::env_edit::{FLAG_NOCOPY, FLAG_NOMOD, FLAG_NOSAVE, FLAG_NOTRANS};
        let (sky, _) = reference_environment();
        for flags in [FLAG_NOCOPY, FLAG_NOMOD, FLAG_NOTRANS, FLAG_NOSAVE] {
            assert_eq!(sky_to_keep(&sky, Some(flags)), None);
        }
        assert_eq!(sky_to_keep(&sky, None), None);
        let classic = SkyFrame {
            can_auto_adjust: true,
            ..sky
        };
        assert_eq!(sky_to_keep(&classic, Some(0)), None);

        let mut s = Settings::default();
        save(&mut s, "Sky", sky_to_keep(&sky, Some(0)));
        let back = kept_sky(&s, "Sky").expect("the stored sky");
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
        let mut s = Settings::default();
        save(&mut s, "Plain", None);
        s.camera.fov = 0.8;
        save(&mut s, "Zoomed", None);
        apply(&mut s, "Plain");
        assert_eq!(s.camera.fov, 0.8);
        s.camera.fov = 1.2;
        apply(&mut s, "Zoomed");
        assert_eq!(s.camera.fov, 0.8);
        // over the Reference: the person's own stays, unless they zoomed
        s.camera.fov = 0.5;
        set_reference(&mut s, true);
        apply(&mut s, "Plain");
        assert_eq!(s.camera.fov, 0.5);
        set_reference(&mut s, true);
        s.camera.fov = 0.7;
        apply(&mut s, "Plain");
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
        let mut s = Settings::default();
        s.camera.fov = 0.8;
        save(&mut s, "Tele", None);
        s.camera.fov = 1.0;
        apply(&mut s, "Tele");
        assert_eq!(s.camera.fov, 0.8);
    }

    #[test]
    fn a_gain_from_the_file_is_held_at_loading() {
        let settings = crate::settings::Settings {
            sun_gain: f32::NAN,
            ambient_gain: -2.0,
            reflection_gain: 40.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(
            [settings.sun_gain, settings.ambient_gain, settings.reflection_gain],
            [1.0, 0.0, 3.0]
        );
    }

    #[test]
    fn contrast_is_zero_at_equal_gains() {
        assert_eq!(contrast_stops(1.0, 1.0), Some(0.0));
        assert_eq!(contrast_stops(2.0, 0.5), Some(2.0));
        assert_eq!(contrast_stops(0.0, 1.0), None);
    }
}
