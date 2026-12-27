//! Which values the Calibration Reference fixes, and which of the others a
//! look carries. `reference.json` states a value for every setting of a look:
//! the start of every look. Switching the Reference on writes only [`FIXED`]
//! over the person's own.

use super::differences::{at, set, under};
use serde_json::{Map, Value};

/// The settings and members of version 1 of the Reference. One joins or
/// leaves only with two pictures that show why, and the version goes up (from
/// the first release on: version 1 may still be settled).
pub(crate) const FIXED: &[&str] = &[
    // image
    "exposure",
    "sun_gain",
    "ambient_gain",
    "reflection_gain",
    "tonemapper",
    "tonemap_mix",
    "sharpen",
    "glow",
    "bloom",
    "hdr_emissive",
    "color_blindness",
    "camera.fov",
    "dof.enabled",
    "motion_blur.enabled",
    "distance_bands.enabled",
    "world_look.on",
    // light, shadows, reflections
    "shadows",
    "shadow_quality",
    "shadow_intensity",
    "soft_shadows",
    "contact_shadows",
    "projector_shadows",
    "ssao",
    "ao_method",
    "gtao_quality",
    "ssr",
    "screen_indirect_light",
    "reflection_probes",
    "probe_count",
    "probe_range",
    "water_reflections",
    "mirrors",
    "ray_tracing.enabled",
    "local_light_count",
    "light_priority_by_aim",
    "others_attached_lights",
    "stage_light",
    // sampling and scaling
    "anisotropy",
    "antialiasing",
    "specular_aa",
    "normal_precision",
    "render_scale_percent",
    "render_scale_auto",
    "dlss",
    "dlss_rr",
    "metalfx",
    // detail and distance
    "draw_distance",
    "lod_factor",
    "tree_lod_factor",
    "smooth_lod",
    "lod_lighten",
    "lod_repair",
    "occlusion_culling",
    "max_avatars",
    "max_complexity",
    "max_attachment_area",
    "max_texture_resolution",
    "texture_budget_auto",
    "texture_budget_mb",
    "pbr_enabled",
    "blend_order",
    "render_exceptions",
    "large_surface_protection",
    // Autotune
    "autotune.continuous",
    "autotune.target_fps",
    "autotune.strategy",
    "autotune.min_draw_distance",
    "autotune.by_distance",
    // sky, water, world
    "reference_sky",
    "time_of_day",
    "force_midday",
    "colored_sky_ambient",
    "volumetric_clouds",
    "sun_rays",
    "planet_curvature",
    "far_terrain",
    "far_objects",
    "night_sky",
    "night_sky_gain",
    "night_sky_hour",
    "night_sky_latitude",
    "night_sky_longitude",
    "night_sky_milky_way",
    "night_sky_place",
    "water_effects.enabled",
    "weather.enabled",
    // motion that shows in a still
    "avatar_physics",
    "avatar_physics_detail",
];

/// Speed, loading, passing transitions and accessibility: the person's own,
/// which neither the Reference nor a look writes.
pub(crate) const LIVE: &[&str] = &[
    "reduce_motion",
    "object_fade",
    "draw_distance_stepping",
    "loading_avatars",
    "avatar_loading_mode",
    "adaptive_texture_loading",
    "prioritize_world_textures",
    "fsr_fg",
    "dlss_fg",
    "metalfx_fg",
    "autotune.impostor_distance",
    "autotune.keep_continuous",
];

/// Is `path` one of the live settings, or a member of one?
pub(super) fn live(path: &str) -> bool {
    LIVE.iter().any(|held| under(path, held))
}

/// The switch a feature's dials hang on.
#[derive(Clone, Copy)]
enum Switch {
    /// A yes or no at this path.
    Flag(&'static str),
    ColorFilter,
    /// FSR: its anti-aliasing, or a picture drawn smaller.
    Upscaling,
    /// Either of the two changes to worn meshes.
    WornLod,
}

impl Switch {
    fn on(self, look: &Map<String, Value>) -> bool {
        let flag = |path| at(look, path).and_then(Value::as_bool) == Some(true);
        let number = |path| at(look, path).and_then(Value::as_u64);
        match self {
            Switch::Flag(path) => flag(path),
            Switch::ColorFilter => at(look, "color_blindness").and_then(Value::as_str) != Some("Off"),
            Switch::Upscaling => {
                number("antialiasing") == Some(7)
                    || number("render_scale_percent").is_some_and(|percent| percent < 100)
                    || flag("render_scale_auto")
            }
            Switch::WornLod => flag("lod_lighten") || flag("lod_repair"),
        }
    }
}

/// The dials of each feature: what a look carries when the feature is on in
/// it, and leaves to the person when it is off. A member in [`FIXED`] is the
/// Reference's either way.
const DIALS: &[(Switch, &[&str])] = &[
    (Switch::Flag("bloom"), &["bloom_strength"]),
    (Switch::ColorFilter, &["color_blindness_strength"]),
    (Switch::Flag("distance_bands.enabled"), &["distance_bands"]),
    (Switch::Flag("dlss"), &["dlss_model"]),
    (Switch::Flag("dlss_rr"), &["dlss_rr_model"]),
    (Switch::Flag("dof.enabled"), &["dof"]),
    (Switch::Flag("far_terrain"), &["far_terrain_km"]),
    (Switch::Upscaling, &["fsr_quality", "fsr_sharpness"]),
    (
        Switch::Flag("large_surface_protection"),
        &[
            "large_surface_prim_threshold",
            "large_surface_sculpt_threshold",
            "large_surface_frame_max",
        ],
    ),
    (Switch::WornLod, &["lod_worn_distance", "lod_worn_original"]),
    (Switch::Flag("metalfx"), &["metalfx_reactive"]),
    (Switch::Flag("motion_blur.enabled"), &["motion_blur"]),
    (Switch::Flag("planet_curvature"), &["planet_radius_km"]),
    (Switch::Flag("projector_shadows"), &["projector_shadow_limit"]),
    (
        Switch::Flag("ray_tracing.enabled"),
        &[
            "ray_tracing",
            "rt_gi_probes",
            "rt_lamp_softness",
            "rt_quality",
            "rt_shadow_lamps",
            "rt_sun_softness",
        ],
    ),
    (Switch::Flag("screen_indirect_light"), &["screen_indirect_intensity"]),
    (Switch::Flag("soft_shadows"), &["shadow_softness"]),
    (Switch::Flag("sun_rays"), &["sun_rays_strength"]),
    (Switch::Flag("water_effects.enabled"), &["sea", "water_effects"]),
    (Switch::Flag("weather.enabled"), &["weather"]),
    (Switch::Flag("world_look.on"), &["world_look"]),
];

/// Take `from`'s values at `path` into `look`, all but the Reference's own
/// members of it.
fn take(look: &mut Map<String, Value>, from: &Map<String, Value>, path: &str) {
    let kept: Vec<(&str, Option<Value>)> = FIXED
        .iter()
        .filter(|fixed| under(fixed, path))
        .map(|fixed| (*fixed, at(look, fixed).cloned()))
        .collect();
    set(look, path, at(from, path));
    for (fixed, value) in kept {
        set(look, fixed, value.as_ref());
    }
}

/// Take the values of each of `paths` from `from`.
fn copy(look: &mut Map<String, Value>, from: &Map<String, Value>, paths: &[&str]) {
    for path in paths {
        set(look, path, at(from, path));
    }
}

/// The person's own look `mine` with the Reference's fixed values over it.
pub(crate) fn over_own(mut mine: Map<String, Value>, reference: &Map<String, Value>) -> Map<String, Value> {
    copy(&mut mine, reference, FIXED);
    mine
}

/// `look`, with what is never the Reference's or a look's taken from `mine`.
pub(crate) fn keep_live(mut look: Map<String, Value>, mine: &Map<String, Value>) -> Map<String, Value> {
    copy(&mut look, mine, LIVE);
    look
}

/// Put `from`'s values where `look` does not speak: what is live, and the
/// dials of the features that are off in `look`, but for the dials `stated`: a file of an older build may state
/// them. What is live stays the person's even so.
pub(super) fn leave_unnamed(look: &mut Map<String, Value>, from: &Map<String, Value>, stated: &[&str]) {
    let off: Vec<&str> = DIALS
        .iter()
        .filter(|(switch, _)| !switch.on(look))
        .flat_map(|(_, dials)| dials.iter().copied())
        .collect();
    let was = look.clone();
    for path in off {
        take(look, from, path);
    }
    copy(look, from, LIVE);
    for path in stated.iter().filter(|path| !live(path)) {
        set(look, path, at(&was, path));
    }
    // a file may state a whole value that holds what is live
    copy(look, from, LIVE);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaves(path: &str, value: &Value, found: &mut Vec<String>) {
        match value.as_object() {
            Some(members) if !members.is_empty() => {
                for (name, member) in members {
                    leaves(&format!("{path}.{name}"), member, found);
                }
            }
            _ => found.push(path.to_owned()),
        }
    }

    #[test]
    fn every_value_of_a_look_is_fixed_live_or_a_features_dial() {
        let reference = super::super::reference();
        let mut all = Vec::new();
        for (key, value) in &reference {
            leaves(key, value, &mut all);
        }
        let among = |leaf: &str, paths: &[&str]| paths.iter().any(|path| under(leaf, path));
        for leaf in &all {
            let dial = DIALS.iter().any(|(_, dials)| among(leaf, dials));
            let ways = [among(leaf, FIXED), among(leaf, LIVE)];
            assert!(ways != [true, true], "{leaf} is both fixed and live");
            assert!(ways[0] || ways[1] || dial, "{leaf} has no place");
        }
        assert_eq!(FIXED.len(), 88);
        for path in FIXED.iter().chain(LIVE) {
            assert!(at(&reference, path).is_some(), "no {path}");
        }
        assert_eq!(all.iter().filter(|leaf| among(leaf, FIXED)).count(), 88);
    }
}
