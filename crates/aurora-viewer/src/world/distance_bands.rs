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
//! as KStorm's KSBands* are, edited in "Personal lighting" (`ui::distance_bands`).
//! The renderer does the shading (`aurora_render::DistanceBands`).

pub mod auto;

use aurora_render::{BandLight, DistanceBands as FrameBands};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use super::eep::{SkyFrame, WaterFrame};
use super::env::Environment;

/// The most a distance's received indirect light is raised over All's.
const MAX_AMBIENT_GAIN: f32 = 8.0;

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

/// The distances, nearest first: indexes of `DistanceBands::own`.
pub const NEAR: usize = 0;
pub const MID: usize = 1;
pub const FAR: usize = 2;

/// What one distance has of its own; None follows "All".
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Own {
    /// Sky colours, in the sky's own units.
    pub ambient: Option<[f32; 3]>,
    pub sunlight: Option<[f32; 3]>,
    /// Stops: -1 is half as bright.
    pub exposure: Option<f32>,
    /// sRGB, white leaves the colour alone.
    pub tint: Option<[f32; 3]>,
    /// The water's own brightness in stops.
    pub water: Option<f32>,
}

/// The distances' settings. Kept outside the sky, so they work in the shared
/// environment too. Ambient and sun colour of "All" are the sky's.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DistanceBands {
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
    /// Brightness of every distance that has none of its own, stops.
    pub exposure: f32,
    pub tint: [f32; 3],
    /// The water's own brightness in stops, over the distances: the whole
    /// water, what shows through it included.
    pub water: f32,
    /// Near, Mid, Far (`NEAR`, `MID`, `FAR`).
    pub own: [Own; 3],
    /// The sun's and the moon's rays' own brightness in stops, while the
    /// distances are drawn: they no longer fade with Far (Aurora's own).
    pub rays_exposure: f32,
    /// How strongly the distances act on avatars and what they wear, 0 to 1
    /// ("On avatars", Aurora's own). At 0 avatars keep their light at every
    /// distance.
    pub avatars: f32,
}

impl Default for DistanceBands {
    fn default() -> Self {
        DistanceBands {
            show: false,
            manual_edges: false,
            from_scene: true,
            points: 256,
            inner: 2.5,
            outer: 12.5,
            exposure: 0.0,
            tint: [1.0; 3],
            water: 0.0,
            own: [Own::default(); 3],
            rays_exposure: 0.0,
            avatars: 1.0,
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
    /// Anything differs from the picture without distances. False: the frame
    /// is drawn exactly as without them.
    pub fn active(&self) -> bool {
        let plain = DistanceBands::default();
        self.show
            || self.exposure != 0.0
            || self.tint != plain.tint
            || self.water != 0.0
            || self.rays_exposure != 0.0
            || self.own != plain.own
    }

    /// Back to the picture without distances, their colours ("Show the
    /// distances") off; where the edges come from stays.
    pub fn reset_values(&mut self) {
        let plain = DistanceBands::default();
        self.show = false;
        (self.exposure, self.tint, self.water, self.own, self.rays_exposure, self.avatars) = (
            plain.exposure,
            plain.tint,
            plain.water,
            plain.own,
            plain.rays_exposure,
            plain.avatars,
        );
    }

    /// A distance's brightness, its own or All's.
    pub fn exposure_of(&self, band: usize) -> f32 {
        self.own[band].exposure.unwrap_or(self.exposure)
    }

    pub fn tint_of(&self, band: usize) -> [f32; 3] {
        self.own[band].tint.unwrap_or(self.tint)
    }

    pub fn water_of(&self, band: usize) -> f32 {
        self.own[band].water.unwrap_or(self.water)
    }

    /// `avatars` within 0 to 1; a broken value of the saved file is all of it.
    pub fn avatars_strength(&self) -> f32 {
        if self.avatars.is_finite() {
            self.avatars.clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// The scene is to be read for the edges.
    pub fn reads_scene(&self) -> bool {
        self.active() && self.from_scene && !self.manual_edges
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

    /// The settings as a frame takes them: "Show the distances" counts only
    /// while its colours are drawn (`colours_drawn`). Left on with "Personal
    /// lighting" closed, minimized or on "All", it keeps nothing of the
    /// distances in the frame; the switch itself stays as it was set.
    pub fn as_drawn(mut self, colours_drawn: bool) -> Self {
        self.show &= colours_drawn;
        self
    }

    /// `frame`, but nothing while @setenv holds the environment (`held`):
    /// "Personal lighting", which sets the distances, is closed then. The
    /// values stay for when it is lifted.
    pub fn drawn(&self, held: bool, draw_distance: f32, found: Option<(f32, f32)>) -> Option<FrameBands> {
        if held {
            return None;
        }
        self.frame(draw_distance, found)
    }

    /// What of these settings the picture of a flat avatar holds, so that a
    /// change of it takes the pictures anew: None while the distances neither
    /// dim nor light anything, in a picture or on its card. Brightness and
    /// tint are the card's to apply at every frame: of them only counts that
    /// there are some, for the picture then keeps the local lights' share
    /// (`ImpostorCapture::shares`). `held` as in [`Self::drawn`].
    pub fn in_pictures(mut self, held: bool) -> Option<Self> {
        let plain = Self::default();
        // (neither a picture nor what its card keeps of the lamps)
        self.show = false;
        self.water = 0.0;
        self.rays_exposure = 0.0;
        for own in &mut self.own {
            own.water = None;
        }
        if held || !self.active() {
            return None;
        }
        // (where the edges lie and "On avatars" are in a picture only through
        // its ambient and sun colour)
        if self.own.iter().all(|own| own.ambient.is_none() && own.sunlight.is_none()) {
            return Some(plain);
        }
        self.exposure = 0.0;
        self.tint = plain.tint;
        for own in &mut self.own {
            own.exposure = None;
            own.tint = None;
        }
        Some(self)
    }

    /// What the frame draws: None while nothing differs by distance.
    pub fn frame(&self, draw_distance: f32, found: Option<(f32, f32)>) -> Option<FrameBands> {
        if !self.active() {
            return None;
        }
        let (inner, outer) = self.edges(draw_distance, found);
        let band = |b| gain(self.exposure_of(b), self.tint_of(b));
        let water = |b| gain(self.water_of(b), [1.0; 3]).x;
        Some(FrameBands {
            inner,
            outer,
            near_gain: band(NEAR),
            mid_gain: band(MID),
            far_gain: band(FAR),
            water_gain: Vec3::new(water(NEAR), water(MID), water(FAR)),
            rays_gain: within(self.rays_exposure, RAYS_RANGE).exp2(),
            avatars: self.avatars_strength(),
            show: self.show,
            light: None,
        })
    }

    /// Ambient and sun colour by distance, under `sky`: what each distance's
    /// sky would give, over what `sky` gives. None while every distance
    /// follows All, which keeps the frame's light untouched.
    pub fn light(&self, sky: &SkyFrame, colored: bool) -> Option<BandLight> {
        if self.own.iter().all(|o| o.ambient.is_none() && o.sunlight.is_none()) {
            return None;
        }
        let build = |s: &SkyFrame| Environment::from_eep(s, &WaterFrame::default(), Vec2::ZERO, 256.0).with_colored_ambient(s, colored);
        // the indirect light's own colour, linear (common.wgsl `amblit`)
        let received = |s: &SkyFrame| {
            let tmp = (s.ambient + (Vec3::ONE - s.ambient) * s.cloud_shadow * 0.5).max(Vec3::ZERO);
            let amblit = if colored { tmp * 0.7 } else { tmp.powf(0.9) * 0.57 };
            let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            let linear = Vec3::new(linear(amblit.x), linear(amblit.y), linear(amblit.z));
            // (without colored sky ambient a tone-mapped sky's is gray: a
            // distance's too; a classic sky keeps its colour, common.wgsl
            // `colored_sky_ambient`)
            if colored || !crate::world::env::tone_mapped(s.probe_ambiance) {
                linear
            } else {
                Vec3::splat(linear.dot(Vec3::new(0.2126, 0.7152, 0.0722)))
            }
        };
        // exactly 1 where nothing differs
        let over = |band: Vec3, all: Vec3, most: f32| {
            let one = |b: f32, a: f32| {
                if b == a {
                    1.0
                } else if a > 1e-5 {
                    (b / a).clamp(0.0, most)
                } else {
                    most
                }
            };
            Vec3::new(one(band.x, all.x), one(band.y, all.y), one(band.z, all.z))
        };
        let all = build(sky);
        let mut light = BandLight {
            sun_gain: [Vec3::ONE; 3],
            ambient_gain: [Vec3::ONE; 3],
            ambient_more: [Vec3::ZERO; 3],
            sun_more: [Vec3::ZERO; 3],
        };
        for (band, own) in self.own.iter().enumerate() {
            let mut s = *sky;
            let colour = |c: [f32; 3]| Vec3::from_array(c).max(Vec3::ZERO);
            if let Some(c) = own.ambient {
                s.ambient = colour(c);
            }
            if let Some(c) = own.sunlight {
                s.sunlight = colour(c);
            }
            let env = build(&s);
            light.sun_gain[band] = over(env.sun_color, all.sun_color, MAX_AMBIENT_GAIN);
            light.ambient_gain[band] = over(received(&s), received(sky), MAX_AMBIENT_GAIN);
            light.ambient_more[band] = env.sky.ambient - all.sky.ambient;
            light.sun_more[band] = env.sky.object_sunlight - all.sky.object_sunlight;
        }
        Some(light)
    }

    /// `AURORA_DEMO_BANDS=1|show|window|half`: a warmer, brighter Mid and a
    /// dim blue Far for that launch, in place of what is saved; `show`
    /// colours them too, `window` also opens their window; `half` gives
    /// Mid and Far half their light instead, untinted.
    pub fn demo(mode: &str) -> Option<Self> {
        if mode == "half" {
            let mut half = DistanceBands::default();
            (half.own[MID].exposure, half.own[FAR].exposure) = (Some(-1.0), Some(-1.0));
            return Some(half);
        }
        (!mode.is_empty() && mode != "0").then(|| {
            let mut demo = DistanceBands {
                show: mode == "show",
                ..DistanceBands::default()
            };
            (demo.own[MID].exposure, demo.own[MID].tint) = (Some(0.5), Some([1.0, 0.86, 0.68]));
            (demo.own[FAR].exposure, demo.own[FAR].tint) = (Some(-2.0), Some([0.6, 0.72, 1.0]));
            demo
        })
    }
}

/// `AURORA_DEMO_BANDS` in an `AURORA_DEMO` launch, else empty.
pub fn demo_mode() -> String {
    if std::env::var_os("AURORA_DEMO").is_none() {
        return String::new();
    }
    std::env::var("AURORA_DEMO_BANDS").map(|m| m.trim().to_owned()).unwrap_or_default()
}

/// The distance tab "Personal lighting" starts on: `AURORA_DEMO_BANDS_TAB=0..3`
/// (All, Foreground, Midground, Background); unset, Foreground with
/// `AURORA_DEMO_BANDS=show`, whose colours "All" would not draw, else All.
pub fn demo_tab() -> usize {
    if std::env::var_os("AURORA_DEMO").is_none() {
        return 0;
    }
    std::env::var("AURORA_DEMO_BANDS_TAB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|tab| *tab <= 3)
        .unwrap_or_else(|| usize::from(demo_mode() == "show"))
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
    fn a_distance_with_the_skys_own_colours_has_gains_of_one() {
        let sky = SkyFrame::with_sun(Vec3::new(0.3, 0.2, 0.9).normalize());
        let mut bands = DistanceBands::default();
        assert_eq!(bands.light(&sky, false), None);
        bands.own[MID].ambient = Some(sky.ambient.to_array());
        let light = bands.light(&sky, false).unwrap();
        assert_eq!(light.ambient_gain, [Vec3::ONE; 3]);
        assert_eq!(light.sun_gain, [Vec3::ONE; 3]);
        assert_eq!((light.ambient_more, light.sun_more), ([Vec3::ZERO; 3], [Vec3::ZERO; 3]));
        bands.own[MID].ambient = Some((sky.ambient + Vec3::splat(0.3)).to_array());
        let light = bands.light(&sky, false).unwrap();
        assert!(light.ambient_gain[MID].x > 1.0, "{:?}", light.ambient_gain);
        assert_eq!(light.ambient_gain[NEAR], Vec3::ONE);
        assert_eq!(light.ambient_gain[FAR], Vec3::ONE);
    }

    #[test]
    fn a_distances_ambient_is_gray_where_the_skys_is() {
        let mut sky = SkyFrame::with_sun(Vec3::new(0.3, 0.2, 0.9).normalize());
        sky.probe_ambiance = 1.0;
        let mut bands = DistanceBands::default();
        bands.own[MID].ambient = Some((sky.ambient + Vec3::new(0.6, 0.0, 0.0)).to_array());
        let classic = SkyFrame {
            probe_ambiance: 0.0,
            ..sky
        };
        let kept = bands.light(&classic, false).unwrap().ambient_gain[MID];
        assert!(kept.x > kept.y, "{kept}");
        let gray = bands.light(&sky, false).unwrap().ambient_gain[MID];
        assert!(gray.x == gray.y && gray.y == gray.z && gray.x > 1.0, "{gray}");
        let colored = bands.light(&sky, true).unwrap().ambient_gain[MID];
        assert!(colored.x > colored.y, "{colored}");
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
    fn nothing_by_distance_draws_nothing_wherever_the_edges_come_from() {
        let mut bands = DistanceBands::default();
        assert!(!bands.active() && bands.frame(256.0, None).is_none());
        bands.manual_edges = true;
        bands.inner = 7.0;
        assert!(bands.frame(256.0, None).is_none() && !bands.reads_scene());
        bands.own[FAR].ambient = Some([1.0, 0.0, 0.0]);
        let frame = bands.frame(256.0, None).expect("a distance differs");
        assert_eq!(
            (frame.near_gain, frame.mid_gain, frame.far_gain, frame.water_gain),
            (Vec3::ONE, Vec3::ONE, Vec3::ONE, Vec3::ONE)
        );
        bands.reset_values();
        assert!(!bands.active() && bands.manual_edges && bands.inner == 7.0);
    }

    // The colours are not drawn with the window closed, minimized or on
    // "All": the switch left on must not keep the shaders' distance code in.
    #[test]
    fn show_the_distances_counts_only_while_its_colours_are_drawn() {
        let mut bands = DistanceBands {
            show: true,
            ..Default::default()
        };
        let hidden = bands.as_drawn(false);
        assert!(!hidden.active() && !hidden.reads_scene() && hidden.frame(256.0, None).is_none());
        let drawn = bands.as_drawn(true);
        assert!(drawn.reads_scene() && drawn.frame(256.0, None).is_some_and(|f| f.show));
        // a distance's own value keeps them in use, with the colours off
        bands.own[FAR].exposure = Some(-1.0);
        assert!(bands.as_drawn(false).frame(256.0, None).is_some_and(|f| !f.show));
        assert!(bands.show, "the switch stays as it was set");
    }

    #[test]
    fn only_what_a_flat_avatars_picture_holds_takes_it_anew() {
        let holds = |change: &dyn Fn(&mut DistanceBands)| {
            let mut bands = DistanceBands::default();
            change(&mut bands);
            bands.in_pictures(false)
        };
        // nothing by distance, or only what no picture and no kept share of it
        // has a part in
        assert_eq!(holds(&|_| {}), None);
        assert_eq!(holds(&|b| b.show = true), None);
        assert_eq!(holds(&|b| b.water = 1.0), None);
        assert_eq!(holds(&|b| b.rays_exposure = 1.0), None);
        assert_eq!(holds(&|b| b.avatars = 0.5), None);
        // brightness and tint: in use, whatever their strength, edges and "On
        // avatars"
        let dimmed = holds(&|b| b.exposure = -2.0);
        assert!(dimmed.is_some());
        assert_eq!(holds(&|b| b.exposure = -3.0), dimmed);
        assert_eq!(holds(&|b| b.own[FAR].tint = Some([1.0, 0.5, 1.0])), dimmed);
        assert_eq!(
            holds(&|b| {
                b.exposure = -2.0;
                b.inner = 30.0;
                b.avatars = 0.5;
            }),
            dimmed
        );
        // a distance's own ambient is in the picture, with where the distances
        // lie and "On avatars"
        let lit = |b: &mut DistanceBands| b.own[FAR].ambient = Some([0.5; 3]);
        assert_ne!(holds(&lit), dimmed);
        assert_ne!(
            holds(&|b| {
                lit(b);
                b.avatars = 0.5;
            }),
            holds(&lit)
        );
        assert_ne!(
            holds(&|b| {
                lit(b);
                b.own[MID].sunlight = Some([0.5; 3]);
            }),
            holds(&lit)
        );
        // held by @setenv: none of it
        let held = DistanceBands {
            exposure: -2.0,
            ..DistanceBands::default()
        };
        assert_eq!(held.in_pictures(true), None);
    }

    #[test]
    fn while_the_environment_is_held_no_distance_is_drawn() {
        let mut bands = DistanceBands {
            exposure: -1.0,
            ..DistanceBands::default()
        };
        bands.own[FAR].tint = Some([1.0, 0.5, 1.0]);
        let kept = bands;
        assert!(bands.drawn(false, 256.0, None).is_some());
        assert!(bands.drawn(true, 256.0, None).is_none());
        assert_eq!(bands, kept, "the values stay");
    }

    #[test]
    fn a_distance_follows_all_until_it_has_its_own() {
        let mut bands = DistanceBands {
            exposure: -1.0,
            water: 1.0,
            ..DistanceBands::default()
        };
        bands.own[NEAR].tint = Some([1.0, 0.5, 1.0]);
        bands.own[MID].exposure = Some(0.0);
        bands.own[FAR].water = Some(-2.0);
        let frame = bands.frame(256.0, None).expect("on");
        let near = frame.near_gain;
        assert!(close(near.x, 0.5) && close(near.y, 0.107), "{near}");
        assert!(close(frame.mid_gain.x, 1.0) && close(frame.far_gain.x, 0.5));
        let water = frame.water_gain;
        assert!(close(water.x, 2.0) && close(water.y, 2.0) && close(water.z, 0.25), "{water}");
    }

    #[test]
    fn brightness_is_in_stops_and_a_tint_is_srgb() {
        assert!(close(gain(-1.0, [1.0; 3]).x, 0.5));
        assert!(close(gain(1.0, [1.0; 3]).x, 2.0));
        assert!(close(gain(0.0, [0.5; 3]).x, 0.214));
    }

    #[test]
    fn what_is_written_reads_back_as_it_is() {
        let mut bands = DistanceBands {
            manual_edges: true,
            inner: 7.0,
            rays_exposure: -0.5,
            ..DistanceBands::default()
        };
        bands.own[FAR] = Own {
            exposure: Some(-2.0),
            tint: Some([0.5, 0.6, 1.0]),
            water: Some(-1.0),
            ..Own::default()
        };
        let again: DistanceBands = serde_json::from_str(&serde_json::to_string(&bands).unwrap()).unwrap();
        assert_eq!(again, bands);
    }

    #[test]
    fn a_broken_file_gives_finite_values() {
        let mut bands = DistanceBands {
            manual_edges: true,
            inner: f32::NAN,
            outer: f32::INFINITY,
            exposure: f32::NAN,
            ..DistanceBands::default()
        };
        bands.own[FAR].tint = Some([f32::NAN; 3]);
        let frame = bands.frame(256.0, None).expect("on");
        assert!(frame.inner > 0.0 && frame.outer.is_finite());
        assert!(frame.near_gain.is_finite() && frame.mid_gain.is_finite() && frame.far_gain.is_finite());
    }

    #[test]
    fn on_avatars_is_all_of_it_until_it_is_set() {
        let mut bands = DistanceBands {
            exposure: -1.0,
            ..DistanceBands::default()
        };
        let strength = |b: &DistanceBands| b.frame(256.0, None).expect("on").avatars;
        assert_eq!(strength(&bands), 1.0);
        bands.avatars = 0.25;
        assert_eq!(strength(&bands), 0.25);
        for (broken, read) in [(f32::NAN, 1.0), (f32::INFINITY, 1.0), (-1.0, 0.0), (7.0, 1.0)] {
            bands.avatars = broken;
            assert_eq!(strength(&bands), read, "{broken}");
        }
        // an older file without it reads all of it
        let older: DistanceBands = serde_json::from_str(r#"{"exposure":-1.0}"#).expect("read");
        assert_eq!(older.avatars, 1.0);
        bands.avatars = 0.0;
        bands.reset_values();
        assert_eq!(bands.avatars, 1.0);
        // alone it draws nothing: there is no distance to take less of
        bands.avatars = 0.0;
        assert!(!bands.active() && bands.frame(256.0, None).is_none());
    }

    #[test]
    fn the_colours_are_not_saved() {
        let shown = DistanceBands::demo("show").expect("demo");
        let text = serde_json::to_string(&shown).expect("written");
        let read: DistanceBands = serde_json::from_str(&text).expect("read");
        assert!(read.active() && !read.show);
        assert!(DistanceBands::demo("0").is_none());
    }

    #[test]
    fn the_rays_have_their_own_brightness_within_two_stops() {
        let rays = |stops: f32| {
            let mut bands = DistanceBands {
                rays_exposure: stops,
                ..DistanceBands::default()
            };
            bands.own[MID].exposure = Some(0.0);
            bands.frame(256.0, None).expect("on").rays_gain
        };
        assert!((rays(0.0) - 1.0).abs() < 1e-6);
        assert!((rays(-1.0) - 0.5).abs() < 1e-6);
        assert!((rays(9.0) - 4.0).abs() < 1e-6);
        assert!((rays(-9.0) - 0.25).abs() < 1e-6);
        assert!((rays(f32::NAN) - 1.0).abs() < 1e-6);
        // an older file without it reads 0 stops
        let read: DistanceBands = serde_json::from_str(r#"{"exposure":-1.0}"#).expect("read");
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
        let mut bands = DistanceBands {
            from_scene: false,
            ..DistanceBands::default()
        };
        let found = Some((4.0, 30.0));
        assert_eq!(bands.edges(256.0, found), DistanceBands::rule_edges(256.0));
        bands.from_scene = true;
        assert_eq!(bands.edges(256.0, found), (4.0, 30.0));
        assert_eq!(bands.edges(256.0, None), DistanceBands::rule_edges(256.0));
        bands.manual_edges = true;
        assert_eq!(bands.edges(256.0, found), (2.5, 12.5));
        // a file without the choice takes the scene
        let read: DistanceBands = serde_json::from_str(r#"{}"#).expect("read");
        assert!(read.from_scene && read.points == 256);
    }
}
