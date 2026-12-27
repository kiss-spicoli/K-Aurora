// Original copyright notices of the code this file ports or follows, from the
// KStorm viewer sources (indra/, built on AyaneStorm, itself built on
// Firestorm):
//   newview/ksbands.cpp, newview/ksbands.h,
//   newview/skins/default/xui/en/floater_ks_lighting_distance_bands.xml
//     written by Kissmy Spicoli (KStorm); no copyright line
//     no licence in its header: originally the sources' LICENSE (LGPL 2.1)
// Translated to Rust and modified by the Aurora Viewer contributors from
// December 2026 on (dates in the Git history). LGPL 2.1 code is distributed
// here under GPL-3.0-or-later.
// See NOTICE.md.

//! Distance bands: brightness and tint by distance from the camera, leaving
//! the local lights (prim and worn ones) as they are. KStorm's
//! Distance Bands (KSBands). A viewer setting (`Settings::distance_bands`),
//! as KStorm's KSBands* are, with a window of its own (`ui::distance_bands`).
//! The renderer does the shading (`aurora_render::DistanceBands`).

pub mod auto;

use aurora_render::DistanceBands as FrameBands;
use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Automatic edges against the square root of the draw distance; the outer
/// edge is also at least this share of it (about 1% and 10% at 1024 m).
const AUTO_INNER_FACTOR: f32 = 0.32;
const AUTO_OUTER_FACTOR: f32 = 1.6;
const AUTO_OUTER_SHARE: f32 = 0.1;
/// A hand-set outer edge stays this many times past the inner one, so the two
/// blends do not overlap.
pub const MIN_EDGE_SPACING: f32 = 1.6;

/// The sliders' ranges, KStorm's: edges in metres, brightness in stops.
pub const INNER_RANGE: std::ops::RangeInclusive<f32> = 0.1..=200.0;
pub const OUTER_RANGE: std::ops::RangeInclusive<f32> = 0.2..=512.0;
pub const EXPOSURE_RANGE: std::ops::RangeInclusive<f32> = -6.0..=2.0;
/// The sun's and the moon's rays' own brightness, in stops (Aurora's own).
pub const RAYS_RANGE: std::ops::RangeInclusive<f32> = -2.0..=2.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DistanceBands {
    pub enabled: bool,
    /// Colour the bands on screen: for this session only.
    #[serde(skip)]
    pub show: bool,
    /// Use `inner` and `outer` instead of the draw distance's.
    pub manual_edges: bool,
    /// Without `manual_edges`: take the edges from what the camera sees
    /// (`auto`), not from the draw distance (Aurora's own).
    pub from_scene: bool,
    /// Points of the grid the scene is read at (`auto::POINTS`).
    pub points: u32,
    pub inner: f32,
    pub outer: f32,
    /// Stops: -1 is half as bright. Near is Aurora's own: KStorm leaves it
    /// as it is.
    pub near_exposure: f32,
    /// sRGB, white leaves the colour alone.
    pub near_tint: [f32; 3],
    pub mid_exposure: f32,
    /// sRGB, white leaves the colour alone.
    pub mid_tint: [f32; 3],
    pub far_exposure: f32,
    pub far_tint: [f32; 3],
    /// The water's own brightness in stops, over the bands: the whole water,
    /// what shows through it included.
    pub water_near_exposure: f32,
    pub water_mid_exposure: f32,
    pub water_far_exposure: f32,
    /// The sun's and the moon's rays' own brightness in stops, while the
    /// bands are on: they no longer fade with Far (Aurora's own).
    pub rays_exposure: f32,
}

impl Default for DistanceBands {
    fn default() -> Self {
        DistanceBands {
            enabled: false,
            show: false,
            manual_edges: false,
            from_scene: true,
            points: 256,
            inner: 2.5,
            outer: 12.5,
            near_exposure: 0.0,
            near_tint: [1.0; 3],
            mid_exposure: 0.0,
            mid_tint: [1.0; 3],
            far_exposure: 0.0,
            far_tint: [1.0; 3],
            water_near_exposure: 0.0,
            water_mid_exposure: 0.0,
            water_far_exposure: 0.0,
            rays_exposure: 0.0,
        }
    }
}

/// A value of the saved file, kept within its range.
fn within(v: f32, range: std::ops::RangeInclusive<f32>) -> f32 {
    if v.is_finite() {
        v.clamp(*range.start(), *range.end())
    } else {
        0.0_f32.clamp(*range.start(), *range.end())
    }
}

/// A band's linear gain: its brightness times its tint.
fn gain(exposure: f32, tint: [f32; 3]) -> Vec3 {
    let linear = |c: f32| {
        let c = within(c, 0.0..=1.0);
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    Vec3::new(linear(tint[0]), linear(tint[1]), linear(tint[2])) * within(exposure, EXPOSURE_RANGE).exp2()
}

impl DistanceBands {
    /// The scene is to be read for the edges.
    pub fn reads_scene(&self) -> bool {
        self.enabled && self.from_scene && !self.manual_edges
    }

    /// Where Mid and Far start, metres from the camera. `found` is what the
    /// scene gave (`auto::Finder::edges`).
    pub fn edges(&self, draw_distance: f32, found: Option<(f32, f32)>) -> (f32, f32) {
        if self.manual_edges {
            let inner = within(self.inner, INNER_RANGE);
            let outer = within(self.outer, OUTER_RANGE).max(inner * MIN_EDGE_SPACING);
            return (inner, outer);
        }
        match found {
            Some(found) if self.from_scene => found,
            _ => Self::rule_edges(draw_distance),
        }
    }

    /// The edges by the draw distance.
    pub fn rule_edges(draw_distance: f32) -> (f32, f32) {
        let distance = draw_distance.max(1.0);
        let root = distance.sqrt();
        (
            AUTO_INNER_FACTOR * root,
            (AUTO_OUTER_FACTOR * root).max(AUTO_OUTER_SHARE * distance),
        )
    }

    /// After one hand-set edge was changed, moves the other so that Far stays
    /// [`MIN_EDGE_SPACING`] past Mid. When the pushed edge reaches the end of
    /// its range, the changed one stops there too.
    pub fn push_edges(&mut self, far_moved: bool) {
        if far_moved {
            self.inner = self.inner.min(self.outer / MIN_EDGE_SPACING).max(*INNER_RANGE.start());
            self.outer = self.outer.max(self.inner * MIN_EDGE_SPACING);
        } else {
            self.outer = self.outer.max(self.inner * MIN_EDGE_SPACING).min(*OUTER_RANGE.end());
            self.inner = self.inner.min(self.outer / MIN_EDGE_SPACING);
        }
    }

    /// What the frame draws: None while off.
    pub fn frame(&self, draw_distance: f32, found: Option<(f32, f32)>) -> Option<FrameBands> {
        if !self.enabled {
            return None;
        }
        let (inner, outer) = self.edges(draw_distance, found);
        Some(FrameBands {
            inner,
            outer,
            near_gain: gain(self.near_exposure, self.near_tint),
            mid_gain: gain(self.mid_exposure, self.mid_tint),
            far_gain: gain(self.far_exposure, self.far_tint),
            water_gain: Vec3::new(
                gain(self.water_near_exposure, [1.0; 3]).x,
                gain(self.water_mid_exposure, [1.0; 3]).x,
                gain(self.water_far_exposure, [1.0; 3]).x,
            ),
            rays_gain: within(self.rays_exposure, RAYS_RANGE).exp2(),
            show: self.show,
        })
    }

    /// `AURORA_DEMO_BANDS=1|show|window|half`: a warmer, brighter Mid and a
    /// dim blue Far for that launch, in place of what is saved; `show`
    /// colours them too, `window` also opens their window; `half` gives
    /// Mid and Far half their light instead, untinted.
    pub fn demo(mode: &str) -> Option<Self> {
        if mode == "half" {
            return Some(DistanceBands {
                enabled: true,
                mid_exposure: -1.0,
                far_exposure: -1.0,
                ..DistanceBands::default()
            });
        }
        (!mode.is_empty() && mode != "0").then(|| DistanceBands {
            enabled: true,
            show: mode == "show",
            mid_exposure: 0.5,
            mid_tint: [1.0, 0.86, 0.68],
            far_exposure: -2.0,
            far_tint: [0.6, 0.72, 1.0],
            ..DistanceBands::default()
        })
    }
}

/// `AURORA_DEMO_BANDS`, empty when unset.
pub fn demo_mode() -> String {
    std::env::var("AURORA_DEMO_BANDS").map(|m| m.trim().to_owned()).unwrap_or_default()
}

/// The demo's bands (`DistanceBands::demo`) with `AURORA_DEMO_BANDS_RAYS=<stops>`
/// as the rays' own brightness, when it is set.
pub fn demo_bands() -> Option<DistanceBands> {
    let rays = std::env::var("AURORA_DEMO_BANDS_RAYS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok());
    DistanceBands::demo(&demo_mode()).map(|mut b| {
        if let Some(stops) = rays {
            b.rays_exposure = within(stops, RAYS_RANGE);
        }
        b
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn a_moved_edge_pushes_the_other_and_stops_at_its_bound() {
        let edges = |inner, outer, far_moved| {
            let mut b = DistanceBands {
                inner,
                outer,
                ..DistanceBands::default()
            };
            b.push_edges(far_moved);
            (b.inner, b.outer)
        };
        // far enough apart: nothing moves
        assert_eq!(edges(5.0, 50.0, true), (5.0, 50.0));
        assert_eq!(edges(5.0, 50.0, false), (5.0, 50.0));
        // Far lowered pushes Mid down, Mid raised pushes Far up
        assert_eq!(edges(20.0, 16.0, true), (10.0, 16.0));
        assert_eq!(edges(40.0, 50.0, false), (40.0, 64.0));
        // at the ends of the ranges both stay within them and apart
        for (inner, outer, far_moved) in [(50.0, *OUTER_RANGE.start(), true), (*INNER_RANGE.end(), 1.0, false)] {
            let (i, o) = edges(inner, outer, far_moved);
            assert!(INNER_RANGE.contains(&i) && OUTER_RANGE.contains(&o));
            assert!(o >= i * MIN_EDGE_SPACING - 1e-4);
        }
    }

    #[test]
    fn automatic_edges_follow_the_draw_distance() {
        let bands = DistanceBands::default();
        for (distance, inner, outer) in [(128.0, 3.62, 18.10), (256.0, 5.12, 25.60), (1024.0, 10.24, 102.40)] {
            let (i, o) = bands.edges(distance, None);
            assert!(close(i, inner) && close(o, outer), "{distance}: {i} {o}");
        }
        // the two blends never overlap
        for distance in [8.0, 64.0, 512.0, 4096.0] {
            let (i, o) = bands.edges(distance, None);
            assert!(o / i >= FrameBands::EDGE_BLEND_RATIO.powi(2), "{distance}: {i} {o}");
        }
    }

    #[test]
    fn a_hand_set_outer_edge_stays_past_the_inner_one() {
        let bands = DistanceBands {
            manual_edges: true,
            inner: 10.0,
            outer: 11.0,
            ..DistanceBands::default()
        };
        assert_eq!(bands.edges(256.0, None), (10.0, 16.0));
    }

    #[test]
    fn off_draws_nothing_and_neutral_bands_leave_the_light() {
        let mut bands = DistanceBands::default();
        assert!(bands.frame(256.0, None).is_none());
        bands.enabled = true;
        let frame = bands.frame(256.0, None).expect("on");
        assert_eq!(
            (frame.near_gain, frame.mid_gain, frame.far_gain, frame.water_gain),
            (Vec3::ONE, Vec3::ONE, Vec3::ONE, Vec3::ONE)
        );
    }

    #[test]
    fn near_has_its_own_brightness_and_tint() {
        let bands = DistanceBands {
            enabled: true,
            near_exposure: -1.0,
            near_tint: [1.0, 0.5, 1.0],
            ..DistanceBands::default()
        };
        let near = bands.frame(256.0, None).expect("on").near_gain;
        assert!(close(near.x, 0.5) && close(near.y, 0.107) && close(near.z, 0.5), "{near}");
    }

    #[test]
    fn the_water_has_its_own_brightness_by_band() {
        let bands = DistanceBands {
            enabled: true,
            water_near_exposure: -2.0,
            water_mid_exposure: -1.0,
            water_far_exposure: 1.0,
            ..DistanceBands::default()
        };
        let water = bands.frame(256.0, None).expect("on").water_gain;
        assert!(close(water.x, 0.25) && close(water.y, 0.5) && close(water.z, 2.0), "{water}");
    }

    #[test]
    fn brightness_is_in_stops_and_a_tint_is_srgb() {
        assert!(close(gain(-1.0, [1.0; 3]).x, 0.5));
        assert!(close(gain(1.0, [1.0; 3]).x, 2.0));
        assert!(close(gain(0.0, [0.5; 3]).x, 0.214));
    }

    #[test]
    fn a_broken_file_gives_finite_values() {
        let bands = DistanceBands {
            enabled: true,
            manual_edges: true,
            inner: f32::NAN,
            outer: f32::INFINITY,
            mid_exposure: f32::NAN,
            far_tint: [f32::NAN; 3],
            ..DistanceBands::default()
        };
        let frame = bands.frame(256.0, None).expect("on");
        assert!(frame.inner > 0.0 && frame.outer.is_finite());
        assert!(frame.near_gain.is_finite() && frame.mid_gain.is_finite() && frame.far_gain.is_finite());
    }

    #[test]
    fn the_colours_are_not_saved() {
        let shown = DistanceBands::demo("show").expect("demo");
        let text = serde_json::to_string(&shown).expect("written");
        let read: DistanceBands = serde_json::from_str(&text).expect("read");
        assert!(read.enabled && !read.show);
        assert!(DistanceBands::demo("0").is_none());
    }

    #[test]
    fn the_rays_have_their_own_brightness_within_two_stops() {
        let rays = |stops: f32| {
            DistanceBands {
                enabled: true,
                rays_exposure: stops,
                ..DistanceBands::default()
            }
            .frame(256.0, None)
            .expect("on")
            .rays_gain
        };
        assert!((rays(0.0) - 1.0).abs() < 1e-6);
        assert!((rays(-1.0) - 0.5).abs() < 1e-6);
        assert!((rays(9.0) - 4.0).abs() < 1e-6);
        assert!((rays(-9.0) - 0.25).abs() < 1e-6);
        assert!((rays(f32::NAN) - 1.0).abs() < 1e-6);
        // an older file without it reads 0 stops
        let read: DistanceBands = serde_json::from_str(r#"{"enabled":true}"#).expect("read");
        assert_eq!(read.rays_exposure, 0.0);
    }

    #[test]
    fn the_half_demo_halves_mid_and_far_untinted() {
        let frame = DistanceBands::demo("half").expect("demo").frame(256.0, None).expect("on");
        for g in [frame.mid_gain, frame.far_gain] {
            assert!((g - glam::Vec3::splat(0.5)).abs().max_element() < 1e-4, "{g}");
        }
        assert!((frame.near_gain - glam::Vec3::ONE).abs().max_element() < 1e-4);
    }

    #[test]
    fn the_scene_counts_only_in_its_own_way() {
        let mut bands = DistanceBands { from_scene: false, ..DistanceBands::default() };
        let found = Some((4.0, 30.0));
        assert_eq!(bands.edges(256.0, found), DistanceBands::rule_edges(256.0));
        bands.from_scene = true;
        assert_eq!(bands.edges(256.0, found), (4.0, 30.0));
        assert_eq!(bands.edges(256.0, None), DistanceBands::rule_edges(256.0));
        bands.manual_edges = true;
        assert_eq!(bands.edges(256.0, found), (2.5, 12.5));
        // a file without the choice takes the scene
        let read: DistanceBands = serde_json::from_str(r#"{"enabled":true}"#).expect("read");
        assert!(read.from_scene && read.points == 256);
    }
}
