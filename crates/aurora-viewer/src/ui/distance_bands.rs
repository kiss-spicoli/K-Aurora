// Original copyright notices of the code this file ports or follows, from the
// KStorm viewer sources (indra/, built on AyaneStorm, itself built on
// Firestorm):
//   newview/skins/default/xui/en/floater_ks_lighting_distance_bands.xml
//     written by Kissmy Spicoli (KStorm); no copyright line
//     no licence in its header: originally the sources' LICENSE (LGPL 2.1)
// Translated to Rust and modified by the Aurora Viewer contributors from
// December 2026 on (dates in the Git history). LGPL 2.1 code is distributed
// here under GPL-3.0-or-later.
// See NOTICE.md.

//! The distance part at the top of "Personal lighting": KStorm's Distance
//! Bands, without its Subject, which is not ported yet, and with a Near band
//! of Aurora's own. "All" is the whole view; Foreground, Midground and
//! Background follow it until one of their values is changed. It edits
//! `world::distance_bands` and, for "All", the sky's ambient and sun colour
//! and the light balance (whose gains of a distance multiply those of "All").

use egui::{RichText, Vec2};
use glam::Vec3;

use super::widgets;
use crate::theme::Palette;
use crate::world::distance_bands::{DistanceBands, EXPOSURE_RANGE, INNER_RANGE, OUTER_RANGE, Own, auto};
use crate::world::eep::SkyFrame;

/// A tint as the color button's bytes, and back.
fn bytes(c: [f32; 3]) -> [u8; 4] {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [b(c[0]), b(c[1]), b(c[2]), 255]
}

fn floats(c: [u8; 4]) -> [f32; 3] {
    [f32::from(c[0]) / 255.0, f32::from(c[1]) / 255.0, f32::from(c[2]) / 255.0]
}

/// The room between "All" and the three distances, in points.
const ALL_GAP: f32 = 10.0;

/// The distance tabs, the edges' tuning (with a distance chosen only) and the
/// values that work by distance.
/// `tab`: 0 All, then Foreground, Midground, Background. `sky`: "All"'s
/// ambient and sun colour; `scale`: their swatches' (the sky's). `balance`:
/// "All"'s light balance, which a sky that is classic (`classic_sky`) leaves
/// without effect.
#[allow(clippy::too_many_arguments)]
pub fn section(
    ui: &mut egui::Ui,
    p: &Palette,
    bands: &mut DistanceBands,
    tab: &mut usize,
    sky: &mut SkyFrame,
    scale: f32,
    draw_distance: f32,
    found: Option<(f32, f32)>,
    // the Director is open: the colors are off then
    colours_off: bool,
    balance: &mut [f32; 3],
    classic_sky: bool,
) {
    let mut names = [
        aurora_i18n::tr!("distance-bands-all").to_string(),
        aurora_i18n::tr!("distance-bands-near").to_string(),
        aurora_i18n::tr!("distance-bands-mid").to_string(),
        aurora_i18n::tr!("distance-bands-far").to_string(),
    ];
    for (band, name) in names.iter_mut().skip(1).enumerate() {
        if bands.own[band] != Own::default() {
            name.push_str(" \u{2022}");
        }
    }
    tabs(ui, p, tab, &names);
    widgets::divider(ui, p);
    if *tab != 0 {
        tuning(ui, p, bands, draw_distance, found, colours_off);
        ui.add_space(4.0);
    }
    let light_balance = super::environment::light_balance;
    match tab.checked_sub(1) {
        None => light_balance(ui, p, balance, None, classic_sky),
        Some(band) => light_balance(ui, p, &mut bands.own[band].gains, Some(*balance), classic_sky),
    }
    widgets::divider(ui, p);
    match tab.checked_sub(1) {
        None => {
            colors(ui, p, &mut sky.ambient, &mut sky.sunlight, scale);
            let mut tint = bands.tint;
            values(ui, p, &mut bands.exposure, &mut tint, &mut bands.water);
            bands.tint = tint;
        }
        Some(band) => {
            let (mut ambient, mut sunlight) = (
                bands.own[band].ambient.map_or(sky.ambient, Vec3::from_array),
                bands.own[band].sunlight.map_or(sky.sunlight, Vec3::from_array),
            );
            let before = (ambient, sunlight);
            let (mut exposure, mut tint, mut water) = (bands.exposure_of(band), bands.tint_of(band), bands.water_of(band));
            let was = (exposure, tint, water);
            colors(ui, p, &mut ambient, &mut sunlight, scale);
            values(ui, p, &mut exposure, &mut tint, &mut water);
            // a value is the distance's own only once it is moved
            let own = &mut bands.own[band];
            if ambient != before.0 {
                own.ambient = Some(ambient.to_array());
            }
            if sunlight != before.1 {
                own.sunlight = Some(sunlight.to_array());
            }
            if exposure != was.0 {
                own.exposure = Some(exposure);
            }
            if tint != was.1 {
                own.tint = Some(tint);
            }
            if water != was.2 {
                own.water = Some(water);
            }
            if ui
                .add_enabled_ui(*own != Own::default(), |ui| {
                    widgets::flat_button(ui, p, aurora_i18n::tr!("distance-bands-follow"))
                })
                .inner
                .clicked()
            {
                *own = Own::default();
            }
        }
    }
}

/// "All" and, apart from it, the three distances: two tracks, one of them lit.
fn tabs(ui: &mut egui::Ui, p: &Palette, tab: &mut usize, names: &[String; 4]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // (past the end of a track: none of its segments is lit)
        let mut all = if *tab == 0 { 0 } else { usize::MAX };
        if widgets::segmented(ui, p, &mut all, &[(names[0].as_str(), false)]) {
            *tab = 0;
        }
        ui.add_space(ALL_GAP);
        let mut band = tab.checked_sub(1).unwrap_or(usize::MAX);
        let options: Vec<(&str, bool)> = names[1..].iter().map(|n| (n.as_str(), false)).collect();
        if widgets::segmented(ui, p, &mut band, &options) {
            *tab = band + 1;
        }
    })
    .response
    .on_hover_text(aurora_i18n::tr!("distance-bands-about"));
}

#[allow(clippy::too_many_arguments)]
fn tuning(ui: &mut egui::Ui, p: &Palette, bands: &mut DistanceBands, draw_distance: f32, found: Option<(f32, f32)>, colours_off: bool) {
    let (inner, outer) = bands.edges(draw_distance, found);
    let was_manual = bands.manual_edges;
    edges_way(ui, p, bands);
    if bands.manual_edges {
        // taken by hand from where the edges are now
        if !was_manual {
            (bands.inner, bands.outer) = (inner, outer);
        }
        // applied on Enter or on leaving the box: the "5" of a "50" being
        // typed would push the other edge
        let edge = super::environment::slider_on_commit;
        if edge(ui, p, aurora_i18n::tr!("distance-bands-inner"), &mut bands.inner, INNER_RANGE).changed() {
            bands.push_edges(false);
        }
        if edge(ui, p, aurora_i18n::tr!("distance-bands-outer"), &mut bands.outer, OUTER_RANGE).changed() {
            bands.push_edges(true);
        }
    }
    let (inner, outer) = bands.edges(draw_distance, found);
    let text = aurora_i18n::tr!("distance-bands-edges", inner = format!("{inner:.1}"), outer = format!("{outer:.1}"));
    ui.label(RichText::new(text).size(12.0).color(p.muted));
    ui.add_enabled_ui(!colours_off, |ui| {
        widgets::switch_labeled(ui, p, &mut bands.show, aurora_i18n::tr!("distance-bands-show"))
            .on_hover_text(aurora_i18n::tr!("distance-bands-show-help"))
            .on_disabled_hover_text(aurora_i18n::tr!("distance-bands-show-director"));
    });
}

fn colors(ui: &mut egui::Ui, p: &Palette, ambient: &mut Vec3, sunlight: &mut Vec3, scale: f32) {
    egui::Grid::new("personal_lighting_by_distance")
        .num_columns(4)
        .spacing(Vec2::new(8.0, 4.0))
        .show(ui, |ui| {
            super::environment::color(ui, p, aurora_i18n::tr!("common-ambient"), ambient, scale);
            super::environment::color(ui, p, aurora_i18n::tr!("distance-bands-sun-color"), sunlight, scale);
            ui.end_row();
        });
}

fn values(ui: &mut egui::Ui, p: &Palette, exposure: &mut f32, tint: &mut [f32; 3], water: &mut f32) {
    let slider = super::environment::slider;
    slider(ui, p, aurora_i18n::tr!("distance-bands-brightness"), exposure, EXPOSURE_RANGE)
        .on_hover_text(aurora_i18n::tr!("distance-bands-brightness-help"));
    ui.horizontal(|ui| {
        ui.label(RichText::new(aurora_i18n::tr!("distance-bands-tint")).size(12.0).color(p.ink));
        let mut c = bytes(*tint);
        if widgets::color_button(ui, p, "distance_tint", &mut c, false)
            .on_hover_text(aurora_i18n::tr!("distance-bands-tint-help"))
            .changed()
        {
            *tint = floats(c);
        }
    });
    slider(ui, p, aurora_i18n::tr!("distance-bands-water"), water, EXPOSURE_RANGE)
        .on_hover_text(aurora_i18n::tr!("distance-bands-water-help"));
}

/// Where the edges come from: the draw distance, the scene or the two sliders.
fn edges_way(ui: &mut egui::Ui, p: &Palette, bands: &mut DistanceBands) {
    let names = [
        aurora_i18n::tr!("distance-bands-from-draw"),
        aurora_i18n::tr!("distance-bands-from-scene"),
        aurora_i18n::tr!("distance-bands-from-hand"),
    ];
    let mut way = match (bands.manual_edges, bands.from_scene) {
        (true, _) => 2,
        (false, true) => 1,
        (false, false) => 0,
    };
    ui.label(aurora_i18n::tr!("distance-bands-from"))
        .on_hover_text(aurora_i18n::tr!("distance-bands-from-help"));
    let options: Vec<(&str, bool)> = names.iter().map(|n| (&**n, false)).collect();
    if widgets::segmented(ui, p, &mut way, &options) {
        bands.manual_edges = way == 2;
        if way != 2 {
            bands.from_scene = way == 1;
        }
    }
    if way != 1 {
        return;
    }
    let labels: Vec<String> = auto::POINTS.iter().map(u32::to_string).collect();
    let mut chosen = auto::POINTS.iter().position(|n| *n == auto::snap_points(bands.points)).unwrap_or(2);
    ui.label(aurora_i18n::tr!("distance-bands-points"))
        .on_hover_text(aurora_i18n::tr!("distance-bands-points-help"));
    let options: Vec<(&str, bool)> = labels.iter().map(|n| (n.as_str(), false)).collect();
    if widgets::segmented(ui, p, &mut chosen, &options) {
        bands.points = auto::POINTS[chosen];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::widgets::elide_tests::{Frames, painted};

    #[test]
    fn drawing_the_window_changes_nothing() {
        let ctx = egui::Context::default();
        let p = crate::theme::Theme::default().palette();
        let mut bands = DistanceBands {
            manual_edges: true,
            tint: floats([255, 220, 180, 255]),
            ..DistanceBands::default()
        };
        bands.own[1].exposure = Some(-1.0);
        bands.own[2].gains = [1.234, 0.0, 2.999];
        let mut balance = [2.001, 0.5, 1.0];
        let mut sky = SkyFrame::default();
        let (before, was) = (bands, sky);
        for mut tab in 0..4 {
            for _ in 0..3 {
                crate::ui::login::test_output(ctx.run_ui(Default::default(), |ui| {
                    section(ui, &p, &mut bands, &mut tab, &mut sky, 3.0, 256.0, None, false, &mut balance, false);
                }));
            }
        }
        assert_eq!(bands, before);
        assert_eq!(sky, was);
        assert_eq!(balance, [2.001, 0.5, 1.0]);
    }

    /// "Reset balance" sets back the gains of the tab shown, and no others.
    #[test]
    fn reset_balance_acts_on_the_tab_shown() {
        let p = crate::theme::Theme::default().palette();
        let (all, own) = ([2.0, 0.5, 1.5], [[0.5, 2.0, 0.0], [1.5, 1.5, 3.0], [0.0, 0.5, 0.5]]);
        for shown in 0..4 {
            let mut frames = Frames::new();
            let mut bands = DistanceBands::default();
            for (band, gains) in own.iter().enumerate() {
                bands.own[band].gains = *gains;
            }
            let (mut tab, mut sky, mut balance) = (shown, SkyFrame::default(), all);
            let mut draw = |ui: &mut egui::Ui| {
                section(ui, &p, &mut bands, &mut tab, &mut sky, 3.0, 256.0, None, false, &mut balance, false);
            };
            let texts = frames.run(Vec::new(), &mut draw);
            let button = painted(&texts, aurora_i18n::tr!("lighting-reset-balance")).rect;
            frames.click(button.center(), &mut draw);
            let mut wanted = (all, own);
            match shown.checked_sub(1) {
                None => wanted.0 = [1.0; 3],
                Some(band) => wanted.1[band] = [1.0; 3],
            }
            assert_eq!((balance, bands.own.map(|own| own.gains)), wanted, "tab {shown}");
        }
    }

    #[test]
    fn the_edges_and_their_colours_show_with_a_distance_only() {
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let p = crate::theme::Theme::default().palette();
        let mut bands = DistanceBands {
            show: true,
            ..DistanceBands::default()
        };
        let mut sky = SkyFrame::default();
        let mut balance = [1.0; 3];
        for mut tab in [1, 0, 2, 3] {
            let at = tab;
            let output = crate::ui::login::test_output(ctx.run_ui(Default::default(), |ui| {
                section(ui, &p, &mut bands, &mut tab, &mut sky, 3.0, 256.0, None, false, &mut balance, false);
            }));
            let mut drawn = Vec::new();
            output.shapes.iter().for_each(|s| texts(&s.shape, &mut drawn));
            for label in [aurora_i18n::tr!("distance-bands-from"), aurora_i18n::tr!("distance-bands-show")] {
                assert_eq!(drawn.iter().any(|t| t == label), at != 0, "tab {at}: {label}");
            }
            assert_eq!(tab, at);
            let selector = crate::ui::environment::EnvironmentUi::with_distance_tab(tab);
            assert_eq!(selector.distance_tint_drawn(&ctx, true), at != 0);
            // the switch keeps its state while it is out of sight
            assert!(bands.show);
        }
    }
}
