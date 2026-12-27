//! The Calibration Reference says that it is on: a sign over the world while it
//! is, a notice when it goes on and off, and when the photo quality, Autotune
//! or the draw distance stepping start to change the view under it. What this
//! computer cannot do of it is named in the notice, the About page and the bug
//! report.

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
            exact_order: renderer.blend_exact_supported(),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    On,
    Off,
    Started(Holder),
}

/// What was so the frame before. The first frame says nothing: a viewer that
/// starts with the Reference on has not switched it.
#[derive(Default)]
pub(super) struct Tracker(Option<(bool, [bool; 3])>);

impl Tracker {
    /// `holding`: which of [`HOLDERS`] change the view now.
    pub(super) fn update(&mut self, on: bool, holding: [bool; 3]) -> Vec<Event> {
        let now = (on, if on { holding } else { [false; 3] });
        let Some((was_on, held)) = self.0.replace(now) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if on != was_on {
            out.push(if on { Event::On } else { Event::Off });
        }
        // (switched on just now, whatever runs already is said too)
        for ((holder, is), was) in HOLDERS.into_iter().zip(now.1).zip(held) {
            if is && !was {
                out.push(Event::Started(holder));
            }
        }
        out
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

impl App {
    fn reference_holding(&self) -> [bool; 3] {
        [
            self.settings.photo_held.is_some(),
            autotune_changes(&self.settings),
            self.settings.draw_stepping.is_some(),
        ]
    }

    /// The settings of the Reference this computer cannot do.
    pub(super) fn reference_skipped(renderer: &Renderer) -> Vec<&'static str> {
        skipped(Caps::of(renderer))
    }

    /// Each frame: the notices of what changed since the last one.
    pub(super) fn reference_notices(&mut self, renderer: &Renderer) {
        let on = crate::looks::reference_on(&self.settings);
        let holding = self.reference_holding();
        for event in self.reference_tracker.update(on, holding) {
            let (title, body) = match event {
                Event::On => {
                    let version = crate::looks::REFERENCE_VERSION;
                    let mut body = aurora_i18n::tr!("reference-on-body").to_string();
                    let lacking = Self::reference_skipped(renderer);
                    if !lacking.is_empty() {
                        let settings = names(&lacking);
                        let space = aurora_i18n::text("reference-sentence-separator");
                        body = format!("{body}{space}{}", aurora_i18n::tr!("reference-on-skipped", settings = settings));
                    }
                    (aurora_i18n::tr!("reference-on-title", version = version).to_string(), body)
                }
                Event::Off => (
                    aurora_i18n::tr!("reference-off-title").to_string(),
                    aurora_i18n::tr!("reference-off-body").to_string(),
                ),
                Event::Started(holder) => (
                    aurora_i18n::tr!("reference-changed-title").to_string(),
                    aurora_i18n::text(holder.started()).to_string(),
                ),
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
        if !crate::looks::reference_on(&self.settings) || in_photo || widgets::interface_hidden(ctx) {
            return;
        }
        let holding = self.reference_holding();
        let changed: Vec<&str> = HOLDERS
            .into_iter()
            .zip(holding)
            .filter_map(|(h, is)| is.then_some(h.name()))
            .collect();
        // over the windows, so that none hides it, and at the top's middle,
        // where no window's title or buttons are when it opens. The full-frame
        // photo view has no bars, and the sign takes no press there
        let room = if opens {
            crate::ui::layout::work_area(ctx)
        } else {
            ctx.content_rect()
        };
        let mut pressed = false;
        egui::Area::new(egui::Id::unique("reference_sign"))
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(room.center_top() + egui::vec2(0.0, 8.0))
            .order(egui::Order::Foreground)
            .interactable(opens)
            .show(ctx, |ui| {
                let shown = widgets::overlay(ui, p, egui::Margin::symmetric(10, 6), |ui| {
                    let version = crate::looks::REFERENCE_VERSION;
                    let title = aurora_i18n::tr!("reference-sign", version = version);
                    ui.add(egui::Label::new(egui::RichText::new(title).size(12.0).color(p.ink)).selectable(false).extend());
                    if !changed.is_empty() {
                        let what = names(&changed);
                        let line = aurora_i18n::tr!("reference-sign-changed", what = what);
                        ui.add(egui::Label::new(egui::RichText::new(line).size(12.0).color(p.muted)).selectable(false).extend());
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
        if pressed {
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

    #[test]
    fn switching_is_said_once_and_a_start_with_it_on_is_not() {
        let none = [false; 3];
        let mut t = Tracker::default();
        assert!(t.update(true, none).is_empty());
        assert!(t.update(true, none).is_empty());
        assert_eq!(t.update(false, none), [Event::Off]);
        assert_eq!(t.update(true, none), [Event::On]);
    }

    #[test]
    fn what_starts_under_the_reference_is_said_and_not_what_runs_without_it() {
        let photo = [true, false, false];
        let mut t = Tracker::default();
        t.update(false, [false; 3]);
        assert!(t.update(false, photo).is_empty());
        // switched on while it already runs
        assert_eq!(t.update(true, photo), [Event::On, Event::Started(Holder::PhotoQuality)]);
        assert!(t.update(true, photo).is_empty());
        assert_eq!(
            t.update(true, [true, true, true]),
            [Event::Started(Holder::Autotune), Event::Started(Holder::DrawStepping)]
        );
        assert!(t.update(true, [false; 3]).is_empty());
        assert_eq!(t.update(true, photo), [Event::Started(Holder::PhotoQuality)]);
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
