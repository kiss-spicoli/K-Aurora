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
/// The least the lists shrink to for want of room.
const LIST_LEAST: f32 = 60.0;
const PICKS_LEAST: f32 = 30.0;
/// Ticking, the list keeps room for a whole row before the ticked Scenes'
/// list grows.
const LIST_ROW: f32 = 100.0;
/// The window's frame below its body.
const BELOW_BODY: f32 = 16.0;
/// A viewer lower than this between its bars opens the window at their top.
const LOW_ROOM: f32 = 520.0;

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
    /// The body's height without its lists as last drawn, not ticking and
    /// ticking.
    around: [Option<f32>; 2],
    /// The Scene list's height as last drawn.
    #[cfg(test)]
    list_shown: f32,
    /// The rows of it that were seen whole.
    #[cfg(test)]
    rows_seen: usize,
}

/// A test run not started yet.
pub struct TestAsk {
    /// Where the pictures will go.
    pub folder: String,
    /// The files of the Scenes ticked.
    pub ticked: BTreeSet<String>,
}

impl TestAsk {
    pub fn new(folder: String) -> Self {
        TestAsk {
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
    /// Take test pictures (app/test_pictures.rs): say what it will do.
    TestAsk,
    /// The files of the Scenes shown before Start.
    TestStart(Vec<String>),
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
    /// `own`: the user's draw distance, in metres. `here`: the region the
    /// avatar is in now. `hidden`: whether RLVa `@showloc` hides a region's name.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        p: &Palette,
        open: &mut bool,
        entries: &[Entry],
        own: f32,
        here: &str,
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
            self.test_ask = None;
            return None;
        }
        let mut action = None;
        let room = crate::ui::layout::work_area(ctx);
        let top = if room.height() < LOW_ROOM { room.top() } else { 140.0 };
        Floater::new(WINDOW, tr!("scenes-title"), Pos2::new(340.0, top), Vec2::new(WIDTH, 200.0))
            .auto_height()
            .show(ctx, p, open, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                action = self.body(ui, p, entries, own, here, hidden, way);
            });
        action
    }

    fn body(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        entries: &[Entry],
        own: f32,
        here: &str,
        hidden: &dyn Fn(&str) -> bool,
        way: &dyn Fn(&Scene) -> Way,
    ) -> Option<Action> {
        let mut action = None;
        if self.travelling.is_none() {
            self.travel_shown = None;
        }
        // the lists take what the rest of the body leaves above the bottom
        // bar; the rest is known from the frame before (none yet: the least)
        // (scrolled as a whole, the body starts above what is seen of it)
        let top = ui.cursor().top().max(ui.clip_rect().top());
        let mode = usize::from(self.test_ask.is_some());
        let spare = self.around[mode].map_or(0.0, |around| {
            crate::ui::layout::work_area(ui.ctx()).bottom() - BELOW_BODY - top - around
        });
        let (list_height, picks_height) = list_heights(spare, self.test_ask.is_some());
        let mut lists = 0.0;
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
            let shown = crate::ui::scroll_area::ScrollArea::vertical()
                .id_salt("test_picks")
                .max_height(picks_height)
                .min_scrolled_height(picks_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for entry in &picks {
                        ui.label(RichText::new(picked_line(&entry.scene, hidden)).size(11.5));
                    }
                });
            lists += shown.inner_rect.height();
            let items: Vec<_> = picks
                .iter()
                .map(|e| crate::test_pictures::Item {
                    file: e.file.clone(),
                    region: e.scene.camera_specification.camera_location.sim.clone(),
                })
                .collect();
            let teleports = crate::test_pictures::teleports(&items, here);
            let plan = tr!(
                "scenes-test-plan",
                scenes = picks.len(),
                teleports = teleports,
                pictures = picks.len() * 3,
                folder = ask.folder.as_str()
            );
            let each = tr!("scenes-test-plan-each");
            let avatar = tr!("scenes-test-plan-avatar", teleports = teleports);
            ui.label(format!("{plan} {each} {avatar}"));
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
            self.travelling = None;
        }
        widgets::divider(ui, p);
        if entries.is_empty() {
            ui.label(RichText::new(tr!("scenes-empty")).color(p.muted));
        }
        #[cfg(test)]
        {
            self.rows_seen = 0;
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
                    let _row = ui.push_id(&entry.file, |ui| {
                        if let Some(done) = self.row(ui, p, entry, own, hidden, way(&entry.scene)) {
                            action = Some(done);
                        }
                    });
                    #[cfg(test)]
                    if ui.clip_rect().contains_rect(_row.response.rect) {
                        self.rows_seen += 1;
                    }
                }
            });
        lists += shown.inner_rect.height();
        #[cfg(test)]
        {
            self.list_shown = shown.inner_rect.height();
        }
        let around = ui.min_rect().bottom() - top - lists;
        if self.around[mode].is_none_or(|was| (was - around).abs() > 0.5) {
            self.around[mode] = Some(around);
            ui.ctx().request_repaint();
        }
        action
    }

    /// The hint, and what saves a Scene or loads one from a file.
    fn saving(&mut self, ui: &mut egui::Ui, p: &Palette) -> Option<Action> {
        let mut action = None;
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
        action
    }

    fn row(&mut self, ui: &mut egui::Ui, p: &Palette, entry: &Entry, own: f32, hidden: &dyn Fn(&str) -> bool, way: Way) -> Option<Action> {
        let mut action = None;
        let grid = &entry.scene.camera_specification.camera_location.grid;
        let place = entry.scene.place().sim;
        let sim = if hidden(place) { tr!("rlva-hidden-region") } else { place };
        if let Some(ask) = &mut self.test_ask {
            let mut on = ask.ticked.contains(&entry.file);
            if widgets::checkbox(ui, p, &mut on, RichText::new(&entry.scene.name).strong()).changed() {
                if on {
                    ask.ticked.insert(entry.file.clone());
                } else {
                    ask.ticked.remove(&entry.file);
                }
            }
            if entry.scene.local_only_content.me_avatar.is_none() {
                ui.label(RichText::new(tr!("scenes-test-no-place")).size(11.5).color(p.warn));
            }
        } else {
            ui.label(RichText::new(&entry.scene.name).strong());
        }
        ui.label(RichText::new(format!("{sim} · {grid}")).size(11.5).color(p.muted));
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

/// The heights of the Scene list and of the ticked Scenes' list, of `spare`
/// points free for them.
fn list_heights(spare: f32, picking: bool) -> (f32, f32) {
    let list = if picking {
        (spare * 0.65).max((spare - PICKS_LEAST).min(LIST_ROW))
    } else {
        spare
    };
    let list = list.clamp(LIST_LEAST, LIST_HEIGHT);
    (list, (spare - list).clamp(PICKS_LEAST, PICKS_HEIGHT))
}

/// A ticked Scene as the list before Start says it: its name and where the
/// avatar would be taken.
fn picked_line(scene: &Scene, hidden: &dyn Fn(&str) -> bool) -> String {
    let crate::scenes::Place { sim, at: [x, y, z] } = scene.place();
    if hidden(sim) {
        return format!("{} — {}", scene.name, tr!("rlva-hidden-region"));
    }
    let line = format!("{} — {sim} ({x:.0}, {y:.0}, {z:.0})", scene.name);
    match scene.local_only_content.me_avatar {
        Some(_) => line,
        None => format!("{line}. {}", tr!("scenes-test-no-place")),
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
fn landing(scene: &Scene) -> &'static str {
    if scene.local_only_content.me_avatar.is_some() {
        tr!("scenes-teleport-to-avatar")
    } else {
        tr!("scenes-teleport-to-camera")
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
        let mut ask = TestAsk::new("folder".to_owned());
        assert!(picked(&entries, &ask.ticked).is_empty(), "none ticked at first");
        ask.ticked.extend(["c".to_owned(), "a".to_owned(), "gone".to_owned()]);
        let files: Vec<&str> = picked(&entries, &ask.ticked).iter().map(|e| e.file.as_str()).collect();
        assert_eq!(files, ["a", "c"]);
    }

    /// The list before Start names the avatar's sim, also when the camera was
    /// over another one.
    #[test]
    fn a_ticked_scene_is_said_by_where_the_avatar_would_go() {
        let mut scene = crate::scenes::tests::scene("One");
        scene.local_only_content.me_avatar = Some(crate::scenes::AvatarLocation {
            sim: "East Region".to_owned(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            camera_sim_offset: None,
        });
        assert_eq!(picked_line(&scene, &|_| false), "One — East Region (1, 2, 3)");
        scene.local_only_content.me_avatar = None;
        assert!(picked_line(&scene, &|_| false).ends_with(&*tr!("scenes-test-no-place")));
    }

    #[test]
    fn the_question_says_where_one_lands() {
        let mut scene = crate::scenes::tests::scene("One");
        assert_eq!(landing(&scene), tr!("scenes-teleport-to-camera"));
        // also when the camera was over another region
        scene.local_only_content.me_avatar = Some(crate::scenes::AvatarLocation {
            sim: "East Region".to_owned(),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            camera_sim_offset: None,
        });
        assert_eq!(landing(&scene), tr!("scenes-teleport-to-avatar"));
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
                let action = ui.show(root.ctx(), &p, &mut open, &entries, 128.0, "home", &|_| false, &|_| way.clone());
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

    type Shown = (Vec<(egui::Rect, bool)>, (f32, usize));

    /// The window's rects, and whether its whole body scrolled, over ten
    /// frames at rest, and the Scene list's height then, for each of `steps`
    /// one after the other in one viewer: a screen of `width` by `height`
    /// points with `saved` Scenes. A step is `None` not ticking, else the
    /// number ticked in the test run's mode.
    fn shown_steps(width: f32, height: f32, saved: usize, steps: &[Option<usize>], folder: &str) -> (Vec<Shown>, egui::Rect) {
        let entries: Vec<Entry> = (0..saved)
            .map(|i| {
                let name = format!("Scene {i}");
                Entry {
                    scene: crate::scenes::tests::scene(&name),
                    file: name,
                }
            })
            .collect();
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
        let mut ui = ScenesUi::default();
        let mut shown = Vec::new();
        for ticked in steps {
            ui.test_ask = ticked.map(|n| {
                let mut ask = TestAsk::new(folder.to_owned());
                ask.ticked.extend(entries.iter().take(n).map(|e| e.file.clone()));
                ask
            });
            let mut rects = Vec::new();
            for frame in 0..30 {
                let mut open = true;
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |root| {
                    ui.show(root.ctx(), &p, &mut open, &entries, 128.0, "Home", &|_| false, &|_| Way::Restore);
                });
                // no renderer takes the font atlas here
                output.textures_delta.clear();
                if frame >= 20 {
                    let id = egui::Id::unique(WINDOW);
                    let scrolls = ctx.data(|d| d.get_temp::<bool>(id.with("body_scrolls"))).unwrap_or(false);
                    rects.push((ctx.memory(|m| m.area_rect(id)).expect("shown"), scrolls));
                }
            }
            shown.push((rects, (ui.list_shown, ui.rows_seen)));
        }
        (shown, crate::ui::layout::work_area(&ctx))
    }

    /// `shown_steps` with eight Scenes saved and one step, all ticked when
    /// `picking`.
    fn at_rest(height: f32, picking: bool) -> (Vec<(egui::Rect, bool)>, egui::Rect) {
        let (mut shown, room) = shown_steps(1280.0, height, 8, &[picking.then_some(8)], "C:/pictures/test");
        (shown.remove(0).0, room)
    }

    /// The window stands whole between the top and the bottom bar, its body
    /// not scrolling as a whole, so that its bottom edge and Start are seen,
    /// and the Scene list holds at least a whole row: at the sizes of a
    /// 1920x1080, a 1920x840 and a 1280x720 viewer at 150 %, not ticking and
    /// with 0, 1, 2, 4 and 12 Scenes ticked, opened so and gone through one
    /// after the other.
    #[test]
    fn the_window_stays_between_the_bars() {
        // as long as the folder under a Windows user's profile
        let folder =
            r"C:\Users\Somebody Longname\AppData\Roaming\Aurora Viewer\accounts\00000000-0000-0000-0000-000000000000\test-pictures";
        let steps = [None, Some(0), Some(1), Some(2), Some(4), Some(12), None];
        let mut out = Vec::new();
        // (800x560 points is the smallest window the viewer allows)
        for (width, height) in [(1280.0, 720.0), (1280.0, 560.0), (853.0, 560.0), (853.0, 480.0)] {
            let mut ways = vec![steps.to_vec()];
            ways.extend(steps.iter().map(|step| vec![*step]));
            for way in ways {
                let (shown, room) = shown_steps(width, height, 12, &way, folder);
                for (ticked, (rects, (list, rows))) in way.iter().zip(shown) {
                    let (rect, scrolls) = rects[0];
                    let still = rects.iter().all(|r| *r == rects[0]);
                    let inside = rect.top() >= room.top() - 0.5 && rect.bottom() <= room.bottom() + 0.5;
                    if !still || scrolls || !inside || list < 84.0 || rows == 0 {
                        out.push((
                            height,
                            way.len(),
                            *ticked,
                            still,
                            scrolls,
                            rect.top(),
                            rect.bottom(),
                            room.bottom(),
                            list,
                            rows,
                        ));
                    }
                }
            }
        }
        assert!(
            out.is_empty(),
            "(screen, steps, ticked, still, scrolls, top, bottom, room's bottom, list, whole rows): {out:#?}"
        );
    }

    /// The plan is made for the region the avatar is in now, not for the one
    /// the test was asked in.
    #[test]
    fn the_plan_follows_the_region_the_avatar_is_in() {
        let entries = [Entry {
            file: "a".to_owned(),
            scene: crate::scenes::tests::scene("a"),
        }];
        let there = entries[0].scene.camera_specification.camera_location.sim.clone();
        let p = crate::theme::Theme::default().palette();
        let ctx = egui::Context::default();
        let mut ui = ScenesUi::default();
        let mut ask = TestAsk::new("folder".to_owned());
        ask.ticked.insert("a".to_owned());
        ui.test_ask = Some(ask);
        let mut said = |here: &str| {
            let mut texts = String::new();
            for _ in 0..5 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 900.0))),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |root| {
                    let mut open = true;
                    ui.show(root.ctx(), &p, &mut open, &entries, 128.0, here, &|_| false, &|_| Way::Restore);
                });
                output.textures_delta.clear();
                texts = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            texts
        };
        let stays = aurora_i18n::tr!("scenes-test-plan-avatar", teleports = 0usize);
        let moved = aurora_i18n::tr!("scenes-test-plan-avatar", teleports = 1usize);
        let there_now = said(&there);
        assert!(there_now.contains(&*stays), "{there_now}");
        let away = said("Somewhere else");
        assert!(away.contains(&*moved) && !away.contains(&*stays), "{away}");
    }

    #[test]
    fn the_plan_counts_one_and_several() {
        let plan = |language, n: usize| {
            aurora_i18n::tr_in!(
                language,
                "scenes-test-plan",
                scenes = n,
                teleports = n,
                pictures = n * 3,
                folder = "f"
            )
            .to_string()
        };
        assert!(plan("en", 1).starts_with("1 Scene, 1 teleport, 3 pictures,"), "{}", plan("en", 1));
        assert!(plan("en", 2).starts_with("2 Scenes, 2 teleports, 6 pictures,"), "{}", plan("en", 2));
        assert!(
            plan("fr", 1).starts_with("1 scène, 1 téléportation, 3 photos,"),
            "{}",
            plan("fr", 1)
        );
        assert!(
            plan("fr", 2).starts_with("2 scènes, 2 téléportations, 6 photos,"),
            "{}",
            plan("fr", 2)
        );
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
