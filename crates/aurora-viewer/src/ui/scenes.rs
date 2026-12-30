//! The Scenes window (K-Aurora#14): save the view as a Scene, and list,
//! restore, rename and delete the Scenes saved.

use super::widgets::{self, Floater};
use crate::scenes::{Entry, NAME_LIMIT, Scene};
use crate::theme::Palette;
use aurora_i18n::tr;
use egui::{Pos2, RichText, Vec2};
use std::collections::BTreeSet;
use std::sync::mpsc::Receiver;

/// The window's id.
pub const WINDOW: &str = "scenes";
pub const WIDTH: f32 = 380.0;
const LIST_HEIGHT: f32 = 260.0;
const PICKS_HEIGHT: f32 = 120.0;

#[derive(Default)]
pub struct ScenesUi {
    pub name: String,
    pub with_avatar: bool,
    /// The Scene to save over the one of its name, once confirmed.
    pub replace: Option<Box<Scene>>,
    /// A test run asked for: the Scenes are being ticked, then Start.
    pub test_ask: Option<TestAsk>,
    /// The file being renamed, and the new name so far.
    pub renaming: Option<(String, String)>,
    /// The file whose deletion waits for a yes.
    pub deleting: Option<String>,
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
}

/// A test run not started yet.
pub struct TestAsk {
    /// The region the avatar is in.
    pub here: String,
    /// Where the pictures will go.
    pub folder: String,
    /// The files of the Scenes ticked.
    pub ticked: BTreeSet<String>,
}

impl TestAsk {
    pub fn new(here: String, folder: String) -> Self {
        TestAsk {
            here,
            folder,
            ticked: BTreeSet::new(),
        }
    }
}

/// The ticked Scenes, in the list's order.
pub fn picked<'a>(entries: &'a [Entry], ticked: &BTreeSet<String>) -> Vec<&'a Entry> {
    entries.iter().filter(|e| ticked.contains(&e.file)).collect()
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
    /// Take test pictures (app/test_pictures.rs): say what it will do.
    TestAsk,
    /// The files of the Scenes shown before Start.
    TestStart(Vec<String>),
}

impl ScenesUi {
    /// `own`: the user's draw distance, in metres. `hidden`: whether RLVa `@showloc` hides a region's name.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        open: &mut bool,
        entries: &[Entry],
        own: f32,
        hidden: &dyn Fn(&str) -> bool,
    ) -> Option<Action> {
        if !*open {
            self.replace = None;
            self.renaming = None;
            self.deleting = None;
            self.refusal = None;
            self.exporting = None;
            self.test_ask = None;
            return None;
        }
        let mut action = None;
        Floater::new(WINDOW, tr!("scenes-title"), Pos2::new(340.0, 140.0), Vec2::new(WIDTH, 200.0))
            .auto_height()
            .show(ctx, p, open, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                action = self.body(ui, p, entries, own, hidden);
            });
        action
    }

    fn body(&mut self, ui: &mut egui::Ui, p: &Palette, entries: &[Entry], own: f32, hidden: &dyn Fn(&str) -> bool) -> Option<Action> {
        let mut action = None;
        if self.exporting.is_none() {
            self.export_shown = None;
        }
        // ticking Scenes for a test run, the window needs its height for them
        if self.test_ask.is_none() {
            action = self.saving(ui, p);
        }
        if let Some(ask) = &self.test_ask {
            let picks = picked(entries, &ask.ticked);
            ui.label(tr!("scenes-test-pick"));
            crate::ui::scroll_area::ScrollArea::vertical()
                .id_salt("test_picks")
                .max_height(PICKS_HEIGHT)
                .min_scrolled_height(PICKS_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for entry in &picks {
                        ui.label(RichText::new(picked_line(&entry.scene, hidden)).size(11.5));
                    }
                });
            let items: Vec<_> = picks
                .iter()
                .map(|e| crate::test_pictures::Item {
                    file: e.file.clone(),
                    region: e.scene.camera_specification.camera_location.sim.clone(),
                })
                .collect();
            ui.label(tr!(
                "scenes-test-plan",
                scenes = picks.len(),
                teleports = crate::test_pictures::teleports(&items, &ask.here),
                pictures = picks.len() * 3,
                folder = ask.folder.as_str()
            ));
            let (mut start, mut cancel) = (false, false);
            ui.horizontal(|ui| {
                start = ui
                    .add_enabled(!picks.is_empty(), egui::Button::new(tr!("scenes-test-start")))
                    .clicked();
                cancel = ui.button(tr!("common-cancel")).clicked();
            });
            if start {
                action = Some(Action::TestStart(items.into_iter().map(|i| i.file).collect()));
            }
            if start || cancel {
                self.test_ask = None;
            }
        } else if ui.add_enabled(!entries.is_empty(), egui::Button::new(tr!("scenes-test"))).clicked() {
            action = Some(Action::TestAsk);
            self.replace = None;
            self.renaming = None;
            self.deleting = None;
            self.exporting = None;
        }
        widgets::divider(ui, p);
        if entries.is_empty() {
            ui.label(RichText::new(tr!("scenes-empty")).color(p.muted));
        }
        crate::ui::scroll_area::ScrollArea::vertical()
            .max_height(LIST_HEIGHT)
            // never less for want of room: a list that takes what is free
            // made a window taller than its room flip between two layouts
            // every frame, and no click landed
            .min_scrolled_height(LIST_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in entries {
                    ui.push_id(&entry.file, |ui| {
                        if let Some(done) = self.row(ui, p, entry, own, hidden) {
                            action = Some(done);
                        }
                    });
                }
            });
        action
    }

    /// The hint, and what saves a Scene or loads one from a file.
    fn saving(&mut self, ui: &mut egui::Ui, p: &Palette) -> Option<Action> {
        let mut action = None;
        ui.label(RichText::new(tr!("scenes-hint")).size(11.5).color(p.muted));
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
        action
    }

    fn row(&mut self, ui: &mut egui::Ui, p: &Palette, entry: &Entry, own: f32, hidden: &dyn Fn(&str) -> bool) -> Option<Action> {
        let mut action = None;
        let at = &entry.scene.camera_specification.camera_location;
        let sim = if hidden(&at.sim) {
            tr!("rlva-hidden-region")
        } else {
            at.sim.as_str()
        };
        if let Some(ask) = &mut self.test_ask {
            let mut on = ask.ticked.contains(&entry.file);
            if widgets::checkbox(ui, p, &mut on, RichText::new(&entry.scene.name).strong()).changed() {
                if on {
                    ask.ticked.insert(entry.file.clone());
                } else {
                    ask.ticked.remove(&entry.file);
                }
            }
            if entry.scene.avatar_place().is_none() {
                ui.label(RichText::new(tr!("scenes-test-no-place")).size(11.5).color(p.warn));
            }
        } else {
            ui.label(RichText::new(&entry.scene.name).strong());
        }
        ui.label(RichText::new(format!("{sim} · {}", at.grid)).size(11.5).color(p.muted));
        if let Some((saved, own)) = other_draw_distance(&entry.scene, own) {
            ui.label(
                RichText::new(tr!("scenes-draw-distance", saved = saved, own = own))
                    .size(11.5)
                    .color(p.muted),
            );
        }
        if self.test_ask.is_some() {
            widgets::divider(ui, p);
            return action;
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
                if ui.button(tr!("scenes-restore")).clicked() {
                    action = Some(Action::Restore { file: entry.file.clone() });
                    self.renaming = None;
                    self.deleting = None;
                }
                if ui.button(tr!("common-rename")).clicked() {
                    self.renaming = Some((entry.file.clone(), entry.scene.name.clone()));
                    self.deleting = None;
                }
                if ui.button(tr!("common-delete")).clicked() {
                    self.deleting = Some(entry.file.clone());
                    self.renaming = None;
                }
                if ui.button(tr!("scenes-to-file")).clicked() {
                    self.exporting = Some((entry.file.clone(), false));
                }
            }
        });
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

/// A ticked Scene as the list before Start says it: its name and where the
/// avatar would be taken.
fn picked_line(scene: &Scene, hidden: &dyn Fn(&str) -> bool) -> String {
    let at = &scene.camera_specification.camera_location;
    if hidden(&at.sim) {
        return format!("{} — {}", scene.name, tr!("rlva-hidden-region"));
    }
    let place = scene.avatar_place();
    let [x, y, z] = place.unwrap_or([at.x, at.y, at.z]);
    let line = format!("{} — {} ({x:.0}, {y:.0}, {z:.0})", scene.name, at.sim);
    match place {
        Some(_) => line,
        None => format!("{line}. {}", tr!("scenes-test-no-place")),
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
    fn a_test_run_takes_only_the_ticked_scenes_in_the_lists_order() {
        let entry = |file: &str| Entry {
            file: file.to_owned(),
            scene: crate::scenes::tests::scene(file),
        };
        let entries = [entry("a"), entry("b"), entry("c")];
        let mut ask = TestAsk::new("Home".to_owned(), "folder".to_owned());
        assert!(picked(&entries, &ask.ticked).is_empty(), "none ticked at first");
        ask.ticked.extend(["c".to_owned(), "a".to_owned(), "gone".to_owned()]);
        let files: Vec<&str> = picked(&entries, &ask.ticked).iter().map(|e| e.file.as_str()).collect();
        assert_eq!(files, ["a", "c"]);
    }

    #[test]
    fn a_scene_without_an_avatar_place_in_its_region_is_told_apart() {
        let mut scene = crate::scenes::tests::scene("One");
        scene.local_only_content.me_avatar = None;
        assert_eq!(scene.avatar_place(), None);
        let mut avatar = crate::scenes::AvatarLocation {
            sim: scene.camera_specification.camera_location.sim.to_uppercase(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
        };
        scene.local_only_content.me_avatar = Some(avatar.clone());
        assert_eq!(scene.avatar_place(), Some([1.0, 2.0, 3.0]));
        avatar.sim = "Elsewhere else".to_owned();
        scene.local_only_content.me_avatar = Some(avatar);
        assert_eq!(scene.avatar_place(), None);
    }

    /// The window's rects, and whether its whole body scrolled, over ten
    /// frames at rest, on a screen `height` points
    /// high, with eight Scenes saved; `picking`: in the test run's mode.
    fn at_rest(height: f32, picking: bool) -> (Vec<(egui::Rect, bool)>, egui::Rect) {
        let entries: Vec<Entry> = ["a", "b", "c", "d", "e", "f", "g", "h"]
            .iter()
            .map(|name| Entry {
                file: (*name).to_owned(),
                scene: crate::scenes::tests::scene(name),
            })
            .collect();
        let mut ui = ScenesUi::default();
        if picking {
            let mut ask = TestAsk::new("Home".to_owned(), "C:/pictures/test".to_owned());
            ask.ticked.extend(entries.iter().map(|e| e.file.clone()));
            ui.test_ask = Some(ask);
        }
        let p = crate::theme::Theme::default().palette();
        let ctx = egui::Context::default();
        // the app's own spacing and text sizes
        crate::theme::Theme::default().apply(&ctx, 1.0);
        let screen = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, height));
        // with the island bars the windows are laid out between them and may
        // be moved over the whole screen
        let room = egui::Rect::from_min_max(Pos2::new(0.0, 67.0), Pos2::new(1280.0, height - 55.0));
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
                ui.show(root.ctx(), &p, &mut open, &entries, 128.0, &|_| false);
            });
            // no renderer takes the font atlas here
            output.textures_delta.clear();
            if frame >= 20 {
                let id = egui::Id::unique(WINDOW);
                let scrolls = ctx.data(|d| d.get_temp::<bool>(id.with("body_scrolls"))).unwrap_or(false);
                rects.push((ctx.memory(|m| m.area_rect(id)).expect("shown"), scrolls));
            }
        }
        (rects, crate::ui::layout::work_area(&ctx))
    }

    /// A list that takes its height from what is free made the window flip
    /// between two layouts every frame once it was taller than its room, and
    /// no click landed.
    #[test]
    fn the_window_holds_still_however_low_the_viewer() {
        let mut moving = Vec::new();
        for picking in [false, true] {
            for height in (420..=900).step_by(10) {
                let (rects, room) = at_rest(height as f32, picking);
                let first = rects[0];
                if rects.iter().any(|r| *r != first) || first.0.height() > room.height() + 0.5 {
                    moving.push((
                        picking,
                        height,
                        first.0.height(),
                        room.height(),
                        rects.iter().filter(|r| r.1).count(),
                    ));
                }
            }
        }
        assert!(moving.is_empty(), "(picking, screen, window, room, frames scrolled): {moving:?}");
    }

    /// While Scenes are ticked for a test run, the whole window fits a
    /// 1920x1080 viewer at 150 % without scrolling as a whole.
    #[test]
    fn the_test_mode_fits_a_full_screen() {
        let (rects, room) = at_rest(720.0, true);
        assert!(
            !rects[0].1 && rects[0].0.height() < room.height() - 20.0,
            "{:?} in {room:?}",
            rects[0]
        );
    }
}
