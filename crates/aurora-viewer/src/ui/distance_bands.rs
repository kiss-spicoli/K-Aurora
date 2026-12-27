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

//! The Distance Bands window: KStorm's pane of that name, without its Subject,
//! which is not ported yet, and with a Near band of Aurora's own. Its own window and toolbar
//! command: the bands change the environment's light and
//! every glowing surface in view, not the photo lights. It only edits
//! `world::distance_bands`.

use egui::{RichText, Vec2};

use super::widgets::{self, Floater};
use crate::theme::Palette;
use crate::world::distance_bands::{DistanceBands, EXPOSURE_RANGE, INNER_RANGE, OUTER_RANGE, RAYS_RANGE, auto};

pub const WINDOW: &str = "distance_bands";

/// A tint as the color button's bytes, and back.
fn bytes(c: [f32; 3]) -> [u8; 4] {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [b(c[0]), b(c[1]), b(c[2]), 255]
}

fn floats(c: [u8; 4]) -> [f32; 3] {
    [f32::from(c[0]) / 255.0, f32::from(c[1]) / 255.0, f32::from(c[2]) / 255.0]
}

/// Draws the window; true when a setting changed.
pub fn show(
    ctx: &egui::Context,
    p: &Palette,
    bands: &mut DistanceBands,
    open: &mut bool,
    draw_distance: f32,
    found: Option<(f32, f32)>,
) -> bool {
    if !*open {
        return false;
    }
    let before = *bands;
    let screen = ctx.content_rect();
    let pos = egui::Pos2::new((screen.width() - 380.0 - 24.0).max(0.0), 90.0);
    let mut floater = Floater::new(WINDOW, aurora_i18n::tr!("distance-bands-title"), pos, Vec2::new(380.0, 600.0));
    floater.min_size = Vec2::new(340.0, 260.0);
    floater.show(ctx, p, open, |ui| {
        crate::ui::scroll_area::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| body(ui, p, bands, draw_distance, found));
    });
    *bands != before
}

fn body(ui: &mut egui::Ui, p: &Palette, bands: &mut DistanceBands, draw_distance: f32, found: Option<(f32, f32)>) {
    let slider = super::environment::slider;
    ui.label(RichText::new(aurora_i18n::tr!("distance-bands-about")).color(p.muted));
    ui.columns(2, |cols| {
        widgets::switch_labeled(&mut cols[0], p, &mut bands.enabled, aurora_i18n::tr!("distance-bands-on"))
            .on_hover_text(aurora_i18n::tr!("distance-bands-on-tip"));
        cols[1].add_enabled_ui(bands.enabled, |ui| {
            widgets::switch_labeled(ui, p, &mut bands.show, aurora_i18n::tr!("distance-bands-show"))
                .on_hover_text(aurora_i18n::tr!("distance-bands-show-help"));
        });
    });
    widgets::divider(ui, p);
    ui.add_enabled_ui(bands.enabled, |ui| {
        let (inner, outer) = bands.edges(draw_distance, found);
        let text = aurora_i18n::tr!("distance-bands-edges", inner = format!("{inner:.1}"), outer = format!("{outer:.1}"));
        ui.label(RichText::new(text).color(p.muted));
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
        for (title, exposure, tint, id) in [
            (
                aurora_i18n::tr!("distance-bands-near"),
                &mut bands.near_exposure,
                &mut bands.near_tint,
                "distance_band_near",
            ),
            (
                aurora_i18n::tr!("distance-bands-mid"),
                &mut bands.mid_exposure,
                &mut bands.mid_tint,
                "distance_band_mid",
            ),
            (
                aurora_i18n::tr!("distance-bands-far"),
                &mut bands.far_exposure,
                &mut bands.far_tint,
                "distance_band_far",
            ),
        ] {
            widgets::divider(ui, p);
            ui.horizontal(|ui| {
                ui.label(title);
                let mut c = bytes(*tint);
                if widgets::color_button(ui, p, id, &mut c, false)
                    .on_hover_text(aurora_i18n::tr!("distance-bands-tint-help"))
                    .changed()
                {
                    *tint = floats(c);
                }
            });
            slider(ui, p, aurora_i18n::tr!("distance-bands-brightness"), exposure, EXPOSURE_RANGE)
                .on_hover_text(aurora_i18n::tr!("distance-bands-brightness-help"));
        }
        widgets::divider(ui, p);
        ui.label(aurora_i18n::tr!("distance-bands-water"))
            .on_hover_text(aurora_i18n::tr!("distance-bands-water-help"));
        for (label, exposure) in [
            (aurora_i18n::tr!("distance-bands-water-near"), &mut bands.water_near_exposure),
            (aurora_i18n::tr!("distance-bands-water-mid"), &mut bands.water_mid_exposure),
            (aurora_i18n::tr!("distance-bands-water-far"), &mut bands.water_far_exposure),
        ] {
            slider(ui, p, label, exposure, EXPOSURE_RANGE).on_hover_text(aurora_i18n::tr!("distance-bands-water-help"));
        }
        // the sun's and the moon's rays (Aurora's own): their own brightness,
        // not Far's
        widgets::divider(ui, p);
        slider(ui, p, aurora_i18n::tr!("distance-bands-rays"), &mut bands.rays_exposure, RAYS_RANGE)
            .on_hover_text(aurora_i18n::tr!("distance-bands-rays-help"));
    });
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

    #[test]
    fn drawing_the_window_changes_nothing() {
        let ctx = egui::Context::default();
        let p = crate::theme::Theme::default().palette();
        let mut bands = DistanceBands {
            enabled: true,
            manual_edges: true,
            mid_tint: floats([255, 220, 180, 255]),
            ..DistanceBands::default()
        };
        let before = bands;
        let mut open = true;
        for _ in 0..3 {
            crate::ui::login::test_output(ctx.run_ui(Default::default(), |ui| {
                assert!(!show(ui.ctx(), &p, &mut bands, &mut open, 256.0, None));
            }));
        }
        assert_eq!(bands, before);
        (bands.manual_edges, bands.from_scene) = (false, true);
        let before = bands;
        for _ in 0..3 {
            crate::ui::login::test_output(ctx.run_ui(Default::default(), |ui| {
                assert!(!show(ui.ctx(), &p, &mut bands, &mut open, 256.0, Some((4.0, 30.0))));
            }));
        }
        assert_eq!(bands, before);
    }
}
