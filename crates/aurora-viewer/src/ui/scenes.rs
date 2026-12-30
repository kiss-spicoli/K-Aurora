//! The Scenes window (K-Aurora#14): save the view as a Scene, and list,
//! restore, rename and delete the Scenes saved.

use super::widgets::{self, Floater};
use crate::scenes::{Entry, NAME_LIMIT, Scene};
use crate::theme::Palette;
use aurora_i18n::tr;
use egui::{Pos2, RichText, Vec2};
use std::sync::mpsc::Receiver;

/// The window's id.
pub const WINDOW: &str = "scenes";
pub const WIDTH: f32 = 380.0;
const LIST_HEIGHT: f32 = 260.0;
/// The least the list shrinks to for want of room.
const LIST_LEAST: f32 = 60.0;
/// The window's frame below its body.
const BELOW_BODY: f32 = 16.0;
/// A viewer lower than this between its bars opens the window at their top.
const LOW_ROOM: f32 = 400.0;

#[derive(Default)]
pub struct ScenesUi {
    pub name: String,
    pub with_avatar: bool,
    /// The Scene to save over the one of its name, once confirmed.
    pub replace: Option<Box<Scene>>,
    /// The file being renamed, and the new name so far.
    pub renaming: Option<(String, String)>,
    /// The file whose deletion waits for a yes.
    pub deleting: Option<String>,
    /// The file of the Scene whose teleport waits for a yes.
    pub travelling: Option<String>,
    /// The file whose question for that has been scrolled into view.
    travel_shown: Option<String>,
    /// Why the last save or restore was refused, until the next one.
    pub refusal: Option<String>,
    /// The file of the Scene to be saved to a file elsewhere, and whether
    /// the avatar's place goes with it.
    pub exporting: Option<(String, bool)>,
    /// The file whose panel for that has been scrolled into view.
    export_shown: Option<String>,
    /// The file dialog open, on its own thread.
    pub dialog: Option<Receiver<FileDone>>,
    /// The account logged in when it was opened.
    pub dialog_account: uuid::Uuid,
    /// The body's height without its list as last drawn.
    around: Option<f32>,
    /// The list's height as last drawn.
    #[cfg(test)]
    list_shown: f32,
}

/// What a file dialog ended with; None: nothing was chosen.
pub enum FileDone {
    Saved(Option<std::io::Result<()>>),
    /// The Scene of the file chosen; Err: why it holds none.
    Picked(Option<Result<Box<Scene>, String>>),
}

#[derive(Debug)]
pub enum Action {
    Save {
        name: String,
    },
    Replace(Box<Scene>),
    Restore {
        file: String,
    },
    /// Teleport to the Scene's region, then restore it.
    Teleport {
        file: String,
    },
    Rename {
        file: String,
        name: String,
    },
    Delete {
        file: String,
    },
    Export {
        file: String,
        with_avatar: bool,
    },
    Import,
}

/// How a Scene is reached from where the avatar is.
#[derive(Debug, Clone, PartialEq)]
pub enum Way {
    Restore,
    Teleport,
    /// Not from here, and why.
    Closed(String),
}

impl ScenesUi {
    /// `own`: the user's draw distance, in metres. `hidden`: whether RLVa `@showloc` hides a region's name.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        open: &mut bool,
        entries: &[Entry],
        own: f32,
        hidden: &dyn Fn(&str) -> bool,
        way: &dyn Fn(&Scene) -> Way,
    ) -> Option<Action> {
        if !*open {
            self.travelling = None;
            self.replace = None;
            self.renaming = None;
            self.deleting = None;
            self.refusal = None;
            self.exporting = None;
            return None;
        }
        let mut action = None;
        let room = crate::ui::layout::work_area(ctx);
        let top = if room.height() < LOW_ROOM { room.top() } else { 140.0 };
        Floater::new(WINDOW, tr!("scenes-title"), Pos2::new(340.0, top), Vec2::new(WIDTH, 200.0))
            .auto_height()
            .show(ctx, p, open, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                action = self.body(ui, p, entries, own, hidden, way);
            });
        action
    }

    fn body(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        entries: &[Entry],
        own: f32,
        hidden: &dyn Fn(&str) -> bool,
        way: &dyn Fn(&Scene) -> Way,
    ) -> Option<Action> {
        let mut action = None;
        if self.travelling.is_none() {
            self.travel_shown = None;
        }
        // the list takes what the rest of the body leaves above the bottom
        // bar; the rest is known from the frame before (none yet: the least).
        // (Scrolled as a whole, the body starts above what is seen of it.)
        let top = ui.cursor().top().max(ui.clip_rect().top());
        let spare = self.around.map_or(0.0, |around| {
            crate::ui::layout::work_area(ui.ctx()).bottom() - BELOW_BODY - top - around
        });
        let list_height = spare.clamp(LIST_LEAST, LIST_HEIGHT);
        if self.exporting.is_none() {
            self.export_shown = None;
        }
        ui.label(RichText::new(tr!("scenes-intro")).size(11.5).color(p.muted));
        let enter = ui
            .add(
                egui::TextEdit::singleline(&mut self.name)
                    .hint_text(tr!("scenes-name"))
                    .char_limit(NAME_LIMIT)
                    .desired_width(f32::INFINITY),
            )
            .lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter));
        widgets::checkbox(ui, p, &mut self.with_avatar, tr!("scenes-with-avatar"));
        let name = self.name.trim().to_owned();
        let clicked = ui.add_enabled(!name.is_empty(), egui::Button::new(tr!("scenes-save"))).clicked();
        if (clicked || enter) && !name.is_empty() {
            self.replace = None;
            action = Some(Action::Save { name });
        }
        if let Some(why) = &self.refusal {
            ui.label(RichText::new(why).color(p.warn));
        }
        if let Some(scene) = &self.replace {
            ui.label(tr!("scenes-replace-question", name = scene.name.as_str()));
            let (mut yes, mut no) = (false, false);
            ui.horizontal(|ui| {
                yes = ui.button(tr!("scenes-replace")).clicked();
                no = ui.button(tr!("common-cancel")).clicked();
            });
            if yes {
                action = self.replace.take().map(Action::Replace);
            } else if no {
                self.replace = None;
            }
        }
        let free = self.dialog.is_none();
        if ui.add_enabled(free, egui::Button::new(tr!("scenes-from-file"))).clicked() {
            action = Some(Action::Import);
        }
        widgets::divider(ui, p);
        if entries.is_empty() {
            ui.label(RichText::new(tr!("scenes-empty")).color(p.muted));
        }
        let shown = crate::ui::scroll_area::ScrollArea::vertical()
            .max_height(list_height)
            // not what is free now (a window taller than its room then
            // flips between two layouts every frame, and no click lands):
            // the height comes from the bottom bar and the rest of the body
            .min_scrolled_height(list_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in entries {
                    ui.push_id(&entry.file, |ui| {
                        if let Some(done) = self.row(ui, p, entry, own, hidden, way(&entry.scene)) {
                            action = Some(done);
                        }
                    });
                }
            });
        let list = shown.inner_rect.height();
        #[cfg(test)]
        {
            self.list_shown = list;
        }
        let around = ui.min_rect().bottom() - top - list;
        if self.around.is_none_or(|was| (was - around).abs() > 0.5) {
            self.around = Some(around);
            ui.ctx().request_repaint();
        }
        action
    }

    fn row(&mut self, ui: &mut egui::Ui, p: &Palette, entry: &Entry, own: f32, hidden: &dyn Fn(&str) -> bool, way: Way) -> Option<Action> {
        let mut action = None;
        let at = &entry.scene.camera_specification.camera_location;
        let sim = if hidden(&at.sim) {
            tr!("rlva-hidden-region")
        } else {
            at.sim.as_str()
        };
        ui.label(RichText::new(&entry.scene.name).strong());
        ui.label(RichText::new(format!("{sim} · {}", at.grid)).size(11.5).color(p.muted));
        if let Some((saved, own)) = other_draw_distance(&entry.scene, own) {
            ui.label(
                RichText::new(tr!("scenes-draw-distance", saved = saved, own = own))
                    .size(11.5)
                    .color(p.muted),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if let Some((file, name)) = &mut self.renaming
                && *file == entry.file
            {
                let edit = ui.add(egui::TextEdit::singleline(name).char_limit(NAME_LIMIT).desired_width(180.0));
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let typed = name.trim().to_owned();
                if (ui.button(tr!("common-ok")).clicked() || enter) && !typed.is_empty() {
                    action = Some(Action::Rename {
                        file: entry.file.clone(),
                        name: typed,
                    });
                    self.renaming = None;
                } else if ui.button(tr!("common-cancel")).clicked() {
                    self.renaming = None;
                }
            } else if self.deleting.as_deref() == Some(entry.file.as_str()) {
                ui.label(tr!("scenes-delete-question"));
                if ui.button(tr!("common-delete")).clicked() {
                    action = Some(Action::Delete { file: entry.file.clone() });
                    self.deleting = None;
                } else if ui.button(tr!("common-cancel")).clicked() {
                    self.deleting = None;
                }
            } else {
                let label = if way == Way::Teleport {
                    tr!("common-teleport")
                } else {
                    tr!("scenes-restore")
                };
                let mut button = ui.add_enabled(!matches!(way, Way::Closed(_)), egui::Button::new(label));
                if let Way::Closed(why) = &way {
                    button = button.on_disabled_hover_text(why);
                }
                if button.clicked() {
                    self.renaming = None;
                    self.deleting = None;
                    self.travelling = None;
                    self.travel_shown = None;
                    self.exporting = None;
                    if way == Way::Teleport {
                        self.travelling = Some(entry.file.clone());
                    } else {
                        action = Some(Action::Restore { file: entry.file.clone() });
                    }
                }
                if ui.button(tr!("common-rename")).clicked() {
                    self.renaming = Some((entry.file.clone(), entry.scene.name.clone()));
                    self.deleting = None;
                    self.travelling = None;
                }
                if ui.button(tr!("common-delete")).clicked() {
                    self.deleting = Some(entry.file.clone());
                    self.renaming = None;
                    self.travelling = None;
                }
                if ui.button(tr!("scenes-to-file")).clicked() {
                    self.exporting = Some((entry.file.clone(), false));
                    self.travelling = None;
                }
            }
        });
        if self.travelling.as_ref() == Some(&entry.file) {
            if way == Way::Teleport {
                action = self.travel_question(ui, entry, sim).or(action);
            } else {
                // the avatar has come there, or left the grid, meanwhile
                self.travelling = None;
            }
        }
        if let Some((file, with_avatar)) = &mut self.exporting
            && *file == entry.file
        {
            // what the file holds, said before anything is written
            ui.label(RichText::new(tr!("scenes-file-holds")).size(11.5));
            if entry.scene.local_only_content.me_avatar.is_some() {
                widgets::checkbox(ui, p, with_avatar, tr!("scenes-file-with-avatar"));
            }
            let with_avatar = *with_avatar;
            let (mut choose, mut cancel) = (false, false);
            let free = self.dialog.is_none();
            let buttons = ui.horizontal(|ui| {
                choose = ui.add_enabled(free, egui::Button::new(tr!("scenes-file-choose"))).clicked();
                cancel = ui.button(tr!("common-cancel")).clicked();
            });
            // its buttons may open below the list's edge
            if self.export_shown.as_ref() != Some(&entry.file) {
                buttons.response.scroll_to_me(None);
                self.export_shown = Some(entry.file.clone());
            }
            if choose {
                action = Some(Action::Export {
                    file: entry.file.clone(),
                    with_avatar,
                });
            }
            if choose || cancel {
                self.exporting = None;
            }
        }
        widgets::divider(ui, p);
        action
    }
}

impl ScenesUi {
    /// Before the teleport: where to, for which Scene, and where one lands.
    fn travel_question(&mut self, ui: &mut egui::Ui, entry: &Entry, sim: &str) -> Option<Action> {
        let name = entry.scene.name.as_str();
        ui.label(tr!("scenes-teleport-question", region = sim, name = name));
        ui.label(RichText::new(landing(&entry.scene)).size(11.5));
        let (mut yes, mut no) = (false, false);
        let buttons = ui.horizontal(|ui| {
            yes = ui.button(tr!("common-teleport")).clicked();
            no = ui.button(tr!("common-cancel")).clicked();
        });
        // its buttons may open below the list's edge
        if self.travel_shown.as_ref() != Some(&entry.file) {
            buttons.response.scroll_to_me(None);
            self.travel_shown = Some(entry.file.clone());
        }
        if yes || no {
            self.travelling = None;
        }
        yes.then(|| Action::Teleport { file: entry.file.clone() })
    }
}

/// Where a teleport to the Scene lands, and why there.
fn landing(scene: &Scene) -> String {
    match &scene.local_only_content.me_avatar {
        Some(_) if scene.avatar_place().is_some() => tr!("scenes-teleport-to-avatar").to_owned(),
        Some(avatar) => tr!("scenes-teleport-avatar-elsewhere", region = avatar.sim.as_str()),
        None => tr!("scenes-teleport-to-camera").to_owned(),
    }
}

/// The Scene's draw distance and the user's, when they show as different
/// metres: restoring does not change the setting.
fn other_draw_distance(scene: &Scene, own: f32) -> Option<(i64, i64)> {
    let saved = scene.camera_specification.frustum_draw_distance.round() as i64;
    let own = own.round() as i64;
    (saved != own).then_some((saved, own))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_names_only_a_draw_distance_that_differs() {
        let mut scene = crate::scenes::tests::scene("One");
        scene.camera_specification.frustum_draw_distance = 128.4;
        assert_eq!(other_draw_distance(&scene, 128.0), None);
        assert_eq!(other_draw_distance(&scene, 200.0), Some((128, 200)));
    }

    #[test]
    fn the_question_says_why_one_lands_there() {
        let mut scene = crate::scenes::tests::scene("One");
        assert_eq!(landing(&scene), tr!("scenes-teleport-to-camera"));
        let sim = scene.camera_specification.camera_location.sim.clone();
        let mut place = crate::scenes::AvatarLocation {
            sim,
            x: 1.0,
            y: 2.0,
            z: 3.0,
        };
        scene.local_only_content.me_avatar = Some(place.clone());
        assert_eq!(landing(&scene), tr!("scenes-teleport-to-avatar"));
        // saved, but in another region than the camera
        place.sim = "East Region".to_owned();
        scene.local_only_content.me_avatar = Some(place);
        assert_eq!(landing(&scene), tr!("scenes-teleport-avatar-elsewhere", region = "East Region"));
    }

    /// The question goes when the avatar has come there by another way.
    #[test]
    fn the_question_before_a_teleport_stays_only_while_it_needs_one() {
        let entries = [Entry {
            file: "a".to_owned(),
            scene: crate::scenes::tests::scene("a"),
        }];
        let p = crate::theme::Theme::default().palette();
        let ctx = egui::Context::default();
        crate::theme::Theme::default().apply(&ctx, 1.0);
        let mut ui = ScenesUi {
            travelling: Some("a".to_owned()),
            ..Default::default()
        };
        let frame = |ui: &mut ScenesUi, mut open: bool, way: Way| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |root| {
                let action = ui.show(root.ctx(), &p, &mut open, &entries, 128.0, &|_| false, &|_| way.clone());
                assert!(action.is_none(), "nothing without a yes");
            });
            // no renderer takes the font atlas here
            output.textures_delta.clear();
            ui.travelling.is_some()
        };
        assert!(frame(&mut ui, true, Way::Teleport) && frame(&mut ui, true, Way::Teleport));
        assert!(!frame(&mut ui, true, Way::Restore));
        ui.travelling = Some("a".to_owned());
        assert!(!frame(&mut ui, true, Way::Closed("another grid".to_owned())));
        ui.travelling = Some("a".to_owned());
        assert!(!frame(&mut ui, false, Way::Teleport), "nor when the window closes");
    }

    type Shown = (Vec<(egui::Rect, bool)>, f32);

    /// The window's rects, and whether its whole body scrolled, over ten
    /// frames at rest, the list's height then, and the room between the bars:
    /// a screen of `width` by `height` points with `saved` Scenes.
    fn shown_on(width: f32, height: f32, saved: usize) -> (Shown, egui::Rect) {
        let entries: Vec<Entry> = (0..saved)
            .map(|i| {
                let name = format!("Scene {i}");
                Entry {
                    scene: crate::scenes::tests::scene(&name),
                    file: name,
                }
            })
            .collect();
        let mut ui = ScenesUi::default();
        let p = crate::theme::Theme::default().palette();
        let ctx = egui::Context::default();
        // the app's own spacing and text sizes
        crate::theme::Theme::default().apply(&ctx, 1.0);
        let screen = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height));
        // with the island bars the windows are laid out between them and may
        // be moved over the whole screen
        let room = egui::Rect::from_min_max(Pos2::new(0.0, 67.0), Pos2::new(width, height - 55.0));
        crate::ui::layout::set_work_area(&ctx, room);
        crate::ui::layout::set_move_area(&ctx, screen);
        let mut rects = Vec::new();
        for frame in 0..30 {
            let mut open = true;
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |root| {
                ui.show(root.ctx(), &p, &mut open, &entries, 128.0, &|_| false, &|_| Way::Restore);
            });
            // no renderer takes the font atlas here
            output.textures_delta.clear();
            if frame >= 20 {
                let id = egui::Id::unique(WINDOW);
                let scrolls = ctx.data(|d| d.get_temp::<bool>(id.with("body_scrolls"))).unwrap_or(false);
                rects.push((ctx.memory(|m| m.area_rect(id)).expect("shown"), scrolls));
            }
        }
        ((rects, ui.list_shown), room)
    }

    /// `shown_on` 1280 points wide with eight Scenes saved.
    fn at_rest(height: f32) -> (Vec<(egui::Rect, bool)>, egui::Rect) {
        let ((rects, _), room) = shown_on(1280.0, height, 8);
        (rects, room)
    }

    /// The window stands whole between the top and the bottom bar, its body
    /// not scrolling as a whole, and a full list holds at least a whole row:
    /// at the sizes of a 1920x1080, a 1920x840 and a 1280x720 viewer at 150 %.
    #[test]
    fn the_window_stays_between_the_bars() {
        let mut out = Vec::new();
        for (width, height) in [(1280.0, 720.0), (1280.0, 560.0), (853.0, 480.0)] {
            for saved in [0, 1, 2, 4, 12] {
                let ((rects, list), room) = shown_on(width, height, saved);
                let (rect, scrolls) = rects[0];
                let still = rects.iter().all(|r| *r == rects[0]);
                let inside = rect.top() >= room.top() - 0.5 && rect.bottom() <= room.bottom() + 0.5;
                if !still || scrolls || !inside || (saved == 12 && list < 84.0) {
                    out.push((height, saved, still, scrolls, rect.top(), rect.bottom(), room.bottom(), list));
                }
            }
        }
        assert!(
            out.is_empty(),
            "(screen, saved, still, scrolls, top, bottom, room's bottom, list): {out:#?}"
        );
    }

    /// Taller than its room, the window scrolls as a whole and stays so.
    #[test]
    fn the_window_holds_still_however_low_the_viewer() {
        let mut moving = Vec::new();
        for height in (420..=900).step_by(10) {
            let (rects, room) = at_rest(height as f32);
            let first = rects[0];
            if rects.iter().any(|r| *r != first) || first.0.height() > room.height() + 0.5 {
                moving.push((height, first.0.height(), room.height(), rects.iter().filter(|r| r.1).count()));
            }
        }
        assert!(moving.is_empty(), "(screen, window, room, frames scrolled): {moving:?}");
    }
}
