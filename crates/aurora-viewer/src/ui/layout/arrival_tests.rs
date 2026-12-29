//! A window that arrives (opened by a press, by a preset or at a start)
//! stands wholly in the viewer if it fits, else with its title bar and its
//! buttons; one the user put partly outside keeps that while it is open.

use super::*;
use crate::ui::widgets::{Floater, place_floater};

const WINDOW: &str = "layout_arrival";
const WIDTH: f32 = 400.0;

struct Run {
    ctx: egui::Context,
    frame: usize,
    /// The height of the window's content.
    content: f32,
    /// What the bars take at the top and the bottom.
    bars: (f32, f32),
}

impl Run {
    fn new(content: f32) -> Self {
        Self {
            ctx: egui::Context::default(),
            frame: 0,
            content,
            bars: (0.0, 0.0),
        }
    }

    /// The next start, with the layout this one saves.
    fn restart(&self) -> Self {
        let saved = ron::to_string(&self.ctx.memory(|m| m.clone())).expect("serialize");
        let mut next = Self::new(self.content);
        next.bars = self.bars;
        restore(&next.ctx, &saved).expect("restore");
        next
    }

    fn room(&self, width: f32, height: f32) -> Rect {
        Rect::from_min_max(Pos2::new(0.0, self.bars.0), Pos2::new(width, height - self.bars.1))
    }

    fn frames(&mut self, width: f32, height: f32, open: bool) {
        for _ in 0..6 {
            self.frame += 1;
            let palette = crate::theme::Theme::default().palette();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height))),
                time: Some(self.frame as f64 / 60.0),
                ..Default::default()
            };
            let room = self.room(width, height);
            let content = self.content;
            let mut output = self.ctx.run_ui(input, |ui| {
                let ctx = ui.ctx();
                set_move_area(ctx, room);
                // the settings' default: only the top stops the windows
                set_window_edges(
                    ctx,
                    Edges {
                        left: false,
                        right: false,
                        bottom: false,
                    },
                );
                super::frame(ctx, &palette, false);
                Floater::new(WINDOW, "Window", Pos2::new(200.0, 100.0), Vec2::new(WIDTH, 640.0))
                    .fixed()
                    .silent()
                    .show(ctx, &palette, &mut { open }, |ui| {
                        ui.allocate_space(Vec2::new(300.0, content));
                    });
            });
            output.textures_delta.clear();
        }
    }

    /// Frames in which no window's code runs ("UI off").
    fn interface_off(&mut self, width: f32, height: f32) {
        for _ in 0..6 {
            self.frame += 1;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height))),
                time: Some(self.frame as f64 / 60.0),
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| crate::ui::widgets::floaters_held(ui.ctx()));
            output.textures_delta.clear();
        }
    }

    fn rect(&self) -> Rect {
        self.ctx.memory(|m| m.area_rect(Id::unique(WINDOW))).expect("the window was shown")
    }

    /// The window as a start finds it in the layout: recorded at `pos` in a
    /// `width` x `height` viewer.
    fn recorded(&mut self, pos: Pos2, height: f32, width: f32, viewer_height: f32) {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, viewer_height));
        let room = self.room(width, viewer_height);
        let rect = Rect::from_min_size(pos, Vec2::new(WIDTH, height));
        windows(&self.ctx, |w| {
            w.placed.insert(
                Id::unique(WINDOW).value(),
                Placed {
                    rect,
                    screen,
                    room: Some(room),
                    anchor: Some(Anchor::nearest(room, rect)),
                    on_screen: true,
                },
            );
        });
    }
}

#[track_caller]
fn whole(rect: Rect, room: Rect, when: &str) {
    assert!(room.expand(0.5).contains_rect(rect), "{when}: {rect:?} not in {room:?}");
}

#[track_caller]
fn title_shows(rect: Rect, room: Rect, when: &str) {
    let title = Rect::from_min_size(rect.min, Vec2::new(rect.width(), TITLE_BAR_H));
    whole(title, room, when);
}

/// The trial of 2026-12-29: a window kept at x 2544 of a viewer 2560 wide,
/// 16 points of it on screen.
#[test]
fn a_window_recorded_past_the_edge_starts_whole() {
    for bars in [(0.0, 0.0), (40.0, 90.0)] {
        let mut run = Run::new(400.0);
        run.bars = bars;
        run.recorded(Pos2::new(2544.0, 799.34), 450.0, 2560.0, 1417.34);
        run.frames(1280.0, 720.0, true);
        whole(run.rect(), run.room(1280.0, 720.0), "start, small");
        run.frames(2560.0, 1417.34, true);
        whole(run.rect(), run.room(2560.0, 1417.34), "maximized");
        let mut next = run.restart();
        next.frames(2560.0, 1417.34, true);
        whole(next.rect(), next.room(2560.0, 1417.34), "next start");
    }
}

/// egui keeps a window's place under an id every build shares, the layout
/// keeps its record under one of its own: a new build finds the place alone,
/// here from a larger viewer.
#[test]
fn a_place_without_a_record_arrives_whole_and_stays_so_maximized() {
    let mut older = Run::new(880.0);
    older.frames(1900.0, 1068.0, true);
    place_floater(&older.ctx, WINDOW, Pos2::new(1414.66, 102.0), Vec2::new(WIDTH, 920.0));
    older.frames(1900.0, 1068.0, true);
    let mut run = older.restart();
    run.ctx.data_mut(|d| d.remove::<Windows>(windows_id()));
    run.content = 950.0;
    run.frames(1280.0, 720.0, true);
    title_shows(run.rect(), run.room(1280.0, 720.0), "start, small");
    run.frames(2560.0, 1417.34, true);
    whole(run.rect(), run.room(2560.0, 1417.34), "maximized");
}

#[test]
fn a_window_opened_by_a_press_arrives_whole() {
    let mut run = Run::new(400.0);
    run.frames(2560.0, 1417.0, true);
    place_floater(&run.ctx, WINDOW, Pos2::new(2544.0, 800.0), Vec2::new(WIDTH, 450.0));
    run.frames(2560.0, 1417.0, true);
    run.frames(2560.0, 1417.0, false);
    run.frames(2560.0, 1417.0, true);
    whole(run.rect(), run.room(2560.0, 1417.0), "reopened");
}

#[test]
fn a_window_put_partly_outside_keeps_its_place_while_open() {
    let mut run = Run::new(400.0);
    run.frames(1280.0, 720.0, true);
    place_floater(&run.ctx, WINDOW, Pos2::new(1100.0, 100.0), Vec2::new(WIDTH, 450.0));
    run.frames(1280.0, 720.0, true);
    assert_eq!(run.rect().left(), 1100.0);
    run.frames(1280.0, 720.0, true);
    assert_eq!(run.rect().left(), 1100.0, "left there");
    run.frames(1600.0, 900.0, true);
    assert!(run.rect().right() > 1600.0, "still partly outside: {:?}", run.rect());
}

#[test]
fn a_minimized_window_recorded_past_the_edge_starts_with_its_title() {
    let mut run = Run::new(400.0);
    run.ctx.data_mut(|d| d.insert_persisted(Id::unique((WINDOW, "minimized")), true));
    run.recorded(Pos2::new(2544.0, 799.0), 38.0, 2560.0, 1417.0);
    run.frames(2560.0, 1417.0, true);
    whole(run.rect(), run.room(2560.0, 1417.0), "minimized");
}

#[test]
fn a_window_returns_to_its_place_after_a_smaller_viewer() {
    let mut run = Run::new(400.0);
    run.frames(2560.0, 1417.0, true);
    place_floater(&run.ctx, WINDOW, Pos2::new(1500.0, 500.0), Vec2::new(WIDTH, 450.0));
    run.frames(2560.0, 1417.0, true);
    let at = run.rect();
    run.frames(1280.0, 720.0, true);
    whole(run.rect(), run.room(1280.0, 720.0), "smaller");
    run.frames(2560.0, 1417.0, true);
    assert_eq!(run.rect(), at, "back");
}

#[test]
fn a_window_partly_outside_stays_so_over_an_interface_off() {
    let mut run = Run::new(400.0);
    run.frames(1280.0, 720.0, true);
    place_floater(&run.ctx, WINDOW, Pos2::new(1100.0, 100.0), Vec2::new(WIDTH, 450.0));
    run.frames(1280.0, 720.0, true);
    let at = run.rect();
    run.interface_off(1280.0, 720.0);
    run.frames(1280.0, 720.0, true);
    assert_eq!(run.rect(), at, "interface back");
}

/// Put past the left edge on purpose, its close button and most of its
/// title bar still in the viewer: it keeps the place when opened again and
/// at the next start. With the close button gone it comes whole.
#[test]
fn a_usable_place_partly_outside_is_kept_over_a_reopening_and_a_start() {
    let mut run = Run::new(400.0);
    run.frames(1280.0, 720.0, true);
    place_floater(&run.ctx, WINDOW, Pos2::new(-100.0, 100.0), Vec2::new(WIDTH, 450.0));
    run.frames(1280.0, 720.0, true);
    let at = run.rect();
    assert_eq!(at.left(), -100.0);
    run.frames(1280.0, 720.0, false);
    run.frames(1280.0, 720.0, true);
    assert_eq!(run.rect(), at, "reopened");
    let mut next = run.restart();
    next.frames(1280.0, 720.0, true);
    assert_eq!(next.rect(), at, "next start");
    place_floater(&next.ctx, WINDOW, Pos2::new(1000.0, 100.0), Vec2::new(WIDTH, 450.0));
    next.frames(1280.0, 720.0, true);
    next.frames(1280.0, 720.0, false);
    next.frames(1280.0, 720.0, true);
    whole(next.rect(), next.room(1280.0, 720.0), "close button out of reach");
}
