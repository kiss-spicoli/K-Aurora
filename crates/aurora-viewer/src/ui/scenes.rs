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

#[derive(Default)]
pub struct ScenesUi {
    pub name: String,
    pub with_avatar: bool,
    /// The Scene to save over the one of its name, once confirmed.
    pub replace: Option<Box<Scene>>,
    /// A test run asked for, waiting for Start: the Scenes, the teleports and
    /// the folder.
    pub test_ask: Option<(usize, usize, String)>,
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
    TestStart,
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
        if let Some((scenes, teleports, folder)) = &self.test_ask {
            ui.label(tr!(
                "scenes-test-plan",
                scenes = *scenes,
                teleports = *teleports,
                pictures = *scenes * 3,
                folder = folder.as_str()
            ));
            let (mut start, mut cancel) = (false, false);
            ui.horizontal(|ui| {
                start = ui.button(tr!("scenes-test-start")).clicked();
                cancel = ui.button(tr!("common-cancel")).clicked();
            });
            if start {
                action = Some(Action::TestStart);
            }
            if start || cancel {
                self.test_ask = None;
            }
        } else if ui.add_enabled(!entries.is_empty(), egui::Button::new(tr!("scenes-test"))).clicked() {
            action = Some(Action::TestAsk);
        }
        widgets::divider(ui, p);
        if entries.is_empty() {
            ui.label(RichText::new(tr!("scenes-empty")).color(p.muted));
        }
        crate::ui::scroll_area::ScrollArea::vertical()
            .max_height(LIST_HEIGHT)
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

    fn row(&mut self, ui: &mut egui::Ui, p: &Palette, entry: &Entry, own: f32, hidden: &dyn Fn(&str) -> bool) -> Option<Action> {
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
}
