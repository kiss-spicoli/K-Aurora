// Original copyright notices of the code this file ports or follows, from the
// AyaneStorm and KStorm viewer sources (indra/, both built on Firestorm):
//   newview/asfloatermylights.cpp (ASFloaterMyLights::renderAllLightBeacons)
//     no copyright line in its header: written by chanayane (AyaneStorm),
//     extended by Kissmy Spicoli (KStorm)
//     no licence in its header: originally the sources' LICENSE (LGPL 2.1)
// and from the Second Life viewer and Firestorm sources (indra/):
//   newview/llmanipscale.cpp, newview/llmanipscale.h
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from December 2026 on (dates in the Git history). LGPL 2.1
// code is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! My Lights in the world: a beacon on each lit light, which a click
//! selects in the window and a right click offers to edit; and the
//! handles of the light being edited, the build tools' own: arrows and
//! planes move it, rings turn its spot (Ctrl held), stretch handles set
//! its reach and its cone (Ctrl + Shift held), as LLManipTranslate,
//! LLManipRotate and LLManipScale do for an object.
//!
//! The handles write the light's own values, which the window's sliders
//! show as they move: a follow light's distance, height and azimuth around
//! its joint, in that joint's axes; a fixed light's offsets, its base
//! taking what goes past ±10 m; a spot's aim offsets when it follows a
//! joint, its heading and elevation when its aim is fixed; the radius, and
//! the field of view from the cone's sides. Escape during a drag puts the
//! light back, and Escape otherwise ends the edit. Nothing is sent to the
//! grid: the lights are this viewer's only.

use super::{Confirm, MyLightsUi};
use crate::build::draw::light_radius_circles;
use crate::build::geom::nearest_on_line;
use crate::ik_edit::gizmo::{self as handles, Geometry, Tool};
use crate::scene::lights::MyLightPose;
use crate::theme::Palette;
use crate::ui::hud::Projector;
use crate::ui::{menu, widgets};
use crate::world::World;
use crate::world::my_lights::{self, MyLight, MyLights, Placement};
use egui::{Align2, Color32, Id, Sense, Stroke, Vec2};
use glam::{Mat4, Quat, Vec3};
use uuid::Uuid;

/// A beacon's dot (points) and the area a click on it takes.
const DOT: f32 = 5.0;
const PICK: f32 = 22.0;
/// A stretch handle's box and its pick radius (LLManipScale's 14 pt).
const BOX: f32 = 10.0;
const BOX_PICK: f32 = 14.0;
/// KStorm's beacon arm along a spot's beam: 0.4 m, and 1 m more for each
/// 20 m of radius × intensity.
fn aim_length(light: &MyLight) -> f32 {
    0.4 + light.radius * light.intensity.abs() / 20.0
}

/// The edit tool chosen in the window; Ctrl and Ctrl + Shift choose the
/// rotation and the stretch for as long as they are held, as for objects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LightTool {
    #[default]
    Move,
    Rotate,
    Stretch,
}

/// The light and its pose where a handle drag began: Escape puts it back,
/// and each frame of the drag starts from it.
#[derive(Clone)]
pub(super) struct DragStart {
    light: MyLight,
    position: Vec3,
    forward: Vec3,
    basis: Quat,
    /// The corner of the region all of it is measured from.
    origin: Option<(u32, u32)>,
}

/// A stretch handle.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stretch {
    /// Along a direction from the light: the radius.
    Reach(Vec3),
    /// A side of the spot's cone, at its tip: the field of view.
    Side(Vec3),
}

#[derive(Clone)]
pub(super) struct StretchDrag {
    handle: Stretch,
    /// Where along the handle's line the pointer took it (m): the light
    /// changes by the way the pointer goes from there, not by the press.
    grab: Option<f32>,
}

/// A very wide cone keeps its side handles near: at most this many times its
/// reach from its axis.
const SIDE_MAX: f32 = 3.0;

/// The half width of `spot`'s cone at `radius` metres, and where its side
/// handles are drawn.
fn cone_half(radius: f32, spot: &my_lights::Spot) -> (f32, f32) {
    let half = radius * (spot.fov * 0.5).tan();
    (half, half.min(radius * SIDE_MAX))
}

fn light_color(light: &MyLight) -> Color32 {
    // a beacon takes its light's own colour, as KStorm's does
    let [r, g, b, _] = super::srgb_bytes(light.color);
    Color32::from_rgb(r, g, b)
}

fn beacon_id(id: Uuid) -> Id {
    Id::unique(("my_light_beacon", id))
}

fn edge_id(id: Uuid) -> Id {
    Id::unique(("my_light_edge", id))
}

/// How far from the screen's sides an edge marker sits (points).
const EDGE_INSET: f32 = 28.0;

/// The first word of a light's name, which captions its edge marker (the
/// whole name when it has none, so a one-word name is unchanged).
fn first_word(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
}

/// The marker of a light off screen or behind the camera: where it sits on
/// the screen's edge, `inset` points in, and the direction it points
/// (screen space, y down); none while the light is on screen. Aurora's
/// own: KStorm draws beacons on screen only.
pub fn edge_marker(view_proj: Mat4, at: Vec3, screen: egui::Rect, inset: f32) -> Option<(egui::Pos2, Vec2)> {
    let c = view_proj * at.extend(1.0);
    if c.w > 0.05 && (c.x / c.w).abs() <= 1.0 && (c.y / c.w).abs() <= 1.0 {
        return None;
    }
    // the clip coordinates before the divide keep the light's true side,
    // even behind the camera, where dividing by a negative w mirrors it
    let half = screen.size() * 0.5;
    let mut dir = Vec2::new(c.x * half.x, -c.y * half.y);
    if dir.length_sq() < 1e-6 {
        // straight behind: point down, where turning round starts
        dir = Vec2::new(0.0, 1.0);
    }
    let room = (half - Vec2::splat(inset)).max(Vec2::ZERO);
    let k = (room.x / dir.x.abs().max(1e-6)).min(room.y / dir.y.abs().max(1e-6));
    Some((screen.center() + dir * k, dir.normalized()))
}

fn handles_id() -> Id {
    Id::unique("my_light_handles")
}

/// A placement switch asked for in the window: the light keeps its place,
/// which only the scene knows.
#[derive(Debug, Clone, PartialEq)]
pub enum Switch {
    ToFollow(Uuid),
    ToFixed {
        id: Uuid,
        region: u64,
        region_name: String,
        grid: String,
        origin: (u32, u32),
        /// Where a light not placed now goes: the camera's focus.
        fallback: Vec3,
    },
}

/// Carry out `switch` with the lights' places now (`poses`, every light's,
/// lit or not) and our avatar's joints (`joints`: name, position,
/// rotation): the light stays where it is, with its colour, intensity,
/// reach and spot.
pub fn apply_switch(world: &mut World, switch: Switch, poses: &[MyLightPose], joints: &[(&str, Vec3, Quat)]) {
    let lights = &mut world.my_lights.lights.lights;
    let id = match &switch {
        Switch::ToFollow(id) | Switch::ToFixed { id, .. } => *id,
    };
    let Some(n) = lights.iter().position(|l| l.id == id) else {
        return;
    };
    let at = poses.iter().find(|pose| pose.index == n).map(|pose| pose.position);
    let light = &mut lights[n];
    match switch {
        Switch::ToFollow(_) => light.make_follow(at, joints),
        Switch::ToFixed {
            region,
            region_name,
            grid,
            origin,
            fallback,
            ..
        } => light.make_fixed(region, &region_name, &grid, origin, at.unwrap_or(fallback)),
    }
}

/// How the interface stands for the lights in the world this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    /// Alt+Shift+U, or the UI rendering feature off (Ctrl+Alt+F1).
    pub interface_hidden: bool,
    /// The My Lights window reduced to its title bar.
    pub minimized: bool,
}

impl View {
    /// Whether every light's beacon (with its edge marker) and the edited
    /// light's handles are drawn, for the set's Show beacons and a light
    /// `editing`. The window open or not makes no difference to the beacons:
    /// the switch says what is seen.
    pub fn shows(self, show_beacons: bool, editing: bool) -> (bool, bool) {
        if self.interface_hidden {
            return (false, false);
        }
        (show_beacons, editing && !self.minimized)
    }
}

/// The poses of the lights whose beacon is drawn: all of them (`every`), or
/// the one with its handles (`handled`) alone.
fn with_beacon(poses: &[MyLightPose], set: &MyLights, every: bool, handled: Option<Uuid>) -> Vec<MyLightPose> {
    let of = |pose: &MyLightPose| set.lights.get(pose.index).map(|light| light.id);
    let drawn = |pose: &&MyLightPose| every || handled.is_some() && of(pose) == handled;
    poses.iter().filter(drawn).copied().collect()
}

impl MyLightsUi {
    /// The lights in the world: beacons while the set's "Show beacons" is
    /// on; the handles of the edited light, and its beacon with them
    /// whatever the switch says. `poses` are the lit lights' (`Scene::my_light_poses`).
    /// Nothing while the interface is hidden (Alt+Shift+U, or the UI
    /// rendering feature off), as Firestorm draws no beacon then
    /// (LLViewerWindow::setUIVisibility); the window minimized counts as
    /// closed and hides the handles. Either way the edited light stays
    /// edited, its handles back with the interface or the window.
    #[allow(clippy::too_many_arguments)]
    pub fn world(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        proj: &Projector,
        eye: Vec3,
        world: &mut World,
        poses: &[MyLightPose],
        open: &mut bool,
        view: View,
    ) {
        let set = &world.my_lights.lights;
        if self.editing.is_some_and(|id| !set.lights.iter().any(|l| l.id == id)) {
            self.stop_editing();
        }
        if !set.master {
            self.stop_editing();
            return;
        }
        let (beacons, handles) = view.shows(set.beacons, self.editing.is_some());
        let shown = with_beacon(poses, set, beacons, self.editing.filter(|_| handles));
        if shown.is_empty() && !handles {
            return;
        }
        let painter = crate::ui::hud::world_painter(ctx);
        for pose in &shown {
            let Some(light) = set.lights.get(pose.index) else {
                continue;
            };
            let Some((at, _)) = proj.project(pose.position) else {
                continue;
            };
            let color = light_color(light);
            let lit = light.lit();
            if lit
                && let Some(rotation) = pose.rotation
                && let Some((tip, _)) = proj.project(pose.position + rotation * Vec3::NEG_Z * aim_length(light))
            {
                painter.line_segment([at, tip], Stroke::new(2.0, color));
            }
            let chosen = self.selected == Some(light.id);
            if chosen {
                painter.circle_stroke(at, DOT + 4.0, Stroke::new(2.0, p.violet_light));
            }
            if lit {
                painter.circle_filled(at, DOT, color);
                painter.circle_stroke(at, DOT, Stroke::new(1.0, p.bar));
            } else {
                // a light switched off: a ring where it is, to find it again
                painter.circle_stroke(at, DOT, Stroke::new(2.0, color.gamma_multiply(0.6)));
            }
        }
        // the lights off screen: a marker on the edge, toward each, with its
        // name and distance; a click brings the camera to it
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(proj.width, proj.height) / proj.ppp);
        let mut action = None;
        for pose in &shown {
            let Some(light) = world.my_lights.lights.lights.get(pose.index) else {
                continue;
            };
            let Some((at, dir)) = edge_marker(proj.view_proj, pose.position, screen, EDGE_INSET) else {
                continue;
            };
            let color = light_color(light);
            let side = Vec2::new(-dir.y, dir.x);
            let tip = at + dir * 9.0;
            painter.add(egui::Shape::convex_polygon(
                vec![tip, at - dir * 3.0 + side * 6.0, at - dir * 3.0 - side * 6.0],
                if light.lit() { color } else { color.gamma_multiply(0.6) },
                Stroke::new(1.0, p.bar),
            ));
            if self.selected == Some(light.id) {
                painter.circle_stroke(at, 12.0, Stroke::new(2.0, p.violet_light));
            }
            let metres = pose.position.distance(eye);
            let label = aurora_i18n::tr!(
                "my-lights-edge-label",
                name = first_word(&light.name),
                metres = f64::from(metres.round())
            );
            // the label sits inward of the arrow, never off the screen
            let anchor = if dir.x.abs() > dir.y.abs() {
                if dir.x > 0.0 { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER }
            } else if dir.y > 0.0 {
                Align2::CENTER_BOTTOM
            } else {
                Align2::CENTER_TOP
            };
            painter.text(at - dir * 14.0, anchor, label, egui::FontId::proportional(12.0), p.ink);
            let id = light.id;
            widgets::solid_background(ctx, edge_id(id));
            let response = egui::Area::new(edge_id(id))
                .order(egui::Order::Background)
                .pivot(Align2::CENTER_CENTER)
                .fixed_pos(at)
                .constrain(false)
                .show(ctx, |ui| ui.allocate_response(Vec2::splat(PICK), Sense::click()))
                .inner;
            if response.on_hover_text(aurora_i18n::tr!("my-lights-edge-help")).clicked() {
                action = Some(BeaconAction::LookAt(id));
            }
        }
        // the clicks: a beacon's own, never a walk to where it is
        for pose in &shown {
            let Some(light) = world.my_lights.lights.lights.get(pose.index) else {
                continue;
            };
            let Some((at, _)) = proj.project(pose.position).filter(|(at, _)| screen.contains(*at)) else {
                continue;
            };
            let (id, lit, name) = (light.id, light.on, light.name.clone());
            widgets::solid_background(ctx, beacon_id(id));
            let response = egui::Area::new(beacon_id(id))
                .order(egui::Order::Background)
                .pivot(Align2::CENTER_CENTER)
                .fixed_pos(at)
                .constrain(false)
                .show(ctx, |ui| ui.allocate_response(Vec2::splat(PICK), Sense::click()))
                .inner;
            if response.clicked() {
                action = Some(BeaconAction::Select(id));
            }
            let editing = self.editing == Some(id);
            response.on_hover_text(name).context_menu(|ui| {
                if menu::check(ui, p, "bulb-filled", aurora_i18n::tr!("my-lights-on"), lit, true) {
                    action = Some(BeaconAction::Toggle(id));
                }
                let edit = if editing {
                    aurora_i18n::tr!("my-lights-stop-editing")
                } else {
                    aurora_i18n::tr!("my-lights-edit")
                };
                if menu::item(ui, p, "pencil-filled", edit) {
                    action = Some(if editing {
                        BeaconAction::StopEditing
                    } else {
                        BeaconAction::Edit(id)
                    });
                }
                if menu::item(ui, p, "eye-filled", aurora_i18n::tr!("my-lights-look-at")) {
                    action = Some(BeaconAction::LookAt(id));
                }
                if menu::item(ui, p, "trash-filled", aurora_i18n::tr!("my-lights-delete-ellipsis")) {
                    action = Some(BeaconAction::Delete(id));
                }
                menu::separator(ui, p);
                if menu::item(ui, p, "bulb-filled", aurora_i18n::tr!("my-lights-open-window")) {
                    action = Some(BeaconAction::Open(id));
                }
            });
        }
        match action {
            // a second click on the selected light switches it on or off
            Some(BeaconAction::Select(id)) if self.selected == Some(id) => {
                if let Some(light) = world.my_lights.lights.lights.iter_mut().find(|l| l.id == id) {
                    light.on = !light.on;
                }
            }
            Some(BeaconAction::Select(id)) => {
                self.selected = Some(id);
                if self.editing.is_some() {
                    self.edit(id);
                }
            }
            Some(BeaconAction::Edit(id)) => self.edit(id),
            Some(BeaconAction::LookAt(id)) => {
                self.selected = Some(id);
                self.look_at = Some(id);
            }
            Some(BeaconAction::StopEditing) => self.stop_editing(),
            Some(BeaconAction::Toggle(id)) => {
                if let Some(light) = world.my_lights.lights.lights.iter_mut().find(|l| l.id == id) {
                    light.on = !light.on;
                }
            }
            Some(BeaconAction::Delete(id)) => {
                self.selected = Some(id);
                *open = true;
                self.confirm = Some(Confirm::Delete(id));
            }
            // opened, or brought to the front when it is open behind others
            Some(BeaconAction::Open(id)) => {
                self.selected = Some(id);
                widgets::show_floater(ctx, super::WINDOW, open);
            }
            None => {}
        }
        if handles {
            self.handles(ctx, p, proj, world, poses);
        }
    }

    /// Edits a light with the handles, and selects it in the window.
    pub fn edit(&mut self, id: Uuid) {
        if self.editing != Some(id) {
            self.stop_editing();
        }
        self.selected = Some(id);
        self.editing = Some(id);
    }

    pub fn stop_editing(&mut self) {
        self.editing = None;
        self.gizmo.cancel();
        self.drag_start = None;
        self.stretch = None;
    }

    /// The tool in use: the window's, or the one the held keys choose
    /// (Ctrl: rotate; Ctrl + Shift: stretch), as the build tools do.
    fn tool_now(&self, ctx: &egui::Context) -> LightTool {
        let (command, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        match (command, shift) {
            (true, true) => LightTool::Stretch,
            (true, false) => LightTool::Rotate,
            _ => self.tool,
        }
    }

    fn handles(&mut self, ctx: &egui::Context, p: &Palette, proj: &Projector, world: &mut World, poses: &[MyLightPose]) {
        let Some(id) = self.editing else {
            return;
        };
        let origin = world.main_origin();
        let lights = &mut world.my_lights.lights.lights;
        let Some(pose) = poses.iter().find(|pose| lights.get(pose.index).is_some_and(|l| l.id == id)) else {
            // off, or away: nothing to hold
            self.gizmo.cancel();
            self.stretch = None;
            return;
        };
        let Some(light) = lights.get_mut(pose.index) else {
            return;
        };
        self.takes_escape(ctx);
        // (one from outside answers a question first, as this window's would)
        let escape = self.escape_pressed(ctx) || self.confirm.is_none() && self.escape_from_outside(ctx);
        let dragging = self.gizmo.dragging() || self.stretch.is_some();
        if escape {
            if dragging {
                if let Some(start) = self.drag_start.take() {
                    *light = start.light;
                }
                self.gizmo.cancel();
                self.stretch = None;
            } else {
                self.stop_editing();
            }
            return;
        }
        // we came into another region: every place is measured from there now,
        // and the drag ends with the light where it is
        if self.drag_start.as_ref().is_some_and(|start| start.origin != origin) {
            self.gizmo.cancel();
            self.stretch = None;
            self.drag_start = None;
            return;
        }
        let tool = match &self.stretch {
            Some(_) => LightTool::Stretch,
            None if self.gizmo.dragging() => match self.gizmo.dragging_tool() {
                Some(Tool::Rotate) => LightTool::Rotate,
                _ => LightTool::Move,
            },
            None => self.tool_now(ctx),
        };
        let owns = match tool {
            LightTool::Move | LightTool::Rotate => self.gizmo_handles(ctx, p, proj, light, pose, tool),
            LightTool::Stretch => self.stretch_handles(ctx, p, proj, light, pose),
        };
        if let Some(start) = &mut self.drag_start {
            start.origin = origin;
        }
        if !self.gizmo.dragging() && self.stretch.is_none() {
            self.drag_start = None;
        }
        if owns && let Some(at) = ctx.input(|i| i.pointer.hover_pos()) {
            // the press is the handles', never a walk nor a pick in the world
            widgets::solid_background(ctx, handles_id());
            egui::Area::new(handles_id())
                .order(egui::Order::Background)
                .pivot(Align2::CENTER_CENTER)
                .fixed_pos(at)
                .constrain(false)
                .show(ctx, |ui| ui.allocate_response(Vec2::splat(24.0), Sense::click_and_drag()));
        }
    }

    /// Move and rotate through the build tools' arrows, planes and rings
    /// (`ik_edit::gizmo`). A follow light moves in its joint's axes, a
    /// fixed one in the world's; a spot turns about the world's up and its
    /// own level side.
    fn gizmo_handles(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        proj: &Projector,
        light: &mut MyLight,
        pose: &MyLightPose,
        tool: LightTool,
    ) -> bool {
        let forward = pose.rotation.map(|r| r * Vec3::NEG_Z);
        let (gizmo_tool, basis) = match (tool, forward) {
            (LightTool::Rotate, Some(f)) => (Tool::Rotate, Quat::from_rotation_z(f.y.atan2(f.x))),
            // a light without a spot has nothing to turn
            (LightTool::Rotate, None) => return false,
            _ => (Tool::Move, pose.follow.map_or(Quat::IDENTITY, |(_, turn)| turn)),
        };
        let Some(geometry) = Geometry::new(proj, pose.position, basis, gizmo_tool) else {
            return false;
        };
        let was = self.gizmo.dragging();
        let (owns, change) = self.gizmo.show(
            ctx,
            p,
            geometry,
            handles::Pose {
                position: pose.position,
                rotation: basis,
            },
            true,
            handles::DEFAULT_SENSITIVITY,
        );
        if self.gizmo.dragging() && !was {
            self.drag_start = Some(DragStart {
                light: light.clone(),
                position: pose.position,
                forward: forward.unwrap_or(Vec3::NEG_Z),
                basis,
                origin: None,
            });
        }
        if let (Some((moved, kind)), Some(start)) = (change, &self.drag_start) {
            match kind {
                Tool::Move => move_light(light, start, pose, moved.position - start.position),
                Tool::Rotate => {
                    let turn = (moved.rotation * start.basis.inverse()).normalize();
                    aim_light(light, start, pose, turn * start.forward);
                }
            }
        }
        owns
    }

    /// LLManipScale's handles, for a light: on a point light, six boxes on
    /// its sphere, each setting the radius; on a spot, one at the beam's
    /// end for the radius and four on the cone's sides for its width.
    fn stretch_handles(&mut self, ctx: &egui::Context, p: &Palette, proj: &Projector, light: &mut MyLight, pose: &MyLightPose) -> bool {
        let Some(cam) = handles::camera(proj) else {
            return false;
        };
        let boxes = stretch_boxes(light, pose);
        let painter = crate::ui::hud::world_painter(ctx);
        // the reach and the cone
        let shape = Stroke::new(1.0, p.violet_light.gamma_multiply(0.7));
        let segment = |a: Vec3, b: Vec3| {
            if let (Some((a, _)), Some((b, _))) = (proj.project(a), proj.project(b)) {
                painter.line_segment([a, b], shape);
            }
        };
        match pose.rotation {
            None => light_radius_circles(pose.position, light.radius).for_each(|[a, b]| segment(a, b)),
            Some(_) => {
                for (_, at) in boxes.iter().filter(|(h, _)| matches!(h, Stretch::Side(_))) {
                    segment(pose.position, *at);
                }
                let corners: Vec<Vec3> = boxes.iter().filter(|(h, _)| matches!(h, Stretch::Side(_))).map(|b| b.1).collect();
                for (i, a) in corners.iter().enumerate() {
                    segment(*a, corners[(i + 1) % corners.len()]);
                }
            }
        }
        let (pointer, pressed, down) = ctx.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.pointer.primary_down()));
        let over_world = pointer.is_some_and(|at| ctx.layer_id_at(at).is_none_or(|l| l.order <= egui::Order::Background));
        let hover = pointer.filter(|_| over_world && self.stretch.is_none()).and_then(|at| {
            boxes
                .iter()
                .filter_map(|(h, w)| proj.project(*w).map(|(s, _)| (*h, s.distance(at))))
                .filter(|(_, d)| *d <= BOX_PICK)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(h, _)| h)
        });
        if pressed && let Some(handle) = hover {
            self.stretch = Some(StretchDrag { handle, grab: None });
            self.drag_start = Some(DragStart {
                light: light.clone(),
                position: pose.position,
                forward: pose.rotation.map_or(Vec3::NEG_Z, |r| r * Vec3::NEG_Z),
                basis: Quat::IDENTITY,
                origin: None,
            });
        }
        let active = self.stretch.as_ref().map(|s| s.handle);
        for (handle, at) in &boxes {
            if let Some((s, _)) = proj.project(*at) {
                let lit = Some(*handle) == active || Some(*handle) == hover;
                let fill = if lit { p.violet_light } else { p.ink };
                let rect = egui::Rect::from_center_size(s, Vec2::splat(BOX));
                painter.rect_filled(rect, ctx.global_style().visuals.widgets.inactive.corner_radius, fill);
                painter.rect_stroke(
                    rect,
                    ctx.global_style().visuals.widgets.inactive.corner_radius,
                    Stroke::new(1.0, p.bar),
                    egui::StrokeKind::Outside,
                );
            }
        }
        if let (Some(drag), Some(at), Some(start)) = (&mut self.stretch, pointer, &self.drag_start) {
            let (o, d) = cam.ray(at.x * cam.ppp, at.y * cam.ppp);
            let (from, dir) = match drag.handle {
                Stretch::Reach(dir) => (start.position, dir),
                Stretch::Side(dir) => (start.position + start.forward * start.light.radius, dir),
            };
            if let Some(t) = nearest_on_line(o, d, from, from + dir) {
                stretch(light, &start.light, drag.handle, t - *drag.grab.get_or_insert(t));
            }
            if !down {
                self.stretch = None;
            }
        }
        let owns = hover.is_some() || self.stretch.is_some();
        if owns {
            ctx.set_cursor_icon(if down { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        owns
    }
}

enum BeaconAction {
    Select(Uuid),
    LookAt(Uuid),
    Edit(Uuid),
    StopEditing,
    Toggle(Uuid),
    Delete(Uuid),
    Open(Uuid),
}

/// The light with `handle` pulled `by` metres outward from where the drag
/// began (`start`): nothing changes before the pointer moves. A side handle
/// drawn nearer than its cone is wide moves the width in proportion.
fn stretch(light: &mut MyLight, start: &MyLight, handle: Stretch, by: f32) {
    if by == 0.0 {
        light.radius = start.radius;
        light.spot.clone_from(&start.spot);
        return;
    }
    match handle {
        Stretch::Reach(_) => light.radius = (start.radius + by).clamp(0.1, 20.0),
        Stretch::Side(_) => {
            if let (Some(spot), Some(from)) = (light.spot.as_mut(), &start.spot) {
                let (half, drawn) = cone_half(start.radius, from);
                let scale = if drawn > 1e-4 { half / drawn } else { 1.0 };
                spot.fov = my_lights::fov_from(start.radius, (drawn + by).max(0.0) * scale);
            }
        }
    }
}

/// The stretch handles of a light where it is now, with where each sits.
fn stretch_boxes(light: &MyLight, pose: &MyLightPose) -> Vec<(Stretch, Vec3)> {
    let at = pose.position;
    match (pose.rotation, light.spot.as_ref()) {
        (Some(rotation), Some(spot)) => {
            let forward = rotation * Vec3::NEG_Z;
            let tip = at + forward * light.radius;
            let (_, half) = cone_half(light.radius, spot);
            let mut boxes = vec![(Stretch::Reach(forward), tip)];
            for side in [
                rotation * Vec3::X,
                rotation * Vec3::Y,
                rotation * Vec3::NEG_X,
                rotation * Vec3::NEG_Y,
            ] {
                boxes.push((Stretch::Side(side), tip + side * half));
            }
            boxes
        }
        _ => [Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Y, Vec3::NEG_Z]
            .into_iter()
            .map(|axis| (Stretch::Reach(axis), at + axis * light.radius))
            .collect(),
    }
}

/// The light moved by `delta` from where the drag began: a follow light's
/// distance, height and azimuth around its joint, a fixed light's offset
/// and base.
fn move_light(light: &mut MyLight, start: &DragStart, pose: &MyLightPose, delta: Vec3) {
    let to = start.position + delta;
    match (&mut light.placement, &start.light.placement) {
        (
            Placement::Follow {
                distance, height, azimuth, ..
            },
            Placement::Follow { .. },
        ) => {
            if let Some((joint, turn)) = pose.follow {
                (*distance, *height, *azimuth) = my_lights::follow_from(joint, turn, to);
            }
        }
        (Placement::Fixed { base, offset, .. }, Placement::Fixed { base: b0, offset: o0, .. }) => {
            (*base, *offset) = my_lights::fixed_moved(*b0, *o0, delta);
        }
        _ => {}
    }
}

/// The spot turned to point along `forward`: its heading and elevation
/// when its aim is fixed, else its aim offsets from the joint it follows.
fn aim_light(light: &mut MyLight, start: &DragStart, pose: &MyLightPose, forward: Vec3) {
    let fixed = start.light.fixed_aim().is_some();
    let Some(spot) = light.spot.as_mut() else {
        return;
    };
    if fixed {
        (spot.aim_heading, spot.aim_elevation) = my_lights::heading_elevation(forward);
    } else if let Some(base) = pose.aim_base {
        (spot.aim_yaw, spot.aim_pitch) = my_lights::aim_offsets(base, forward);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera at the origin looking along +X, Z up, 90 degrees across.
    fn camera() -> Mat4 {
        glam::camera::rh::proj::directx::perspective_infinite_reverse(std::f32::consts::FRAC_PI_2, 1.0, 0.1)
            * glam::camera::rh::view::look_at_mat4(Vec3::ZERO, Vec3::X, Vec3::Z)
    }

    #[test]
    fn the_hidden_interface_and_the_minimized_window_hide_the_lights_in_the_world() {
        let shown = View::default();
        let hidden = View {
            interface_hidden: true,
            minimized: false,
        };
        let minimized = View {
            interface_hidden: false,
            minimized: true,
        };
        // (show beacons, editing) -> (every beacon, handles)
        assert_eq!(shown.shows(false, false), (false, false));
        assert_eq!(shown.shows(true, false), (true, false));
        assert_eq!(shown.shows(false, true), (false, true));
        assert_eq!(shown.shows(true, true), (true, true));
        // hidden: nothing, Show beacons and an edit included
        assert_eq!(hidden.shows(true, true), (false, false));
        // minimized: without the handles
        assert_eq!(minimized.shows(false, true), (false, false));
        assert_eq!(minimized.shows(true, true), (true, false));
    }

    /// Show beacons off leaves no beacon but the edited light's.
    #[test]
    fn show_beacons_off_leaves_only_the_edited_light_its_beacon() {
        let set = MyLights {
            lights: vec![MyLight::default(), MyLight::default(), MyLight::default()],
            ..MyLights::default()
        };
        let poses = [0, 1, 2].map(|index| MyLightPose {
            index,
            position: Vec3::ZERO,
            follow: None,
            rotation: None,
            aim_base: None,
        });
        let drawn = |every, handled| -> Vec<usize> { with_beacon(&poses, &set, every, handled).iter().map(|pose| pose.index).collect() };
        assert_eq!(drawn(false, None), [0usize; 0]);
        assert_eq!(drawn(false, Some(set.lights[1].id)), [1]);
        assert_eq!(drawn(true, None), [0, 1, 2]);
        assert_eq!(drawn(true, Some(set.lights[1].id)), [0, 1, 2]);
    }

    #[test]
    fn an_edge_marker_is_captioned_with_the_first_word_of_the_name() {
        assert_eq!(first_word("Key light left"), "Key");
        assert_eq!(first_word("  Rim"), "Rim");
        assert_eq!(first_word("Fill"), "Fill");
        assert_eq!(first_word(""), "");
    }

    #[test]
    fn a_light_off_screen_has_a_marker_on_the_edge_toward_it() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(800.0, 800.0));
        // in front: no marker
        assert_eq!(edge_marker(camera(), Vec3::new(50.0, 0.0, 0.0), screen, 28.0), None);
        // far to the left: on the left edge, pointing left
        let (at, dir) = edge_marker(camera(), Vec3::new(10.0, 40.0, 0.0), screen, 28.0).expect("a marker");
        assert!((at.x - 28.0).abs() < 0.5 && (at.y - 400.0).abs() < 0.5, "{at:?}");
        assert!(dir.x < -0.99);
        // high up: on the top edge
        let (at, dir) = edge_marker(camera(), Vec3::new(10.0, 0.0, 40.0), screen, 28.0).expect("a marker");
        assert!((at.y - 28.0).abs() < 0.5 && dir.y < -0.99, "{at:?}");
        // behind and to the right: the marker is on the right, not mirrored left
        let (at, dir) = edge_marker(camera(), Vec3::new(-10.0, -5.0, 0.0), screen, 28.0).expect("a marker");
        assert!(at.x > 700.0 && dir.x > 0.9, "{at:?} {dir:?}");
        // straight behind: pointing down
        let (_, dir) = edge_marker(camera(), Vec3::new(-10.0, 0.0, 0.0), screen, 28.0).expect("a marker");
        assert!(dir.y > 0.99);
    }
    use crate::world::my_lights::Spot;

    fn pose(rotation: Option<Quat>) -> MyLightPose {
        MyLightPose {
            index: 0,
            position: Vec3::new(10.0, 10.0, 2.0),
            follow: None,
            rotation,
            aim_base: rotation,
        }
    }

    /// Its handles drawn in one frame, with the pointer's `events`.
    struct Hands {
        frames: crate::ui::widgets::elide_tests::Frames,
        ui: MyLightsUi,
        world: World,
        pose: MyLightPose,
    }

    impl Hands {
        /// `light`, 10 m before the camera, held with the stretch tool.
        fn new(light: MyLight, rotation: Option<Quat>) -> Self {
            let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
            world.main_region = Some(1000 << 32 | 1000);
            let mut ui = MyLightsUi {
                tool: LightTool::Stretch,
                ..MyLightsUi::default()
            };
            ui.edit(light.id);
            world.my_lights.lights.lights = vec![light];
            let pose = MyLightPose {
                position: Vec3::new(10.0, 0.0, 0.0),
                ..pose(rotation)
            };
            Hands {
                frames: crate::ui::widgets::elide_tests::Frames::new(),
                ui,
                world,
                pose,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let proj = Projector {
                view_proj: camera(),
                width: 900.0,
                height: 900.0,
                ppp: 1.0,
            };
            let p = crate::theme::Theme::default().palette();
            let (ui, world, pose) = (&mut self.ui, &mut self.world, self.pose);
            self.frames.run(events, |frame| ui.handles(frame.ctx(), &p, &proj, world, &[pose]));
        }

        fn light(&self) -> &MyLight {
            &self.world.my_lights.lights.lights[0]
        }

        /// Where the handle `n` is on screen.
        fn at(&self, n: usize) -> egui::Pos2 {
            let c = camera() * stretch_boxes(self.light(), &self.pose)[n].1.extend(1.0);
            egui::pos2((c.x / c.w * 0.5 + 0.5) * 900.0, (0.5 - c.y / c.w * 0.5) * 900.0)
        }
    }

    fn button(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Side handles of a cone wider than they are drawn, and boxes taken
    /// beside their middle: a press alone changes nothing.
    #[test]
    fn a_click_on_a_stretch_handle_changes_nothing_and_a_drag_does() {
        for degrees in [60f32, 160.0] {
            let spot = MyLight {
                radius: 2.0,
                spot: Some(Spot {
                    fov: degrees.to_radians(),
                    ..Spot::default()
                }),
                ..MyLight::default()
            };
            let before = spot.clone();
            // its beam points down: a side is to the camera's right
            let mut hands = Hands::new(spot, Some(Quat::IDENTITY));
            let side = (1..5).max_by(|a, b| hands.at(*a).x.total_cmp(&hands.at(*b).x)).expect("a side");
            let at = hands.at(side) + Vec2::new(4.0, 0.0);
            hands.frame(vec![egui::Event::PointerMoved(at)]);
            hands.frame(vec![button(at, true)]);
            assert!(hands.ui.stretch.is_some(), "{degrees}: the handle is held");
            hands.frame(Vec::new());
            assert_eq!(*hands.light(), before, "{degrees}");
            hands.frame(vec![egui::Event::PointerMoved(at + Vec2::new(-40.0, 0.0))]);
            let fov = |light: &MyLight| light.spot.as_ref().expect("a spot").fov;
            let narrower = fov(hands.light());
            assert!(narrower < fov(&before) - 0.05, "{degrees}: {narrower}");
            hands.frame(vec![button(at + Vec2::new(-40.0, 0.0), false)]);
            assert!(hands.ui.stretch.is_none());
            assert_eq!(fov(hands.light()), narrower);
        }
    }

    /// Walking into the next region while a handle is held: every place is
    /// measured from there from then on, and the drag ends.
    #[test]
    fn a_drag_ends_at_a_region_border_with_the_light_as_it_is() {
        let light = MyLight {
            radius: 2.0,
            ..MyLight::default()
        };
        let mut hands = Hands::new(light, None);
        let at = hands.at(2);
        hands.frame(vec![egui::Event::PointerMoved(at)]);
        hands.frame(vec![button(at, true)]);
        hands.frame(vec![egui::Event::PointerMoved(at + Vec2::new(0.0, -20.0))]);
        let dragged = hands.light().clone();
        assert!(hands.ui.stretch.is_some() && dragged.radius > 2.1, "{}", dragged.radius);
        hands.world.main_region = Some(1256 << 32 | 1000);
        hands.pose.position.y -= 256.0;
        hands.frame(vec![egui::Event::PointerMoved(at + Vec2::new(300.0, -200.0))]);
        assert_eq!(*hands.light(), dragged);
        assert!(hands.ui.stretch.is_none() && hands.ui.drag_start.is_none());
    }

    #[test]
    fn a_point_light_has_six_reach_boxes_and_a_spot_a_reach_and_four_sides() {
        let light = MyLight::default();
        let boxes = stretch_boxes(&light, &pose(None));
        assert_eq!(boxes.len(), 6);
        assert!(
            boxes
                .iter()
                .all(|(h, at)| matches!(h, Stretch::Reach(_)) && (at.distance(Vec3::new(10.0, 10.0, 2.0)) - 5.0).abs() < 1e-4)
        );
        let spot = MyLight {
            spot: Some(Spot::default()),
            ..MyLight::default()
        };
        let down = Quat::IDENTITY; // -Z: straight down
        let boxes = stretch_boxes(&spot, &pose(Some(down)));
        assert_eq!(boxes.len(), 5);
        assert!(matches!(boxes[0].0, Stretch::Reach(_)));
        assert!((boxes[0].1 - Vec3::new(10.0, 10.0, -3.0)).length() < 1e-4);
        assert!(boxes[1..].iter().all(|(h, _)| matches!(h, Stretch::Side(_))));
    }

    #[test]
    fn a_follow_light_moved_by_its_arrows_takes_new_follow_values() {
        let mut light = MyLight::default();
        let joint = (Vec3::new(5.0, 5.0, 1.0), Quat::IDENTITY);
        let pose = MyLightPose {
            index: 0,
            position: my_lights::follow_position(joint.0, joint.1, 0.5, 0.0, 0.0),
            follow: Some(joint),
            rotation: None,
            aim_base: None,
        };
        let start = DragStart {
            light: light.clone(),
            position: pose.position,
            forward: Vec3::NEG_Z,
            basis: Quat::IDENTITY,
            origin: None,
        };
        // half a metre further forward and 0.3 up: distance 1, height 0.3
        move_light(&mut light, &start, &pose, Vec3::new(0.5, 0.0, 0.3));
        let Placement::Follow {
            distance, height, azimuth, ..
        } = light.placement
        else {
            panic!("still a follow light");
        };
        assert!((distance - 1.0).abs() < 1e-4 && (height - 0.3).abs() < 1e-4 && azimuth.abs() < 1e-3);
    }

    #[test]
    fn a_fixed_spot_turned_by_its_rings_takes_a_heading_and_elevation() {
        let mut light = MyLight {
            placement: my_lights::fixed_at(1, "Home", "", (0, 0), Vec3::new(10.0, 10.0, 5.0)),
            spot: Some(Spot {
                aim_fixed: true,
                ..Spot::default()
            }),
            ..MyLight::default()
        };
        let start = DragStart {
            light: light.clone(),
            position: Vec3::new(10.0, 10.0, 5.0),
            forward: Vec3::NEG_Z,
            basis: Quat::IDENTITY,
            origin: None,
        };
        // toward the east, 45 degrees down
        aim_light(&mut light, &start, &pose(None), Vec3::new(1.0, 0.0, -1.0));
        let spot = light.spot.expect("a spot");
        assert!((spot.aim_heading - 90.0).abs() < 1e-3 && (spot.aim_elevation + 45.0).abs() < 1e-3);
    }
}
