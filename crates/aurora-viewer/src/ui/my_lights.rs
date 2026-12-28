// Original copyright notices of the code this file ports or follows, from the
// AyaneStorm and KStorm viewer sources (indra/, both built on Firestorm):
//   newview/asfloatermylights.cpp, newview/asfloatermylights.h,
//   newview/skins/default/xui/en/floater_as_my_lights.xml
//     no copyright line in its header: written by chanayane (AyaneStorm),
//     extended by Kissmy Spicoli (KStorm)
//     no licence in its header: originally the sources' LICENSE (LGPL 2.1)
// Translated to Rust and modified by the Aurora Viewer contributors from
// December 2026 on (dates in the Git history). LGPL 2.1 code is distributed
// here under GPL-3.0-or-later.
// See NOTICE.md.

//! The My Lights window: KStorm's ASFloaterMyLights (floater_as_my_lights.xml)
//! in the Aurora style, its sections in the same order: the switches of the
//! whole set, the list, the selected light, where it is, and its spot. It
//! only edits `world::my_lights`; the lights' logic stays there, and every
//! change is saved by its store. Left out until their own parts land:
//! presets, the projector texture, the backend choice (Aurora has one path),
//! and KStorm's dark, eye, background, freeze and poser controls.

use super::widgets::{self, ActionKind, Floater};
use crate::scene::spot_images::IMAGES;
use crate::theme::Palette;
use crate::world::World;
use crate::world::inventory::actions;
use crate::world::my_lights::{self, MAX_FIXED_OFFSET, MAX_INTENSITY, MIN_INTENSITY, MyLight, Placement, SpotImageNow, Whereabouts};
use egui::{RichText, Vec2};
use glam::Vec3;
use uuid::Uuid;

mod world;
pub use world::{LightTool, View, apply_switch};

pub const WINDOW: &str = "my_lights";

/// The joints a spot aims at, as KStorm's aim list (ks_light_aim_joint),
/// with their label keys.
const AIM_JOINTS: [(&str, &str); 13] = [
    ("mHead", "my-lights-joint-head"),
    ("mNeck", "my-lights-joint-neck"),
    ("mChest", "my-lights-joint-chest"),
    ("mTorso", "my-lights-joint-torso"),
    ("mPelvis", "my-lights-joint-pelvis"),
    ("mShoulderLeft", "my-lights-joint-shoulder-left"),
    ("mShoulderRight", "my-lights-joint-shoulder-right"),
    ("mWristLeft", "my-lights-joint-hand-left"),
    ("mWristRight", "my-lights-joint-hand-right"),
    ("mKneeLeft", "my-lights-joint-knee-left"),
    ("mKneeRight", "my-lights-joint-knee-right"),
    ("mFootLeft", "my-lights-joint-foot-left"),
    ("mFootRight", "my-lights-joint-foot-right"),
];

/// A follow light's presets (ASFloaterMyLights::onPresetHead, onPresetChest,
/// onPresetBack): joint, distance, height, azimuth. Their joints and
/// azimuths are KStorm's; the distance and height (1.5 m out, 1 m up) are
/// Aurora's, for a key light rather than KStorm's close fill.
const PRESETS: [(&str, &str, f32, f32, f32); 3] = [
    ("my-lights-preset-head", "mHead", 1.5, 1.0, 0.0),
    ("my-lights-preset-chest", "mChest", 1.5, 1.0, 0.0),
    ("my-lights-preset-back", "mChest", 1.5, 1.0, 180.0),
];

/// Which lights the list shows.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Shown {
    /// The lights that can shine here: the follow ones and the fixed ones
    /// of a loaded region.
    #[default]
    Here,
    All,
}

/// What a delete asks to confirm.
#[derive(Clone, PartialEq)]
enum Confirm {
    Delete(Uuid),
    ClearHere,
    ClearAway,
}

/// Where the camera is, for the Fixed placement's buttons (render space).
pub struct CameraSpot {
    pub eye: Vec3,
    pub focus: Option<Vec3>,
}

/// What a spot projected: its `texture` and `texture_item`.
type Chosen = (Option<Uuid>, Option<Uuid>);

#[derive(Default)]
pub struct MyLightsUi {
    selected: Option<Uuid>,
    shown: Shown,
    confirm: Option<Confirm>,
    /// The light the handles edit in the world (`world.rs`).
    editing: Option<Uuid>,
    tool: LightTool,
    gizmo: crate::ik_edit::gizmo::Gizmo,
    drag_start: Option<world::DragStart>,
    stretch: Option<world::StretchDrag>,
    /// The projector image's picker, and the light it chooses for.
    picker: super::texture_picker::TexturePicker,
    picking_for: Option<(Uuid, Chosen)>,
    /// What the reflections hold of the lights (`App::my_lights_update`).
    pub reflected: my_lights::Reflected,
    /// A Follow / Fixed switch asked for, which the app carries out with
    /// where the light is now (`apply_switch`).
    switch: Option<world::Switch>,
    /// The main region last seen: after a teleport the list shows the
    /// lights here again (ASFloaterMyLights' filter after a teleport).
    region: Option<u64>,
    /// A light to bring the camera to (`take_look_at`).
    look_at: Option<Uuid>,
    /// Light Preferences was pressed (`take_light_preferences`).
    light_preferences: bool,
    /// Preferences › Graphics › Light's "Maximum nearby lights".
    max_nearby: usize,
    /// Images the window shows, for the app to fetch.
    pub wanted_images: std::collections::HashSet<Uuid>,
    /// Over the full-frame photo view: the window and its picker above the
    /// overlay's controls, as the poser (`ik_edit::Editor::over_viewfinder`),
    /// and no button to Preferences, which that view does not draw.
    pub over_viewfinder: bool,
    /// The last egui pass that drew something Escape ends here: the handles
    /// or a question (`holds_escape`).
    escape_pass: Option<u64>,
    /// The egui pass of an Escape that something else of the photo mode took
    /// (`escape_taken`).
    escape_elsewhere: Option<u64>,
    /// The pass it was pressed in without this window's interface hearing
    /// it: in a window popped out of the viewer (`escape_unheard`).
    escape_outside: Option<u64>,
}

/// Where a light is, for the list: here, away in a region not loaded, or
/// in a region loaded under another name or grid.
fn away_region(world: &World, light: &MyLight) -> Option<String> {
    match &light.placement {
        Placement::Fixed { region_name, .. } if world.my_light_whereabouts(light) == Whereabouts::Away => {
            Some(world.my_light_region(region_name))
        }
        _ => None,
    }
}

/// Deletes the lights that are `gone`, here or away, and none whose place is
/// not known yet.
fn clear(world: &mut World, gone: Whereabouts) {
    let lights = &world.my_lights.lights.lights;
    let kept: std::collections::HashSet<Uuid> = lights
        .iter()
        .filter(|l| world.my_light_whereabouts(l) != gone)
        .map(|l| l.id)
        .collect();
    world.my_lights.lights.lights.retain(|l| kept.contains(&l.id));
}

/// A list row's label: what the light is, then its name ("Worn Spot: Key").
pub fn row_label(light: &MyLight) -> String {
    let worn = matches!(light.placement, Placement::Follow { .. });
    let name = light.name.clone();
    match (worn, light.spot.is_some()) {
        (true, false) => aurora_i18n::tr!("my-lights-row-worn-omni", name = name),
        (true, true) => aurora_i18n::tr!("my-lights-row-worn-spot", name = name),
        (false, false) => aurora_i18n::tr!("my-lights-row-fixed-omni", name = name),
        (false, true) => aurora_i18n::tr!("my-lights-row-fixed-spot", name = name),
    }
    .to_owned()
}

/// Which rows of the list (in its order: away, lit) are beyond the lights
/// the frame draws, `cap`: those after the first `cap` lit lights here,
/// lit or not. The frame keeps My Lights in that order
/// (`scene::lights::select_with_mine`). Lights away are not counted.
pub fn beyond_cap(rows: &[(bool, bool)], cap: usize) -> Vec<bool> {
    let mut lit_before = 0;
    rows.iter()
        .map(|&(away, lit)| {
            if away {
                return false;
            }
            let beyond = lit_before >= cap;
            if lit {
                lit_before += 1;
            }
            beyond
        })
        .collect()
}

/// A light's place in the list: worn (following a joint) first, as they
/// come first in the frame too, then the fixed lights here, then those of
/// other regions; within each, the order they were added.
pub fn list_rank(placement: &Placement, away: bool) -> u8 {
    match placement {
        Placement::Follow { .. } => 0,
        Placement::Fixed { .. } if !away => 1,
        Placement::Fixed { .. } => 2,
    }
}

/// How many of the list's `len` rows the left column takes: the larger
/// half, so the columns read top to bottom, left then right.
pub fn list_split(len: usize) -> usize {
    len.div_ceil(2)
}

/// The next light to select once `index` is deleted: the one after it, or
/// the one before when it was the last (KStorm selected the first, which
/// moved the selection far from where the user was working).
pub fn after_delete(len_before: usize, index: usize) -> Option<usize> {
    if len_before <= 1 {
        None
    } else if index + 1 < len_before {
        Some(index)
    } else {
        Some(index - 1)
    }
}

/// The share of the intensity slider's travel the negative intensities
/// (`MIN_INTENSITY`..0) take, evenly: the fifth at its left.
const NEGATIVE_TRAVEL: f32 = 0.2;

/// The intensity slider's travel (0..1) for an intensity and back: the
/// negative intensities take the first fifth, evenly; from 0 on it is
/// quadratic, so a prim light's range (0..1) takes the first half of the
/// rest and the brighter one (1..`MAX_INTENSITY`) the second.
pub fn intensity_travel(intensity: f32) -> f32 {
    let intensity = intensity.clamp(MIN_INTENSITY, MAX_INTENSITY);
    if intensity < 0.0 {
        NEGATIVE_TRAVEL * (1.0 + intensity / -MIN_INTENSITY)
    } else {
        NEGATIVE_TRAVEL + (1.0 - NEGATIVE_TRAVEL) * (intensity / MAX_INTENSITY).sqrt()
    }
}

pub fn intensity_at(travel: f32) -> f32 {
    let travel = travel.clamp(0.0, 1.0);
    if travel < NEGATIVE_TRAVEL {
        -MIN_INTENSITY * (travel / NEGATIVE_TRAVEL - 1.0)
    } else {
        MAX_INTENSITY * ((travel - NEGATIVE_TRAVEL) / (1.0 - NEGATIVE_TRAVEL)).powi(2)
    }
}

/// The Intensity row: the environment sliders' look, moved along
/// [`intensity_travel`] and showing and taking the intensity itself.
fn intensity_slider(ui: &mut egui::Ui, p: &Palette, intensity: &mut f32) -> egui::Response {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(130.0, 18.0), egui::Sense::hover());
        ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            aurora_i18n::tr!("my-lights-intensity"),
            egui::FontId::proportional(12.0),
            p.ink,
        );
        let mut travel = intensity_travel(*intensity);
        let response = ui.add(widgets::restricted_number(
            egui::Slider::new(&mut travel, 0.0..=1.0)
                .custom_formatter(|t, _| format!("{:.2}", intensity_at(t as f32)))
                .custom_parser(|text| aurora_i18n::parse_number(text).map(|i| f64::from(intensity_travel(i as f32))))
                .clamping(egui::SliderClamping::Always)
                .trailing_fill(true),
            widgets::TextPolicy::Decimal,
        ));
        if response.changed() {
            // two decimals, as the other sliders
            *intensity = (intensity_at(travel) * 100.0).round() / 100.0;
        }
        response
    })
    .inner
}

fn srgb_bytes(c: [f32; 3]) -> [u8; 4] {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [b(c[0]), b(c[1]), b(c[2]), 255]
}

fn srgb_floats(c: [u8; 4]) -> [f32; 3] {
    [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0)
}

impl MyLightsUi {
    /// Selects a light, as a click on its row (the demo's window).
    pub fn select(&mut self, id: Option<Uuid>) {
        self.selected = id;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        world: &mut World,
        open: &mut bool,
        camera: &CameraSpot,
        images: &std::collections::HashMap<Uuid, egui::TextureHandle>,
        max_nearby: usize,
    ) {
        self.max_nearby = max_nearby;
        self.picker.over_viewfinder = self.over_viewfinder;
        let held = world.scene_light_held();
        if held {
            // nothing begun before goes on under the hold
            self.stop_editing();
            self.confirm = None;
            // what the picker tried is taken back, as by its Cancel
            if let Some((id, before)) = self.picking_for.take().filter(|_| self.picker.open) {
                put_back(world, id, before);
            }
            self.picker.open = false;
        }
        self.pick_texture(ctx, p, world, images);
        if self.region != world.main_region {
            self.region = world.main_region;
            self.shown = Shown::Here;
        }
        if !*open {
            return;
        }
        let screen = ctx.content_rect();
        let pos = egui::Pos2::new((screen.width() - 480.0 - 24.0).max(0.0), 90.0);
        let mut floater = Floater::new(WINDOW, aurora_i18n::tr!("my-lights-title"), pos, Vec2::new(480.0, 640.0));
        floater.min_size = Vec2::new(380.0, 320.0);
        if self.over_viewfinder {
            floater.order = egui::Order::Foreground;
        }
        floater.show(ctx, p, open, |ui| {
            crate::ui::scroll_area::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // nothing of the lights changes while RLVa holds the
                    // scene's light: they come back as they were
                    if held {
                        ui.label(RichText::new(aurora_i18n::tr!("my-lights-held")).color(p.muted));
                    }
                    ui.add_enabled_ui(!held, |ui| {
                        self.header(ui, p, world);
                        widgets::divider(ui, p);
                        self.list(ui, p, world);
                        widgets::divider(ui, p);
                        self.selected_light(ui, p, world, camera, images);
                    })
                    .response
                    .on_disabled_hover_text(aurora_i18n::tr!("rlva-blocked"));
                });
        });
        self.dialogs(ctx, p, world);
    }

    /// Whether Escape is My Lights' own now: a light's handles or a
    /// question are on screen, and Escape ends those, not the photo mode.
    pub fn holds_escape(&self, ctx: &egui::Context) -> bool {
        let now = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
        self.escape_pass.is_some_and(|drawn| now <= drawn + 1)
    }

    /// The photo mode's Escape: `elsewhere`, it answered something of its own
    /// (a menu, a question of Edit's), and the same press must not end the
    /// edit of a light too.
    pub fn escape_taken(&mut self, ctx: &egui::Context, elsewhere: bool) {
        self.escape_elsewhere = elsewhere.then(|| ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT));
    }

    /// Escape was pressed in a window outside the viewer's: what it ends
    /// here (`holds_escape`) cannot read it.
    pub fn escape_unheard(&mut self, ctx: &egui::Context) {
        self.escape_outside = Some(ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT));
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    /// Such a press, once.
    fn escape_from_outside(&mut self, ctx: &egui::Context) -> bool {
        let now = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
        self.escape_outside.take().is_some_and(|pressed| now <= pressed + 1)
    }

    /// Escape was pressed, and nothing else took it.
    fn escape_pressed(&self, ctx: &egui::Context) -> bool {
        let now = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
        let elsewhere = self.escape_elsewhere.is_some_and(|taken| now <= taken + 1);
        ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !elsewhere
    }

    /// Something Escape ends is drawn in this pass.
    fn takes_escape(&mut self, ctx: &egui::Context) {
        self.escape_pass = Some(ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT));
    }

    /// The light whose place the camera should go and look at, once.
    pub fn take_look_at(&mut self) -> Option<Uuid> {
        self.look_at.take()
    }

    /// Light Preferences was pressed: open Preferences › Graphics › Light.
    pub fn take_light_preferences(&mut self) -> bool {
        std::mem::take(&mut self.light_preferences)
    }

    /// The Follow / Fixed switch the window asks for, once.
    pub fn take_switch(&mut self) -> Option<world::Switch> {
        self.switch.take()
    }

    /// The projector image's picker: the textures and snapshots of the
    /// inventory that may be copied, kept by their item, as a studio
    /// light's (`viewfinder::placed_lights`). KStorm's
    /// takes any texture, as Firestorm's for a prim's projector in world
    /// (LLPanelVolume::getState: PERM_NONE but on an attachment); a light of
    /// this viewer alone has no prim to take a no-copy one with it. "None"
    /// gives a plain white cone. Cancel gives back what was projected.
    fn pick_texture(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        world: &mut World,
        images: &std::collections::HashMap<Uuid, egui::TextureHandle>,
    ) {
        if let Some((id, before)) = self.picking_for.filter(|_| self.picker.open) {
            // (each choice applies when it is made: OK has nothing to add)
            self.picker.show(ctx, p, world, images);
            let chosen = self.picker.take_preview();
            let cancelled = self.picker.cancelled();
            // (a link's own texture, for the light not to lose it with the
            // link; "None" has no item)
            let item = chosen
                .and_then(|asset| self.picker.chosen_item(asset))
                .map(|id| actions::original(&world.inventory, id).unwrap_or(id));
            if cancelled {
                put_back(world, id, before);
            } else if let Some(spot) = spot_of(world, id) {
                if let (Some(item), Some(texture)) = (item, chosen) {
                    spot.show_item(item, texture);
                } else if chosen.is_some() {
                    spot.show_texture(None);
                }
            }
        }
        if !self.picker.open {
            self.picking_for = None;
        }
        self.wanted_images.extend(self.picker.wanted_images.drain());
    }

    fn header(&mut self, ui: &mut egui::Ui, p: &Palette, world: &mut World) {
        let set = &mut world.my_lights.lights;
        // the two switches side by side, in the list's two columns
        ui.columns(2, |cols| {
            widgets::switch_labeled(&mut cols[0], p, &mut set.master, aurora_i18n::tr!("my-lights-master"))
                .on_hover_text(aurora_i18n::tr!("my-lights-master-help"));
            cols[1].add_enabled_ui(set.master, |ui| {
                widgets::switch_labeled(ui, p, &mut set.only_mine, aurora_i18n::tr!("my-lights-only-mine"))
                    .on_hover_text(aurora_i18n::tr!("my-lights-only-mine-help"));
            });
            cols[0].add_enabled_ui(set.master, |ui| {
                widgets::switch_labeled(ui, p, &mut set.beacons, aurora_i18n::tr!("my-lights-beacons"))
                    .on_hover_text(aurora_i18n::tr!("my-lights-beacons-help"));
            });
            if !self.over_viewfinder
                && widgets::action_button(
                    &mut cols[1],
                    p,
                    "adjustments-filled",
                    aurora_i18n::tr!("my-lights-light-preferences"),
                    ActionKind::Flat,
                    Vec2::new(0.0, 24.0),
                )
                .on_hover_text(aurora_i18n::tr!("my-lights-light-preferences-help"))
                .clicked()
            {
                self.light_preferences = true;
            }
        });
    }

    fn list(&mut self, ui: &mut egui::Ui, p: &Palette, world: &mut World) {
        ui.horizontal(|ui| {
            widgets::radio_value(ui, p, &mut self.shown, Shown::Here, aurora_i18n::tr!("my-lights-shown-here"));
            widgets::radio_value(ui, p, &mut self.shown, Shown::All, aurora_i18n::tr!("my-lights-shown-all"));
        });
        let mut rows: Vec<(Uuid, String, Option<String>, bool, u8)> = world
            .my_lights
            .lights
            .lights
            .iter()
            .map(|l| {
                let away = away_region(world, l);
                (l.id, row_label(l), away.clone(), l.lit(), list_rank(&l.placement, away.is_some()))
            })
            .filter(|(_, _, away, _, _)| self.shown == Shown::All || away.is_none())
            .collect();
        // worn lights first, then the fixed ones here, then those away
        rows.sort_by_key(|row| row.4);
        // the frame draws the first `cap` lit lights of that order: the
        // others are dimmed, lit or not (one switched on there would not show)
        let cap = self.max_nearby.min(my_lights::MAX_IN_FRAME);
        let beyond = beyond_cap(&rows.iter().map(|r| (r.2.is_some(), r.3)).collect::<Vec<_>>(), cap);
        let beyond_tip = if self.max_nearby < my_lights::MAX_IN_FRAME {
            aurora_i18n::tr!("my-lights-beyond-nearby", count = self.max_nearby as i64).to_owned()
        } else {
            aurora_i18n::tr!("my-lights-beyond-cap", count = my_lights::MAX_IN_FRAME as i64).to_owned()
        };
        let mut toggled = None;
        egui::Frame::NONE.show(ui, |ui| {
            ui.set_min_height(120.0);
            if rows.is_empty() {
                ui.label(RichText::new(aurora_i18n::tr!("my-lights-empty")).color(p.muted));
                return;
            }
            // two equal columns, filled down the left one first
            let selected = &mut self.selected;
            let left = list_split(rows.len());
            ui.columns(2, |cols| {
                for (col, (start, part)) in cols.iter_mut().zip([(0, &rows[..left]), (left, &rows[left..])]) {
                    for (k, (id, name, away, lit, _)) in part.iter().enumerate() {
                        let mut text = name.clone();
                        if let Some(region) = away {
                            text = aurora_i18n::tr!("my-lights-row-away", name = text, region = region.clone()).to_owned();
                        }
                        let dim = beyond[start + k];
                        let color = if dim { p.muted_dim } else { p.ink };
                        // room on the left for the light's switch, drawn in the row
                        let label = RichText::new(format!("\u{2003}\u{2002}{text}")).color(color);
                        let mut row = col.add(egui::Button::selectable(*selected == Some(*id), label).truncate());
                        let switch_rect =
                            egui::Rect::from_center_size(egui::pos2(row.rect.left() + 13.0, row.rect.center().y), Vec2::splat(18.0));
                        let switch = col
                            .interact(switch_rect, egui::Id::unique(("my_light_row_switch", *id)), egui::Sense::click())
                            .on_hover_text(if *lit {
                                aurora_i18n::tr!("my-lights-row-switch-off")
                            } else {
                                aurora_i18n::tr!("my-lights-row-switch-on")
                            });
                        let icon = if *lit { "bulb-filled" } else { "bulb-off" };
                        if let Some(t) = super::icons::global(icon) {
                            let tint = match (*lit, dim) {
                                (true, false) => p.violet_light,
                                _ => p.muted,
                            };
                            col.painter().image(
                                t.id(),
                                egui::Rect::from_center_size(switch_rect.center(), Vec2::splat(14.0)),
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                tint,
                            );
                        }
                        if dim {
                            row = row.on_hover_text(beyond_tip.clone());
                        }
                        if switch.clicked() {
                            toggled = Some(*id);
                        } else if row.clicked() {
                            // a second click on the selected light switches it
                            if *selected == Some(*id) {
                                toggled = Some(*id);
                            } else {
                                *selected = Some(*id);
                            }
                        }
                    }
                }
            });
        });
        // a light switched on comes forward with its settings; one switched
        // off leaves the selection as it is
        if let Some(id) = toggled
            && let Some(light) = world.my_lights.lights.lights.iter_mut().find(|l| l.id == id)
        {
            light.on = !light.on;
            if light.on {
                self.selected = Some(id);
            }
        }
        ui.horizontal_wrapped(|ui| {
            let size = Vec2::new(0.0, 26.0);
            if widgets::action_button(ui, p, "plus", aurora_i18n::tr!("common-add"), ActionKind::Flat, size).clicked() {
                let n = world.my_lights.lights.lights.len() + 1;
                let light = MyLight {
                    name: aurora_i18n::tr!("my-lights-new-name", n = n as i64).to_owned(),
                    ..MyLight::default()
                };
                self.selected = Some(light.id);
                world.my_lights.lights.lights.push(light);
            }
            if let Some(id) = self.selected
                && widgets::action_button(
                    ui,
                    p,
                    "trash-filled",
                    aurora_i18n::tr!("common-delete"),
                    ActionKind::FlatDanger,
                    size,
                )
                .clicked()
            {
                self.confirm = Some(Confirm::Delete(id));
            }
            if widgets::action_button(
                ui,
                p,
                "trash-filled",
                aurora_i18n::tr!("my-lights-clear-here"),
                ActionKind::FlatDanger,
                size,
            )
            .on_hover_text(aurora_i18n::tr!("my-lights-clear-here-help"))
            .clicked()
            {
                self.confirm = Some(Confirm::ClearHere);
            }
            if widgets::action_button(
                ui,
                p,
                "trash-filled",
                aurora_i18n::tr!("my-lights-clear-away"),
                ActionKind::FlatDanger,
                size,
            )
            .on_hover_text(aurora_i18n::tr!("my-lights-clear-away-help"))
            .clicked()
            {
                self.confirm = Some(Confirm::ClearAway);
            }
        });
    }

    fn selected_light(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        world: &mut World,
        camera: &CameraSpot,
        images: &std::collections::HashMap<Uuid, egui::TextureHandle>,
    ) {
        let here = world.main_region.map(|r| {
            let name = world.regions.get(&r).map(|reg| reg.name.clone()).unwrap_or_default();
            (r, name, world.grid_of(r).unwrap_or_default(), world.main_origin())
        });
        // a light of another region has no place here to look at
        let here_now = self
            .selected
            .and_then(|id| world.my_lights.lights.lights.iter().find(|l| l.id == id))
            .is_some_and(|l| away_region(world, l).is_none());
        let home_shown = self
            .selected
            .and_then(|id| world.my_lights.lights.lights.iter().find(|l| l.id == id))
            .and_then(|l| match &l.placement {
                Placement::Fixed { region_name, .. } => Some(world.my_light_region(region_name)),
                Placement::Follow { .. } => None,
            })
            .unwrap_or_default();
        let image = self
            .selected
            .and_then(|id| world.my_lights.lights.lights.iter().find(|l| l.id == id))
            .and_then(|l| l.spot.as_ref())
            .map(|s| ImageShown {
                now: world.spot_image(s),
                item: s
                    .texture_item
                    .and_then(|id| world.inventory.items.get(&id))
                    .map(|item| item.name.clone()),
            });
        let Some(light) = self
            .selected
            .and_then(|id| world.my_lights.lights.lights.iter_mut().find(|l| l.id == id))
        else {
            ui.label(RichText::new(aurora_i18n::tr!("my-lights-none-selected")).color(p.muted));
            return;
        };
        let slider = super::environment::slider;
        ui.horizontal(|ui| {
            ui.label(aurora_i18n::tr!("my-lights-name"));
            // 30 characters, all shown; more typed are ignored
            ui.add(egui::TextEdit::singleline(&mut light.name).desired_width(260.0).char_limit(30));
        });
        ui.horizontal(|ui| {
            ui.label(aurora_i18n::tr!("my-lights-color"));
            let mut c = srgb_bytes(light.color);
            if widgets::color_button(ui, p, ("my_lights_color", light.id), &mut c, false).changed() {
                light.color = srgb_floats(c);
            }
            ui.add_space(12.0);
            // the handles in the world, and their tool (Ctrl and Ctrl +
            // Shift choose rotate and stretch while held, as for objects)
            let editing = self.editing == Some(light.id);
            let (icon, label) = if editing {
                ("pencil-off", aurora_i18n::tr!("my-lights-stop-editing"))
            } else {
                ("pencil-filled", aurora_i18n::tr!("my-lights-edit"))
            };
            let size = Vec2::new(0.0, 24.0);
            if widgets::action_button(ui, p, icon, label, ActionKind::Flat, size)
                .on_hover_text(aurora_i18n::tr!("my-lights-edit-help"))
                .clicked()
            {
                if editing {
                    self.stop_editing();
                } else {
                    self.edit(light.id);
                }
            }
            if ui
                .add_enabled_ui(here_now, |ui| {
                    widgets::action_button(ui, p, "eye-filled", aurora_i18n::tr!("my-lights-look-at"), ActionKind::Flat, size)
                        .on_hover_text(aurora_i18n::tr!("my-lights-look-at-help"))
                })
                .inner
                .clicked()
            {
                self.look_at = Some(light.id);
            }
        });
        if self.editing == Some(light.id) {
            ui.horizontal(|ui| {
                widgets::radio_value(ui, p, &mut self.tool, LightTool::Move, aurora_i18n::tr!("my-lights-tool-move"));
                widgets::radio_value(ui, p, &mut self.tool, LightTool::Rotate, aurora_i18n::tr!("my-lights-tool-rotate"));
                widgets::radio_value(
                    ui,
                    p,
                    &mut self.tool,
                    LightTool::Stretch,
                    aurora_i18n::tr!("my-lights-tool-stretch"),
                );
            });
        }
        intensity_slider(ui, p, &mut light.intensity).on_hover_text(aurora_i18n::tr!("my-lights-intensity-help"));
        slider(ui, p, aurora_i18n::tr!("my-lights-radius"), &mut light.radius, 0.1..=20.0);
        slider(ui, p, aurora_i18n::tr!("my-lights-softness"), &mut light.falloff, 0.0..=2.0)
            .on_hover_text(aurora_i18n::tr!("my-lights-softness-help"));

        // the sections' titles say their state, open or closed
        let placement_title = match light.placement {
            Placement::Follow { .. } => aurora_i18n::tr!("my-lights-placement-follow"),
            Placement::Fixed { .. } => aurora_i18n::tr!("my-lights-placement-fixed"),
        };
        let mut switch = None;
        widgets::collapsing(ui, p, "my_lights_placement", placement_title, true, |ui| {
            switch = placement(ui, p, light, here.as_ref(), &home_shown, camera);
        });
        if switch.is_some() {
            self.switch = switch;
        }
        let spot_title = if light.spot.is_some() {
            aurora_i18n::tr!("my-lights-spot-true")
        } else {
            aurora_i18n::tr!("my-lights-spot-false")
        };
        let wanted = &mut self.wanted_images;
        let id = light.id;
        let image_of = |l: &MyLight| l.spot.as_ref().map(|s| (s.texture, s.texture_item));
        let before = image_of(light);
        let pick = widgets::collapsing(ui, p, "my_lights_spot", spot_title, true, |ui| {
            spot(ui, p, light, image.as_ref(), images, wanted)
        })
        .body
        .unwrap_or(false);
        let after = image_of(light);
        if before.is_some() && after.is_some() && after != before {
            // an image clicked here is the choice: nothing to cancel any more
            self.end_picking(id);
        }
        if pick {
            self.pick_image(world, id);
        }
    }

    /// The picker of the light `id` closes, and what is projected stays.
    fn end_picking(&mut self, id: Uuid) {
        if self.picking_for.is_some_and(|(of, _)| of == id) {
            self.picker.open = false;
            self.picking_for = None;
        }
    }

    /// The picker opens for the light `id`, unless it is open for it already.
    /// What was chosen for another light stays, as a studio light's does.
    fn pick_image(&mut self, world: &mut World, id: Uuid) {
        if self.picker.open && self.picking_for.is_some_and(|(of, _)| of == id) {
            return;
        }
        let Some(spot) = spot_of(world, id).cloned() else {
            return;
        };
        self.picking_for = Some((id, (spot.texture, spot.texture_item)));
        let current = match world.spot_image(&spot) {
            SpotImageNow::Image(id) => id,
            _ => Uuid::nil(),
        };
        self.picker
            .open_items(aurora_i18n::tr!("my-lights-texture"), current, actions::COPY, false);
    }

    fn dialogs(&mut self, ctx: &egui::Context, p: &Palette, world: &mut World) {
        let Some(what) = self.confirm.clone() else {
            return;
        };
        let question = match &what {
            Confirm::Delete(id) => {
                let name = world
                    .my_lights
                    .lights
                    .lights
                    .iter()
                    .find(|l| l.id == *id)
                    .map(|l| l.name.clone())
                    .unwrap_or_default();
                aurora_i18n::tr!("my-lights-confirm-delete", name = name).to_owned()
            }
            Confirm::ClearHere => aurora_i18n::tr!("my-lights-confirm-clear-here").to_owned(),
            Confirm::ClearAway => aurora_i18n::tr!("my-lights-confirm-clear-away").to_owned(),
        };
        self.takes_escape(ctx);
        let mut answer = None;
        let modal = widgets::Modal::new(egui::Id::unique("my_lights_confirm")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.label(RichText::new(question).size(13.0).color(p.ink));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let size = Vec2::new(0.0, 26.0);
                if widgets::action_button(ui, p, "check", aurora_i18n::tr!("common-yes"), ActionKind::Danger, size).clicked() {
                    answer = Some(true);
                }
                if widgets::action_button(ui, p, "x", aurora_i18n::tr!("common-no"), ActionKind::Flat, size).clicked() {
                    answer = Some(false);
                }
            });
        });
        let outside = self.escape_from_outside(ctx);
        if (modal.should_close() || outside) && answer.is_none() {
            answer = Some(false);
        }
        let Some(yes) = answer else {
            return;
        };
        self.confirm = None;
        if !yes {
            return;
        }
        match what {
            Confirm::Delete(id) => {
                let lights = &mut world.my_lights.lights.lights;
                if let Some(index) = lights.iter().position(|l| l.id == id) {
                    let len = lights.len();
                    lights.remove(index);
                    self.selected = after_delete(len, index).and_then(|i| lights.get(i)).map(|l| l.id);
                }
            }
            Confirm::ClearHere | Confirm::ClearAway => {
                clear(
                    world,
                    if what == Confirm::ClearHere {
                        Whereabouts::Here
                    } else {
                        Whereabouts::Away
                    },
                );
                if self
                    .selected
                    .is_some_and(|id| !world.my_lights.lights.lights.iter().any(|l| l.id == id))
                {
                    self.selected = None;
                }
            }
        }
    }
}

/// The light's placement: following a joint of our avatar, or fixed in the
/// region (`here`: its handle, name, grid and corner), the name of a fixed
/// light's own as it may be shown (`home_shown`). Only the chosen mode's
/// rows show.
fn placement(
    ui: &mut egui::Ui,
    p: &Palette,
    light: &mut MyLight,
    here: Option<&(u64, String, String, Option<(u32, u32)>)>,
    home_shown: &str,
    camera: &CameraSpot,
) -> Option<world::Switch> {
    let slider = super::environment::slider;
    let follow = matches!(light.placement, Placement::Follow { .. });
    let mut want_follow = follow;
    ui.horizontal(|ui| {
        widgets::radio_value(ui, p, &mut want_follow, true, aurora_i18n::tr!("my-lights-follow"));
        widgets::radio_value(ui, p, &mut want_follow, false, aurora_i18n::tr!("my-lights-fixed"));
    });
    // the light stays where it is, as ASLightRig::makeFixedHere freezes
    // it where it shines; the app knows where that is (`apply_switch`)
    let mut switch = None;
    if want_follow != follow {
        if want_follow {
            switch = Some(world::Switch::ToFollow(light.id));
        } else if let Some((region, name, grid, Some(origin))) = here {
            switch = Some(world::Switch::ToFixed {
                id: light.id,
                region: *region,
                region_name: name.clone(),
                grid: grid.clone(),
                origin: *origin,
                fallback: camera.focus.unwrap_or(camera.eye),
            });
        }
    }
    match &mut light.placement {
        Placement::Follow {
            joint,
            distance,
            height,
            azimuth,
        } => {
            ui.horizontal_wrapped(|ui| {
                for (key, j, d, h, a) in PRESETS {
                    if widgets::action_button(ui, p, "user-filled", aurora_i18n::text(key), ActionKind::Flat, Vec2::new(0.0, 24.0))
                        .clicked()
                    {
                        *joint = j.to_owned();
                        (*distance, *height, *azimuth) = (d, h, a);
                    }
                }
            });
            slider(
                ui,
                p,
                aurora_i18n::tr!("my-lights-distance"),
                distance,
                my_lights::MIN_FOLLOW_DISTANCE..=my_lights::MAX_FOLLOW_DISTANCE,
            );
            slider(
                ui,
                p,
                aurora_i18n::tr!("my-lights-height"),
                height,
                -my_lights::MAX_FOLLOW_HEIGHT..=my_lights::MAX_FOLLOW_HEIGHT,
            );
            slider(ui, p, aurora_i18n::tr!("my-lights-azimuth"), azimuth, 0.0..=359.9);
        }
        Placement::Fixed { .. } => {
            ui.label(RichText::new(aurora_i18n::tr!("my-lights-fixed-in", region = home_shown.to_owned())).color(p.muted));
            let mut to = None;
            ui.horizontal_wrapped(|ui| {
                let size = Vec2::new(0.0, 24.0);
                if widgets::action_button(
                    ui,
                    p,
                    "camera-filled",
                    aurora_i18n::tr!("my-lights-place-camera"),
                    ActionKind::Flat,
                    size,
                )
                .clicked()
                {
                    to = Some(camera.eye);
                }
                if let Some(focus) = camera.focus
                    && widgets::action_button(ui, p, "focus-2", aurora_i18n::tr!("my-lights-place-focus"), ActionKind::Flat, size).clicked()
                {
                    to = Some(focus);
                }
            });
            if let (Some(at), Some((region, name, grid, Some(origin)))) = (to, here) {
                light.placement = my_lights::fixed_at(*region, name, grid, *origin, at);
            }
            if let Placement::Fixed { offset, .. } = &mut light.placement {
                for (i, key) in ["my-lights-offset-x", "my-lights-offset-y", "my-lights-offset-z"]
                    .into_iter()
                    .enumerate()
                {
                    slider(ui, p, aurora_i18n::text(key), &mut offset[i], -MAX_FIXED_OFFSET..=MAX_FIXED_OFFSET);
                }
            }
        }
    }
    switch
}

/// The spot of the light `id`, switched off or not.
fn spot_of(world: &mut World, id: Uuid) -> Option<&mut my_lights::Spot> {
    let light = world.my_lights.lights.lights.iter_mut().find(|l| l.id == id)?;
    light.spot.as_mut().or(light.kept_spot.as_mut())
}

/// The light `id` projects again what it did before its picker opened. A
/// texture saved by its id may have taken its item since: looked for again.
fn put_back(world: &mut World, id: Uuid, before: Chosen) {
    if let Some(spot) = spot_of(world, id) {
        (spot.texture, spot.texture_item) = before;
    }
    world.my_lights.look_for_items_again();
}

/// What the selected spot projects now, and the name of its item.
struct ImageShown {
    now: SpotImageNow,
    item: Option<String>,
}

/// The light's spot: on or off, what it aims at, and its cone. The rows
/// stay visible and dimmed while the light is not a spot.
/// Returns whether the projector image's swatch was clicked.
fn spot(
    ui: &mut egui::Ui,
    p: &Palette,
    light: &mut MyLight,
    image: Option<&ImageShown>,
    images: &std::collections::HashMap<Uuid, egui::TextureHandle>,
    wanted: &mut std::collections::HashSet<Uuid>,
) -> bool {
    let mut pick = false;
    let slider = super::environment::slider;
    let mut is_spot = light.spot.is_some();
    ui.horizontal(|ui| {
        if widgets::switch_labeled(ui, p, &mut is_spot, aurora_i18n::tr!("my-lights-spotlight")).changed() {
            light.set_spot(is_spot);
        }
        ui.add_space(16.0);
        // an omni light casts traced shadows too: the switch stays on for it
        widgets::switch_labeled(ui, p, &mut light.cast_shadows, aurora_i18n::tr!("my-lights-cast-shadows"))
            .on_hover_text(aurora_i18n::tr!("my-lights-cast-shadows-help"));
    });
    let mut shown = light.spot.clone().unwrap_or_default();
    ui.add_enabled_ui(is_spot, |ui| {
        // "Fixed aim" (ks_light_aim_joint): KStorm offers it to a fixed
        // light only; here to every light, so a placement switch keeps it
        let current = if shown.aim_fixed {
            aurora_i18n::tr!("my-lights-aim-fixed").to_owned()
        } else {
            AIM_JOINTS
                .iter()
                .find(|(j, _)| *j == shown.aim_joint)
                .map_or_else(|| shown.aim_joint.clone(), |(_, key)| aurora_i18n::text(key).to_owned())
        };
        ui.horizontal(|ui| {
            ui.label(aurora_i18n::tr!("my-lights-aim-at"));
            egui::ComboBox::from_id_salt("my_lights_aim")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(shown.aim_fixed, aurora_i18n::tr!("my-lights-aim-fixed"))
                        .clicked()
                    {
                        shown.aim_fixed = true;
                    }
                    for (joint, key) in AIM_JOINTS {
                        let on = !shown.aim_fixed && shown.aim_joint == joint;
                        if ui.selectable_label(on, aurora_i18n::text(key)).clicked() {
                            shown.aim_fixed = false;
                            shown.aim_joint = joint.to_owned();
                        }
                    }
                });
        });
        if shown.aim_fixed {
            slider(
                ui,
                p,
                aurora_i18n::tr!("my-lights-aim-heading"),
                &mut shown.aim_heading,
                0.0..=359.9,
            );
            slider(
                ui,
                p,
                aurora_i18n::tr!("my-lights-aim-elevation"),
                &mut shown.aim_elevation,
                -90.0..=90.0,
            );
        } else {
            slider(ui, p, aurora_i18n::tr!("my-lights-aim-yaw"), &mut shown.aim_yaw, -90.0..=90.0);
            slider(ui, p, aurora_i18n::tr!("my-lights-aim-pitch"), &mut shown.aim_pitch, -90.0..=90.0);
        }
        // the image's turn about the beam, in steps of 5 degrees
        if slider(ui, p, aurora_i18n::tr!("my-lights-roll"), &mut shown.roll, -180.0..=180.0).changed() {
            shown.roll = ((shown.roll / 5.0).round() * 5.0).clamp(-180.0, 180.0);
        }
        let mut fov = shown.fov.to_degrees();
        if slider(ui, p, aurora_i18n::tr!("my-lights-fov"), &mut fov, 1.0..=170.0).changed() {
            shown.fov = fov.to_radians();
        }
        slider(ui, p, aurora_i18n::tr!("my-lights-focus"), &mut shown.focus, -20.0..=20.0);
        slider(ui, p, aurora_i18n::tr!("my-lights-ambiance"), &mut shown.ambiance, 0.0..=1.0);
        // the projector image (ks_light_spot_texture): none, a white cone
        ui.horizontal(|ui| {
            ui.label(aurora_i18n::tr!("my-lights-texture"));
            // (what the light draws: the default circle where the chosen
            // image may not be)
            let drawn = match image.map(|i| i.now) {
                Some(SpotImageNow::White) => None,
                Some(now) => Some(now.drawn()),
                None => shown.texture,
            };
            let built_in = IMAGES.iter().find(|image| Some(image.id) == drawn);
            let caption = match (image.and_then(|i| i.item.as_deref()), built_in, drawn) {
                (Some(name), None, _) => name,
                (_, Some(image), _) => aurora_i18n::text(image.key),
                (None, None, Some(_)) => aurora_i18n::tr!("my-lights-texture-image"),
                (None, None, None) => aurora_i18n::tr!("my-lights-texture-none"),
            };
            if crate::build::ui::texture_swatch(ui, p, images, wanted, drawn, caption, 64.0, false, is_spot)
                .on_hover_text(aurora_i18n::tr!("my-lights-texture-help"))
                .clicked()
            {
                pick = true;
            }
            if (shown.texture.is_some() || shown.texture_item.is_some())
                && widgets::action_button(
                    ui,
                    p,
                    "x",
                    aurora_i18n::tr!("my-lights-texture-clear"),
                    ActionKind::Flat,
                    Vec2::new(0.0, 24.0),
                )
                .clicked()
            {
                shown.show_texture(None);
            }
        });
        if image.is_some_and(|i| i.now == SpotImageNow::Refused) {
            let why = RichText::new(aurora_i18n::tr!("my-lights-texture-refused")).color(p.muted);
            ui.add(egui::Label::new(why).wrap());
        }
        // the images built into the viewer, a click each
        ui.horizontal(|ui| {
            ui.label(aurora_i18n::tr!("my-lights-images"));
            for image in &IMAGES {
                if crate::build::ui::texture_swatch(
                    ui,
                    p,
                    images,
                    wanted,
                    Some(image.id),
                    aurora_i18n::text(image.key),
                    40.0,
                    false,
                    is_spot,
                )
                .on_hover_text(aurora_i18n::tr!("my-lights-images-help"))
                .clicked()
                {
                    shown.show_texture(Some(image.id));
                }
            }
        });
    });
    if is_spot && light.spot.as_ref() != Some(&shown) {
        light.spot = Some(shown);
    }
    pick
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delete_selects_the_next_light_or_the_one_before_the_last() {
        assert_eq!(after_delete(1, 0), None);
        assert_eq!(after_delete(3, 0), Some(0));
        assert_eq!(after_delete(3, 1), Some(1));
        assert_eq!(after_delete(3, 2), Some(1));
    }

    /// Draws the window through real egui frames: the lights listed with
    /// their state, the selected one's sections titled with theirs, and a
    /// delete asking first.
    #[test]
    fn the_window_lists_the_lights_and_titles_the_sections_with_their_state() {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        let key = MyLight {
            name: "Key".to_owned(),
            spot: Some(my_lights::Spot::default()),
            ..MyLight::default()
        };
        let rim = MyLight {
            name: "Rim".to_owned(),
            on: false,
            ..MyLight::default()
        };
        let floor = MyLight {
            name: "Floor".to_owned(),
            placement: my_lights::fixed_at(7, "Home", "", (256_000, 256_000), Vec3::new(10.0, 20.0, 30.0)),
            ..MyLight::default()
        };
        let (key_id, floor_id) = (key.id, floor.id);
        // (between two regions nobody is away: we stand in one)
        for event in crate::demo::events() {
            world.apply(event);
        }
        world.my_lights.lights.lights = vec![key, rim, floor];
        let p = crate::theme::Theme::default().palette();
        let camera = CameraSpot {
            eye: Vec3::ZERO,
            focus: None,
        };
        let mut frames = crate::ui::widgets::elide_tests::Frames::new();
        let mut window = MyLightsUi::default();
        let mut draw = |window: &mut MyLightsUi, world: &mut World| {
            // a window opening fades in over its first frames
            let mut texts = Vec::new();
            for _ in 0..30 {
                texts = frames.run(Vec::new(), |ui| {
                    window.show(ui.ctx(), &p, world, &mut true, &camera, &Default::default(), 8)
                });
            }
            texts.into_iter().map(|t| t.source).collect::<Vec<_>>()
        };
        // (a row's label starts with the room its switch is drawn in,
        // and reads its kind before its name: "Worn Spot: Key")
        let has = |texts: &[String], wanted: &str| {
            texts.iter().any(|t| {
                let row = t.trim_start_matches(['\u{2003}', '\u{2002}']);
                row == wanted || row.ends_with(&format!(": {wanted}")) || row.ends_with(&format!("：{wanted}"))
            })
        };

        // here: the fixed light of a region not shown is left out
        window.select(Some(key_id));
        let texts = draw(&mut window, &mut world);
        assert!(has(&texts, aurora_i18n::tr!("my-lights-title")), "{texts:?}");
        assert!(has(&texts, "Key"));
        assert!(has(&texts, "Rim"));
        assert!(!texts.iter().any(|t| t.contains("Floor")), "{texts:?}");
        assert!(has(&texts, aurora_i18n::tr!("my-lights-placement-follow")));
        assert!(has(&texts, aurora_i18n::tr!("my-lights-spot-true")));
        assert!(has(&texts, aurora_i18n::tr!("my-lights-clear-here")));

        // all: the fixed light, away, and its own sections
        window.shown = Shown::All;
        window.select(Some(floor_id));
        let texts = draw(&mut window, &mut world);
        assert!(has(
            &texts,
            &aurora_i18n::tr!("my-lights-row-away", name = "Floor", region = "Home")
        ));
        assert!(has(&texts, aurora_i18n::tr!("my-lights-placement-fixed")));
        assert!(has(&texts, aurora_i18n::tr!("my-lights-spot-false")));

        // a delete asks first, and deletes nothing until answered
        window.confirm = Some(Confirm::Delete(floor_id));
        let texts = draw(&mut window, &mut world);
        assert!(has(&texts, &aurora_i18n::tr!("my-lights-confirm-delete", name = "Floor")));
        assert_eq!(world.my_lights.lights.lights.len(), 3);
    }

    /// A chosen texture that may not be copied is said, once that is known.
    #[test]
    fn the_spot_says_that_its_texture_may_not_be_copied() {
        let p = crate::theme::Theme::default().palette();
        let mut frames = crate::ui::widgets::elide_tests::Frames::new();
        let mut light = MyLight {
            spot: Some(my_lights::Spot::default()),
            ..MyLight::default()
        };
        let why = aurora_i18n::tr!("my-lights-texture-refused");
        for (now, said) in [
            (SpotImageNow::Refused, true),
            (SpotImageNow::Waiting, false),
            (SpotImageNow::White, false),
            (SpotImageNow::Image(Uuid::from_u128(5)), false),
        ] {
            let image = ImageShown { now, item: None };
            let texts = frames.run(Vec::new(), |ui| {
                spot(ui, &p, &mut light, Some(&image), &Default::default(), &mut Default::default());
            });
            assert_eq!(texts.iter().any(|t| t.source == why), said, "{now:?}");
        }
    }

    /// While RLVa holds the scene's light the window says so, a click changes
    /// nothing, and what was begun ends.
    #[test]
    fn the_window_says_what_keeps_the_lights_out() {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        world.inventory.background_idle = true;
        let mut spot = my_lights::Spot::default();
        spot.show_texture(Some(Uuid::from_u128(5)));
        let light = MyLight {
            spot: Some(spot),
            ..MyLight::default()
        };
        let id = light.id;
        world.my_lights.lights.lights = vec![light];
        let p = crate::theme::Theme::default().palette();
        let camera = CameraSpot {
            eye: Vec3::ZERO,
            focus: None,
        };
        let mut frames = crate::ui::widgets::elide_tests::Frames::new();
        let mut window = MyLightsUi::default();
        window.select(Some(id));
        window.edit(id);
        let mut draw = |window: &mut MyLightsUi, world: &mut World| {
            let mut texts = Vec::new();
            for _ in 0..30 {
                texts = frames.run(Vec::new(), |ui| {
                    window.show(ui.ctx(), &p, world, &mut true, &camera, &Default::default(), 8)
                });
            }
            texts.into_iter().map(|t| t.source).collect::<Vec<_>>()
        };
        let held = aurora_i18n::tr!("my-lights-held");
        let texts = draw(&mut window, &mut world);
        assert!(!texts.iter().any(|t| t == held));
        assert_eq!(window.editing, Some(id));

        window.confirm = Some(Confirm::Delete(id));
        my_lights::tests::hold_scene_light(&mut world, "@setsphere=n");
        let before = world.my_lights.lights.clone();
        let texts = draw(&mut window, &mut world);
        assert!(texts.iter().any(|t| t == held), "{texts:?}");
        assert!(window.confirm.is_none() && window.editing.is_none());
        assert_eq!(world.my_lights.lights, before, "nothing of the lights changes");
    }

    /// The picker's choice goes to the light by its item, never a texture
    /// that may not be copied; Cancel gives back what was projected.
    #[test]
    fn a_projected_texture_is_chosen_by_its_item() {
        use crate::ui::viewfinder::placed_lights::tests::{ASSET, COPY, ITEM, studio};
        let mut picker = crate::ui::texture_picker::tests::PickerUi::new();
        let (mut world, _) = studio();
        let light = MyLight {
            spot: Some(my_lights::Spot::default()),
            ..MyLight::default()
        };
        let id = light.id;
        world.my_lights.lights.lights = vec![light];
        let before = (Some(crate::scene::spot_images::DEFAULT), None);
        let mut window = MyLightsUi::default();
        window.pick_image(&mut world, id);
        let images = Default::default();
        macro_rules! draw {
            () => {
                |ctx, p| window.pick_texture(ctx, p, &mut world, &images)
            };
        }
        macro_rules! projected {
            () => {{
                let spot = world.my_lights.lights.lights[0].spot.as_ref().expect("a spot");
                (spot.texture, spot.texture_item)
            }};
        }
        picker.settle(draw!());
        assert_eq!(projected!(), before, "opening changes nothing");
        // the tab of this PC's images, which are not saved, does not open
        picker.click(aurora_i18n::tr!("picker-local-tab"), draw!());
        picker.settle(draw!());
        picker.click("Leaves", draw!());
        assert_eq!(projected!(), before, "no copy");
        picker.click("Blinds", draw!());
        assert_eq!(projected!(), (Some(ASSET), Some(ITEM)));
        picker.click("Blinds, a copy", draw!());
        assert_eq!(projected!(), (Some(ASSET), Some(COPY)), "the same texture, another item");
        picker.click(aurora_i18n::tr!("common-none-2"), draw!());
        assert_eq!(projected!(), (None, None));
        picker.click(aurora_i18n::tr!("common-cancel"), draw!());
        assert_eq!(projected!(), before);
        assert!(!window.picker.open);
    }

    /// The swatch clicked again keeps what Cancel gives back; another
    /// light's swatch leaves the first its choice; an image clicked in the
    /// window is a choice too, which ends the picker.
    #[test]
    fn the_picker_moves_between_lights_and_keeps_their_images() {
        use crate::ui::viewfinder::placed_lights::tests::{ITEM, studio};
        let mut picker = crate::ui::texture_picker::tests::PickerUi::new();
        let (mut world, _) = studio();
        let light = || MyLight {
            spot: Some(my_lights::Spot::default()),
            ..MyLight::default()
        };
        world.my_lights.lights.lights = vec![light(), light()];
        let ids = [0, 1].map(|n| world.my_lights.lights.lights[n].id);
        let before = (Some(crate::scene::spot_images::DEFAULT), None);
        let mut window = MyLightsUi::default();
        let images = Default::default();
        window.pick_image(&mut world, ids[0]);
        let mut try_blinds = |window: &mut MyLightsUi, world: &mut World| {
            picker.settle(|ctx, p| window.pick_texture(ctx, p, world, &images));
            picker.click("Blinds", |ctx, p| window.pick_texture(ctx, p, world, &images));
        };
        let item = |world: &World| world.my_lights.lights.lights[0].spot.as_ref().and_then(|s| s.texture_item);
        try_blinds(&mut window, &mut world);
        assert_eq!(item(&world), Some(ITEM));
        window.pick_image(&mut world, ids[0]);
        assert_eq!(window.picking_for, Some((ids[0], before)), "the swatch again");
        window.pick_image(&mut world, ids[1]);
        assert_eq!(item(&world), Some(ITEM), "another light's swatch");
        assert_eq!(window.picking_for, Some((ids[1], before)));
        window.pick_image(&mut world, ids[0]);
        window.end_picking(ids[1]);
        assert!(window.picker.open, "not its light");
        window.end_picking(ids[0]);
        assert!(!window.picker.open && window.picking_for.is_none());
        assert_eq!(item(&world), Some(ITEM), "the choice stays");
    }

    /// Cancel reaches a spot switched off meanwhile, and a texture saved by
    /// its id that took its item while the picker was open takes it again.
    #[test]
    fn cancel_gives_the_image_back_whatever_happened_meanwhile() {
        use crate::ui::viewfinder::placed_lights::tests::{ASSET, ITEM, studio};
        let mut picker = crate::ui::texture_picker::tests::PickerUi::new();
        let (mut world, _) = studio();
        let mut spot = my_lights::Spot::default();
        spot.show_texture(Some(ASSET));
        let light = MyLight {
            spot: Some(spot),
            ..MyLight::default()
        };
        let id = light.id;
        world.my_lights.lights.lights = vec![light];
        let mut window = MyLightsUi::default();
        window.pick_image(&mut world, id);
        let images = Default::default();
        macro_rules! draw {
            () => {
                |ctx, p| window.pick_texture(ctx, p, &mut world, &images)
            };
        }
        picker.settle(draw!());
        world.inventory.background_idle = true;
        world.adopt_my_lights_items();
        let item = |world: &World| {
            let light = &world.my_lights.lights.lights[0];
            light.spot.as_ref().or(light.kept_spot.as_ref()).expect("a spot").texture_item
        };
        assert_eq!(item(&world), Some(ITEM));
        picker.click("Blinds, a copy", draw!());
        world.my_lights.lights.lights[0].set_spot(false);
        picker.click(aurora_i18n::tr!("common-cancel"), draw!());
        assert_eq!(item(&world), None);
        world.adopt_my_lights_items();
        assert_eq!(item(&world), Some(ITEM));
    }

    /// Over the full-frame photo view there is no button to Preferences, which
    /// is not drawn there, and Escape is the window's only while it asks.
    #[test]
    fn over_the_photo_view_preferences_are_left_out_and_a_question_holds_escape() {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        let key = MyLight::default();
        let key_id = key.id;
        world.my_lights.lights.lights = vec![key];
        let p = crate::theme::Theme::default().palette();
        let camera = CameraSpot {
            eye: Vec3::ZERO,
            focus: None,
        };
        let mut frames = crate::ui::widgets::elide_tests::Frames::new();
        let mut window = MyLightsUi::default();
        let mut held = false;
        let mut draw = |window: &mut MyLightsUi, world: &mut World, held: &mut bool| {
            let mut texts = Vec::new();
            for _ in 0..30 {
                texts = frames.run(Vec::new(), |ui| {
                    window.show(ui.ctx(), &p, world, &mut true, &camera, &Default::default(), 8);
                    *held = window.holds_escape(ui.ctx());
                });
            }
            texts.into_iter().map(|t| t.source).collect::<Vec<_>>()
        };
        let preferences = aurora_i18n::tr!("my-lights-light-preferences");
        let shows = |texts: &[String]| texts.iter().any(|t| t.contains(preferences));

        let texts = draw(&mut window, &mut world, &mut held);
        assert!(shows(&texts), "{texts:?}");
        assert!(!held);

        window.over_viewfinder = true;
        let texts = draw(&mut window, &mut world, &mut held);
        assert!(!shows(&texts), "{texts:?}");
        assert!(!held);

        window.confirm = Some(Confirm::Delete(key_id));
        draw(&mut window, &mut world, &mut held);
        assert!(held);

        window.confirm = None;
        draw(&mut window, &mut world, &mut held);
        assert!(!held);
    }

    /// Escape pressed in a window popped out of the viewer is heard once,
    /// and not by what is opened later.
    #[test]
    fn an_escape_from_outside_is_heard_once() {
        let mut frames = crate::ui::widgets::elide_tests::Frames::new();
        let mut window = MyLightsUi::default();
        let mut ctx = None;
        frames.run(Vec::new(), |ui| ctx = Some(ui.ctx().clone()));
        let ctx = ctx.expect("a context");
        let mut heard = |window: &mut MyLightsUi| {
            let mut heard = false;
            frames.run(Vec::new(), |ui| heard = window.escape_from_outside(ui.ctx()));
            heard
        };
        assert!(!heard(&mut window));
        window.escape_unheard(&ctx);
        assert!(heard(&mut window));
        assert!(!heard(&mut window));
        window.escape_unheard(&ctx);
        let mut other = MyLightsUi::default();
        for _ in 0..3 {
            heard(&mut other);
        }
        assert!(!heard(&mut window), "too late");
    }

    /// One press of Escape does one thing: what closed a menu or a question
    /// of the photo mode leaves the light being edited alone; the next ends it.
    #[test]
    fn an_escape_taken_elsewhere_does_not_end_the_edit_of_a_light() {
        let press = || {
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        let mut frames = crate::ui::widgets::elide_tests::Frames::new();
        let mut window = MyLightsUi::default();
        let mut ctx = None;
        frames.run(Vec::new(), |ui| ctx = Some(ui.ctx().clone()));
        let ctx = ctx.expect("a context");
        let mut heard = |window: &MyLightsUi, events| {
            let mut heard = false;
            frames.run(events, |ui| heard |= window.escape_pressed(ui.ctx()));
            heard
        };
        assert!(heard(&window, press()));
        window.escape_taken(&ctx, true);
        assert!(!heard(&window, press()), "taken by a menu");
        for _ in 0..3 {
            assert!(!heard(&window, Vec::new()));
        }
        assert!(heard(&window, press()), "the next press");
        window.escape_taken(&ctx, false);
        assert!(heard(&window, press()), "My Lights' own turn");
    }

    #[test]
    fn worn_lights_head_the_list_then_those_here_then_those_away() {
        let fixed = Placement::Fixed {
            region: 0,
            region_name: "Plaza".into(),
            grid: "agni".into(),
            base: [0.0; 3],
            offset: [0.0; 3],
        };
        let worn = Placement::default();
        let mut rows = [
            (&fixed, true, "away"),
            (&fixed, false, "here"),
            (&worn, false, "worn"),
            (&worn, false, "worn 2"),
        ];
        rows.sort_by_key(|(placement, away, _)| list_rank(placement, *away));
        assert_eq!(rows.map(|r| r.2), ["worn", "worn 2", "here", "away"]);
    }

    #[test]
    fn a_row_reads_the_lights_kind_before_its_name() {
        let mut light = MyLight {
            name: "Key".into(),
            ..MyLight::default()
        };
        light.spot = None;
        assert_eq!(row_label(&light), aurora_i18n::tr!("my-lights-row-worn-omni", name = "Key"));
        light.spot = Some(my_lights::Spot::default());
        assert_eq!(row_label(&light), aurora_i18n::tr!("my-lights-row-worn-spot", name = "Key"));
        assert!(row_label(&light).ends_with("Key"));
    }

    #[test]
    fn the_lights_past_the_frames_limit_are_dimmed_lit_or_not() {
        // (away, lit), in the list's order
        let rows = [
            (false, true),
            (false, false),
            (false, true),
            (false, true),
            (true, true),
            (false, false),
        ];
        // two drawn: the first two lit; the off one between them is not past
        assert_eq!(beyond_cap(&rows, 2), [false, false, false, true, false, true]);
        assert_eq!(beyond_cap(&rows, 8), [false; 6]);
        // none drawn: every light here is past the limit, none away
        assert_eq!(beyond_cap(&rows, 0), [true, true, true, true, false, true]);
    }

    #[test]
    fn the_list_fills_the_left_column_first() {
        assert_eq!(list_split(0), 0);
        assert_eq!(list_split(1), 1);
        assert_eq!(list_split(3), 2);
        assert_eq!(list_split(4), 2);
    }

    #[test]
    fn the_intensity_slider_gives_negative_light_a_fifth_and_a_prim_lights_range_half_the_rest() {
        assert_eq!(intensity_travel(MIN_INTENSITY), 0.0);
        assert_eq!(intensity_travel(-99.0), 0.0);
        assert!((intensity_travel(0.0) - 0.2).abs() < 1e-6);
        assert!((intensity_travel(1.0) - 0.6).abs() < 1e-6);
        assert_eq!(intensity_travel(MAX_INTENSITY), 1.0);
        assert_eq!(intensity_travel(99.0), 1.0);
        assert_eq!((intensity_at(0.0), intensity_at(1.0)), (MIN_INTENSITY, MAX_INTENSITY));
        for i in [-1.0, -0.75, -0.3, 0.0, 0.25, 0.6, 1.0, 2.5, 4.0] {
            assert!((intensity_at(intensity_travel(i)) - i).abs() < 1e-5, "{i}");
        }
    }

    #[test]
    fn colours_go_to_the_swatch_and_back() {
        assert_eq!(srgb_bytes([1.0, 0.5, 0.0]), [255, 128, 0, 255]);
        let back = srgb_floats([255, 128, 0, 255]);
        assert!((back[1] - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(srgb_bytes([2.0, -1.0, f32::NAN]), [255, 0, 0, 255]);
    }
}
