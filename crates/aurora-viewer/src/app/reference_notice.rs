//! The Calibration Reference says that it is on: a sign over the world while it
//! is, a notice when it goes on and off, and when the photo quality, Autotune
//! or the draw distance stepping start to change the view under it. The sign
//! also says when a setting or the sky was changed by hand. What this computer
//! cannot do of the Reference, at the view's present size, is named in the
//! notice, the About page and the bug report.

use super::*;
use crate::settings::autotune::Tuned;
use crate::ui::widgets;
use std::sync::LazyLock;

/// What the Reference asks that depends on the graphics card or its driver.
struct Asks {
    exact_order: bool,
    probes: u32,
    anisotropy: u32,
}

static ASKS: LazyLock<Asks> = LazyLock::new(|| {
    let mut s = crate::settings::Settings::default();
    crate::looks::set_reference(&mut s, true);
    Asks {
        exact_order: s.blend_order == crate::graphics_presets::BLEND_ORDER_FULL,
        probes: s.probe_count,
        anisotropy: u32::from(s.anisotropy),
    }
});

/// What the renderer can do here.
#[derive(Clone, Copy)]
pub(super) struct Caps {
    /// Transparent surfaces composed in their exact order.
    pub exact_order: bool,
    /// The reflection probes held of those asked.
    pub probe_slots: u32,
    /// The samplers filter anisotropically (a device without it draws the
    /// textures without, and says nothing).
    pub anisotropy: bool,
}

impl Caps {
    fn of(renderer: &Renderer) -> Caps {
        let caps = Caps {
            // (what the draw path decides, at the view's present size)
            exact_order: renderer.blend_exact_here(),
            probe_slots: renderer.fitted_probe_slots(ASKS.probes),
            anisotropy: renderer.anisotropy_supported(),
        };
        // a demo run stands for a computer that lacks all three
        if demo_lacks() {
            Caps {
                exact_order: false,
                probe_slots: ASKS.probes.min(64),
                anisotropy: false,
            }
        } else {
            caps
        }
    }
}

fn demo_lacks() -> bool {
    static LACKS: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("AURORA_DEMO").is_some() && std::env::var_os("AURORA_DEMO_REFERENCE_LACKS").is_some());
    *LACKS
}

/// The settings of the Reference this computer cannot do, as the keys of
/// their names in Preferences.
pub(super) fn skipped(caps: Caps) -> Vec<&'static str> {
    let mut out = Vec::new();
    if ASKS.exact_order && !caps.exact_order {
        out.push("ui-options-blend-order");
    }
    if caps.probe_slots < ASKS.probes {
        out.push("ui-options-probe-count");
    }
    if ASKS.anisotropy > 1 && !caps.anisotropy {
        out.push("ui-options-anisotropic-filtering");
    }
    out
}

/// What changes the view over the Reference's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Holder {
    PhotoQuality,
    Autotune,
    DrawStepping,
}

const HOLDERS: [Holder; 3] = [Holder::PhotoQuality, Holder::Autotune, Holder::DrawStepping];

impl Holder {
    /// The key of its name on screen.
    fn name(self) -> &'static str {
        match self {
            Holder::PhotoQuality => "photo-quality",
            Holder::Autotune => "autotune-title",
            Holder::DrawStepping => "ui-options-draw-distance-stepping",
        }
    }

    fn started(self) -> &'static str {
        match self {
            Holder::PhotoQuality => "reference-changed-photo",
            Holder::Autotune => "reference-changed-autotune",
            Holder::DrawStepping => "reference-changed-stepping",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// Switched on, with what this computer cannot do of it.
    On(Vec<&'static str>),
    Off,
    Started(Holder),
    /// More that it cannot do, found later (the view grew).
    Lacking(Vec<&'static str>),
}

/// Frames after switching on before anything is judged: the Reference's
/// settings reach the renderer's targets and the sky first.
const SETTLE: u32 = 5;

/// What was so before, and what has been said since the Reference went on. The
/// first frame says nothing: a viewer that starts with the Reference on has not
/// switched it.
#[derive(Default)]
pub(super) struct Tracker {
    /// On or off, and which of [`HOLDERS`] were last seen changing the view.
    last: Option<(bool, [bool; 3])>,
    /// Frames since it went on.
    age: u32,
    /// The notice of switching on is still to give.
    announce: bool,
    /// What it cannot do was looked at since it went on.
    judged: bool,
    /// What it cannot do that was said (each once a time it is on).
    told: Vec<&'static str>,
    /// Autotune climbs and lowers again and again: said once a time it is on.
    autotune_told: bool,
}

impl Tracker {
    /// `holding`: which of [`HOLDERS`] change the view now. `lacking`: what
    /// this computer cannot do at the view's size now; None while that size
    /// is not the view's (a picture being taken).
    pub(super) fn update(&mut self, on: bool, holding: [bool; 3], lacking: Option<Vec<&'static str>>) -> Vec<Event> {
        let Some((was_on, mut held)) = self.last else {
            self.last = Some((on, if on { holding } else { [false; 3] }));
            self.autotune_told = on && holding[1];
            return Vec::new();
        };
        let mut out = Vec::new();
        if on != was_on {
            self.age = 0;
            self.announce = on;
            self.told.clear();
            self.judged = false;
            self.autotune_told = false;
            held = [false; 3];
            self.last = Some((on, held));
            if !on {
                out.push(Event::Off);
            }
        }
        if !on {
            return out;
        }
        self.age = self.age.saturating_add(1);
        if self.age < SETTLE {
            return out;
        }
        if let Some(lacking) = lacking {
            let new: Vec<_> = lacking.into_iter().filter(|k| !self.told.contains(k)).collect();
            self.told.extend(&new);
            let first = !std::mem::replace(&mut self.judged, true);
            if std::mem::take(&mut self.announce) {
                out.push(Event::On(new));
            // (started with the Reference on: what it lacked from the first
            // is as silent as the rest of that start)
            } else if !new.is_empty() && !first {
                out.push(Event::Lacking(new));
            }
        }
        if self.announce {
            return out;
        }
        // (switched on just now, whatever runs already is said too)
        for ((holder, is), was) in HOLDERS.into_iter().zip(holding).zip(held) {
            if is && !was {
                if holder == Holder::Autotune && std::mem::replace(&mut self.autotune_told, true) {
                    continue;
                }
                out.push(Event::Started(holder));
            }
        }
        self.last = Some((on, holding));
        out
    }

    /// Whether the Reference has been on long enough to be judged.
    pub(super) fn settled(&self) -> bool {
        self.age >= SETTLE || self.last.is_none_or(|(on, _)| !on)
    }
}

fn names(keys: &[&'static str]) -> String {
    let separator = aurora_i18n::text("reference-list-separator");
    keys.iter().map(|k| aurora_i18n::text(k)).collect::<Vec<_>>().join(separator)
}

/// Does Autotune hold a value of its own on screen? One that only measures,
/// or finds its target met, leaves the view as it was.
fn autotune_changes(s: &crate::settings::Settings) -> bool {
    s.autotune_hold.as_ref().is_some_and(|h| h.shown(s) != Tuned::read(s))
}

/// Which of [`HOLDERS`] change the view now.
fn holding(s: &crate::settings::Settings) -> [bool; 3] {
    [s.photo_held.is_some(), autotune_changes(s), s.draw_stepping.is_some()]
}

/// What the sign names on its second line: the holders, then the person's own
/// changes (a setting or a sky).
fn changed_names(holding: [bool; 3], own: bool) -> Vec<&'static str> {
    HOLDERS
        .into_iter()
        .zip(holding)
        .filter_map(|(h, is)| is.then_some(h.name()))
        .chain(own.then_some("reference-sign-own"))
        .collect()
}

/// Gap between the sign and the edge of its room.
const EDGE: f32 = 8.0;

/// The sign's top left corner: the first of a few places along the room's edges
/// where it covers no window; None where there is no such place.
fn free_place(room: egui::Rect, size: egui::Vec2, windows: &[egui::Rect]) -> Option<egui::Pos2> {
    let inner = room.shrink(EDGE);
    let (left, top) = (inner.left(), inner.top());
    let (right, bottom) = (inner.right() - size.x, inner.bottom() - size.y);
    let (middle_x, middle_y) = (inner.center().x - size.x / 2.0, inner.center().y - size.y / 2.0);
    [
        egui::pos2(middle_x, top),
        egui::pos2(left, top),
        egui::pos2(right, top),
        egui::pos2(middle_x, bottom),
        egui::pos2(left, bottom),
        egui::pos2(right, bottom),
        egui::pos2(left, middle_y),
        egui::pos2(right, middle_y),
    ]
    .into_iter()
    .find(|at| {
        let sign = egui::Rect::from_min_size(*at, size);
        !windows.iter().any(|w| w.intersects(sign))
    })
}

/// What is on screen for the person to press, as it was drawn last: windows,
/// and what opens over them (notices and their list, menus).
fn window_rects(ctx: &egui::Context, sign: egui::Id) -> Vec<egui::Rect> {
    let screen = ctx.content_rect();
    ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .iter()
            .filter(|l| matches!(l.order, egui::Order::Middle | egui::Order::Foreground) && l.id != sign)
            .filter_map(|l| m.area_rect(l.id))
            // (a layer over the whole screen is no window)
            .filter(|r| !r.contains_rect(screen))
            .collect()
    })
}

/// Draws the sign; true when it was pressed. Nothing while the interface is
/// hidden (mouselook too). Over the windows while it covers none, under them
/// where no place is free, so that it never keeps the user from a button.
fn reference_sign(ctx: &egui::Context, p: &Palette, room: egui::Rect, changed: &[&'static str], opens: bool) -> bool {
    if widgets::interface_hidden(ctx) {
        return false;
    }
    let id = egui::Id::unique("reference_sign");
    let size = ctx.memory(|m| m.area_rect(id)).map_or(egui::vec2(220.0, 30.0), |r| r.size());
    let place = free_place(room, size, &window_rects(ctx, id));
    let order = if place.is_some() {
        egui::Order::Foreground
    } else {
        egui::Order::Background
    };
    let at = place.unwrap_or_else(|| egui::pos2(room.center().x - size.x / 2.0, room.top() + EDGE));
    let mut pressed = false;
    egui::Area::new(id).fixed_pos(at).order(order).interactable(opens).show(ctx, |ui| {
        let shown = widgets::overlay(ui, p, egui::Margin::symmetric(10, 6), |ui| {
            let version = crate::looks::REFERENCE_VERSION;
            let title = aurora_i18n::tr!("reference-sign", version = version);
            ui.add(
                egui::Label::new(egui::RichText::new(title).size(12.0).color(p.ink))
                    .selectable(false)
                    .extend(),
            );
            if !changed.is_empty() {
                let what = names(changed);
                let line = aurora_i18n::tr!("reference-sign-changed", what = what);
                ui.add(
                    egui::Label::new(egui::RichText::new(line).size(12.0).color(p.muted))
                        .selectable(false)
                        .extend(),
                );
            }
        });
        if opens {
            pressed = shown
                .response
                .interact(egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(aurora_i18n::tr!("reference-sign-hint"))
                .clicked();
        }
    });
    pressed
}

impl App {
    /// The settings of the Reference this computer cannot do.
    pub(super) fn reference_skipped(renderer: &Renderer) -> Vec<&'static str> {
        skipped(Caps::of(renderer))
    }

    /// Each frame: the notices of what changed since the last one, and whether
    /// the user has changed the Reference.
    pub(super) fn reference_notices(&mut self, renderer: &Renderer) {
        let on = crate::looks::reference_on(&self.settings);
        let lacking = (on && self.snapshots.capturing.is_none()).then(|| Self::reference_skipped(renderer));
        let events = self.reference_tracker.update(on, holding(&self.settings), lacking);
        // (the comparison writes the settings out: a few times a second)
        if !on || !self.reference_tracker.settled() {
            self.reference_own = (false, None);
        } else if self.reference_own.1.is_none_or(|at| at.elapsed() >= Duration::from_millis(250)) {
            let own = self.reference_state() == reference_state::ReferenceState::Based;
            self.reference_own = (own, Some(Instant::now()));
        }
        for event in events {
            let changed = || aurora_i18n::tr!("reference-changed-title").to_string();
            let skipped_line = |lacking: &[&'static str]| {
                let settings = names(lacking);
                aurora_i18n::tr!("reference-on-skipped", settings = settings).to_string()
            };
            let (title, body) = match event {
                Event::On(lacking) => {
                    let version = crate::looks::REFERENCE_VERSION;
                    let mut body = aurora_i18n::tr!("reference-on-body").to_string();
                    if !lacking.is_empty() {
                        let space = aurora_i18n::text("reference-sentence-separator");
                        body = format!("{body}{space}{}", skipped_line(&lacking));
                    }
                    (aurora_i18n::tr!("reference-on-title", version = version).to_string(), body)
                }
                Event::Off => (
                    aurora_i18n::tr!("reference-off-title").to_string(),
                    aurora_i18n::tr!("reference-off-body").to_string(),
                ),
                Event::Started(holder) => (changed(), aurora_i18n::text(holder.started()).to_string()),
                Event::Lacking(lacking) => (aurora_i18n::tr!("reference-lacking-title").to_string(), skipped_line(&lacking)),
            };
            self.world.notifications.push(
                crate::world::notifications::Kind::Info,
                title,
                body,
                crate::world::notifications::Data::None,
            );
        }
    }

    /// The sign over the world while the Reference is on. A press opens Looks,
    /// where it is switched off; not in the full-frame photo view
    /// (`opens` false), which does not draw that window.
    pub(super) fn show_reference_sign(&mut self, ctx: &egui::Context, p: &Palette, opens: bool) {
        let in_photo = self.snapshots.capturing.is_some_and(|c| c.interface);
        if !crate::looks::reference_on(&self.settings) || in_photo {
            return;
        }
        let changed = changed_names(holding(&self.settings), self.reference_own.0);
        // the full-frame photo view has no bars
        let room = if opens {
            crate::ui::layout::work_area(ctx)
        } else {
            ctx.content_rect()
        };
        if reference_sign(ctx, p, room, &changed, opens) {
            widgets::open_floater(&self.egui_ctx, "aurora_looks", &mut self.panels.looks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Caps = Caps {
        exact_order: true,
        probe_slots: 128,
        anisotropy: true,
    };

    #[test]
    fn nothing_is_skipped_on_a_computer_that_can_do_all() {
        assert!(skipped(ALL).is_empty());
        // (what the list rests on: a Reference that stops asking one of
        // these needs no entry for it)
        assert!(ASKS.exact_order);
        assert_eq!((ASKS.probes, ASKS.anisotropy), (128, 8));
    }

    #[test]
    fn each_missing_ability_is_named_as_preferences_names_it() {
        let lacks = Caps {
            exact_order: false,
            probe_slots: 96,
            anisotropy: false,
        };
        let keys = skipped(lacks);
        assert_eq!(
            keys,
            [
                "ui-options-blend-order",
                "ui-options-probe-count",
                "ui-options-anisotropic-filtering"
            ]
        );
        for key in keys {
            assert_ne!(aurora_i18n::text_in("en", key), key);
        }
        assert_eq!(skipped(Caps { probe_slots: 96, ..ALL }), ["ui-options-probe-count"]);
    }

    /// Frames until what was switched is judged.
    fn settle(t: &mut Tracker, on: bool, holding: [bool; 3], lacking: &[&'static str]) -> Vec<Event> {
        (0..SETTLE).flat_map(|_| t.update(on, holding, Some(lacking.to_vec()))).collect()
    }

    #[test]
    fn switching_is_said_once_and_a_start_with_it_on_is_not() {
        let none = [false; 3];
        let mut t = Tracker::default();
        assert!(settle(&mut t, true, none, &[]).is_empty());
        assert!(settle(&mut t, true, none, &[]).is_empty());
        assert_eq!(t.update(false, none, None), [Event::Off]);
        assert_eq!(settle(&mut t, true, none, &[]), [Event::On(vec![])]);
        assert!(settle(&mut t, true, none, &[]).is_empty());
    }

    #[test]
    fn what_starts_under_the_reference_is_said_and_not_what_runs_without_it() {
        let photo = [true, false, false];
        let mut t = Tracker::default();
        t.update(false, [false; 3], None);
        assert!(t.update(false, photo, None).is_empty());
        // switched on while it already runs
        assert_eq!(
            settle(&mut t, true, photo, &[]),
            [Event::On(vec![]), Event::Started(Holder::PhotoQuality)]
        );
        assert!(t.update(true, photo, Some(vec![])).is_empty());
        assert_eq!(
            t.update(true, [true, true, true], Some(vec![])),
            [Event::Started(Holder::Autotune), Event::Started(Holder::DrawStepping)]
        );
        assert!(t.update(true, [false; 3], Some(vec![])).is_empty());
        assert_eq!(t.update(true, photo, Some(vec![])), [Event::Started(Holder::PhotoQuality)]);
    }

    #[test]
    fn autotune_already_running_is_said_once_each_time_the_reference_is_on() {
        let autotune = [false, true, false];
        let mut t = Tracker::default();
        t.update(false, autotune, None);
        let said = [Event::On(vec![]), Event::Started(Holder::Autotune)];
        assert_eq!(settle(&mut t, true, autotune, &[]), said);
        // it gives back, then lowers again
        assert!(t.update(true, [false; 3], Some(vec![])).is_empty());
        assert!(t.update(true, autotune, Some(vec![])).is_empty());
        t.update(false, autotune, None);
        assert_eq!(settle(&mut t, true, autotune, &[]), said);
    }

    #[test]
    fn what_the_view_grows_out_of_is_said_once() {
        let order = "ui-options-blend-order";
        let mut t = Tracker::default();
        t.update(false, [false; 3], None);
        assert_eq!(settle(&mut t, true, [false; 3], &[]), [Event::On(vec![])]);
        // while a picture is taken the size is not the view's
        assert!(t.update(true, [false; 3], None).is_empty());
        assert_eq!(t.update(true, [false; 3], Some(vec![order])), [Event::Lacking(vec![order])]);
        assert!(t.update(true, [false; 3], Some(vec![])).is_empty());
        assert!(t.update(true, [false; 3], Some(vec![order])).is_empty());
    }

    #[test]
    fn the_draw_distance_steps_change_the_view() {
        let mut s = crate::settings::Settings::default();
        assert_eq!(holding(&s), [false; 3]);
        s.draw_stepping = Some(crate::settings::draw_stepping::Stepping {
            user: 128.0,
            step: 32.0,
            next: Instant::now(),
        });
        assert_eq!(holding(&s), [false, false, true]);
        assert_eq!(
            changed_names(holding(&s), true),
            ["ui-options-draw-distance-stepping", "reference-sign-own"]
        );
    }

    #[test]
    fn autotune_values_kept_under_the_reference_stay_a_change() {
        let mut s = crate::settings::Settings::default();
        crate::looks::set_reference(&mut s, true);
        assert!(!crate::looks::changed_from_reference(&s));
        let mut hold = crate::settings::autotune::Hold::new(&s);
        let mut lower = Tuned::read(&s);
        lower.draw_distance -= 32.0;
        lower.max_avatars -= 2;
        hold.write(&mut s, lower);
        // "Keep these settings" lets the hold go and leaves the values
        s.autotune_hold = None;
        assert!(crate::looks::changed_from_reference(&s));
    }

    #[test]
    fn the_sign_takes_a_free_place_and_none_over_a_window() {
        let room = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0));
        let size = egui::vec2(200.0, 30.0);
        assert_eq!(free_place(room, size, &[]), Some(egui::pos2(400.0, 8.0)));
        // a window's close button under the top's middle
        let window = egui::Rect::from_min_size(egui::pos2(250.0, 0.0), egui::vec2(300.0, 300.0));
        assert_eq!(free_place(room, size, &[window]), Some(egui::pos2(8.0, 8.0)));
        assert_eq!(free_place(room, size, &[room]), None);
    }

    /// One frame of a 1000 by 600 screen with the sign on it.
    fn frame(ctx: &egui::Context, events: Vec<egui::Event>) -> bool {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let p = crate::theme::Theme::default().palette();
        let mut pressed = false;
        crate::ui::login::test_output(ctx.run_ui(input, |ui| pressed = reference_sign(ui.ctx(), &p, screen, &[], true)));
        pressed
    }

    fn press_at(ctx: &egui::Context, at: egui::Pos2) -> bool {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let a = frame(ctx, vec![egui::Event::PointerMoved(at)]);
        let b = frame(ctx, vec![button(true)]);
        let c = frame(ctx, vec![button(false)]);
        a || b || c
    }

    #[test]
    fn a_press_on_the_sign_is_taken_and_none_while_the_interface_is_hidden() {
        let ctx = egui::Context::default();
        frame(&ctx, Vec::new());
        frame(&ctx, Vec::new());
        let id = egui::Id::unique("reference_sign");
        let at = ctx.memory(|m| m.area_rect(id)).map(|r| r.center()).unwrap_or_default();
        assert!(press_at(&ctx, at));
        assert!(!press_at(&ctx, egui::pos2(500.0, 400.0)));
        widgets::hide_windows(&ctx, true, widgets::HideKeep::None);
        frame(&ctx, Vec::new());
        assert!(!press_at(&ctx, at));
    }

    #[test]
    fn the_sign_keeps_off_what_opens_over_the_windows() {
        let ctx = egui::Context::default();
        let toast = egui::Id::unique("toast");
        for _ in 0..2 {
            crate::ui::login::test_output(ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::Area::new(toast)
                    .order(egui::Order::Foreground)
                    .fixed_pos(egui::pos2(100.0, 50.0))
                    .show(ui.ctx(), |ui| {
                        ui.allocate_space(egui::vec2(200.0, 40.0));
                    });
            }));
        }
        let seen = window_rects(&ctx, egui::Id::unique("reference_sign"));
        assert!(seen.iter().any(|r| r.contains(egui::pos2(150.0, 60.0))), "{seen:?}");
    }

    #[test]
    fn what_the_computer_lacks_from_the_start_is_silent_also_when_read_late() {
        let mut t = Tracker::default();
        for _ in 0..=SETTLE + 2 {
            assert!(t.update(true, [false; 3], None).is_empty());
        }
        assert!(t.update(true, [false; 3], Some(vec!["a"])).is_empty());
        assert_eq!(t.update(true, [false; 3], Some(vec!["a", "b"])), vec![Event::Lacking(vec!["b"])]);
    }

    #[test]
    fn autotune_counts_only_while_a_value_of_its_own_is_on_screen() {
        let mut s = crate::settings::Settings::default();
        assert!(!autotune_changes(&s));
        let mut hold = crate::settings::autotune::Hold::new(&s);
        s.autotune_hold = Some(hold);
        assert!(!autotune_changes(&s));
        let mut lower = Tuned::read(&s);
        lower.draw_distance -= 32.0;
        hold.write(&mut s, lower);
        s.autotune_hold = Some(hold);
        assert!(autotune_changes(&s));
    }

    #[test]
    fn every_name_and_notice_has_a_text() {
        for h in HOLDERS {
            for key in [h.name(), h.started()] {
                assert_ne!(aurora_i18n::text_in("en", key), key);
            }
        }
    }
}
