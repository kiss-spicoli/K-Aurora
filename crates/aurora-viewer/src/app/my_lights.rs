//! My Lights on the app's side: its window, and the lights' beacons and
//! handles in the world, in the normal view and over the full-frame photo
//! view (the viewfinder, or the photo window's full frame).

use super::App;
use crate::theme::Palette;
use crate::ui;

impl App {
    /// Every frame, before the renderer's settings: the items of lights
    /// saved with a texture's id, and the reflections drawn again once the
    /// lights go out, as for the studio lights (`placed_update`).
    pub(super) fn my_lights_update(&mut self) {
        self.world.settle_my_lights_homes();
        self.world.adopt_my_lights_items();
        let now = self.world.my_lights_reflected();
        if std::mem::replace(&mut self.my_lights_ui.reflected, now).stale(now) {
            self.probes.refresh();
        }
    }

    /// Escape was pressed: whether My Lights' handles or question end with
    /// it, as drawn. They read it from this window's interface; a press in a
    /// window popped out never reaches that, and does what it is bound to.
    pub(super) fn my_lights_escape(&self) -> bool {
        let heard = |event: &egui::Event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                }
            )
        };
        self.my_lights_ui.holds_escape(&self.egui_ctx)
            && self
                .gfx
                .as_ref()
                .is_some_and(|g| g.egui_state.egui_input().events.iter().any(heard))
    }

    /// The lights in the world, after what the window or a beacon asked: a
    /// placement switch and "Look at" are carried out whether or not the
    /// beacons and handles are drawn (`draw`).
    pub(super) fn my_lights_world(&mut self, ctx: &egui::Context, p: &Palette, projector: &ui::hud::Projector, draw: bool) {
        let now = std::time::Instant::now();
        if let Some(switch) = self.my_lights_ui.take_switch() {
            // where every light and joint is now: a switch keeps its light's place
            let poses = self.scene.my_light_poses(&self.world, now, true);
            let agent = self.world.agent_id;
            let joints: Vec<_> = crate::world::my_lights::FOLLOW_JOINTS
                .iter()
                .filter_map(|name| {
                    self.scene
                        .joint_frame(&self.world, &agent, name, now)
                        .map(|(at, turn)| (*name, at, turn))
                })
                .collect();
            ui::my_lights::apply_switch(&mut self.world, switch, &poses, &joints);
        }
        // every light, lit or not: one switched off keeps a beacon
        let poses = self.scene.my_light_poses(&self.world, now, true);
        // Look at: the camera goes to the light, as the context menu's Zoom
        // goes to an object, the free camera too while it flies
        if let Some(id) = self.my_lights_ui.take_look_at()
            && let Some(pose) = poses
                .iter()
                .find(|pose| self.world.my_lights.lights.lights.get(pose.index).is_some_and(|l| l.id == id))
        {
            self.camera
                .look_from_near(pose.position, &mut self.world.agent, &self.settings.camera);
        }
        // (nor while RLVa holds the scene's light: nothing of them shines)
        if !draw || self.world.scene_light_held() {
            return;
        }
        self.my_lights_ui.world(
            ctx,
            p,
            projector,
            self.camera.position,
            &mut self.world,
            &poses,
            &mut self.panels.my_lights,
            ui::my_lights::View {
                interface_hidden: self.interface.hidden || self.interface.ui_off,
                minimized: ui::widgets::floater_minimized(ctx, ui::my_lights::WINDOW),
            },
        );
    }

    /// The My Lights window, and the lights saved as it changes them.
    pub(super) fn my_lights_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let camera_spot = ui::my_lights::CameraSpot {
            eye: self.camera.position,
            focus: Some(self.camera.target),
        };
        self.my_lights_ui.show(
            ctx,
            p,
            &mut self.world,
            &mut self.panels.my_lights,
            &camera_spot,
            &self.ui_images,
            self.settings.local_light_count as usize,
        );
        if self.my_lights_ui.take_light_preferences() {
            ui::widgets::open_floater(ctx, ui::options::WINDOW, &mut self.panels.settings);
            self.options_ui.open_lights();
        }
        self.world.my_lights.save_changes();
    }

    /// My Lights over the full-frame photo view, whose branch of the frame
    /// draws no other window: its beacons and handles (not on a held photo,
    /// which is not the live view they are placed in, nor in a photo taken
    /// with the interface), then the window, which that photo does hold, as
    /// it holds Phototools and Personal Lighting. Nothing over the photo
    /// reel's quick view.
    pub(super) fn my_lights_over_photo(&mut self, ctx: &egui::Context, p: &Palette, projector: &ui::hud::Projector) {
        if self.snapshots.reel.quick.is_open() {
            return;
        }
        let capturing_interface = self.snapshots.capturing.is_some_and(|c| c.interface);
        if self.panels.my_lights {
            // no bars here: its room is the whole window, but for the
            // viewfinder's dock, whose shutter it must not cover
            let mut room = ctx.content_rect();
            if self.viewfinder_on() {
                // (the dock folds in two columns on a short window)
                let dock = ui::viewfinder::windows_room(
                    room,
                    &self.settings.snapshot.viewfinder,
                    self.photo_inventory_facts().button(),
                    self.photo_edit_button(),
                );
                room.max.x = (room.max.x - ui::viewfinder::DOCK_ROOM).min(dock.max.x);
            }
            ui::layout::set_work_area(ctx, room);
            ui::layout::set_move_area(ctx, room);
        }
        self.my_lights_ui.over_viewfinder = true;
        let live = !self.photo_is_held() && !capturing_interface;
        self.my_lights_world(ctx, p, projector, live);
        self.my_lights_window(ctx, p);
        self.my_lights_ui.over_viewfinder = false;
    }
}
