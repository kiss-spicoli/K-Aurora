//! The Looks window: the Calibration Reference on or off, the balance of
//! sunlight against ambient light, and the user's saved looks (looks.rs).

use super::widgets;
use crate::looks::store::Store;
use crate::looks::{Compared, Held, NotLoaded, SavedLook};
use crate::settings::Settings;
use crate::theme::Palette;
use serde_json::Value;
use std::collections::HashMap;

const WINDOW_SIZE: egui::Vec2 = egui::vec2(340.0, 460.0);

/// What the window keeps between frames.
#[derive(Debug, Clone, Default)]
pub struct State {
    /// The name being typed for a new saved look.
    name: String,
    /// The saved look whose delete button was pressed once.
    deleting: Option<String>,
    /// The sky, the water the look last saved or loaded lacks (set by the
    /// app).
    pub not_kept: (bool, bool),
    /// What the last save, load or delete could not do (set by the app).
    pub notice: Option<String>,
    /// The saved look whose differences are shown.
    comparing: Option<String>,
    /// The saved look it is compared with; None: the Reference.
    against: Option<String>,
    /// Preferences' label of each setting, in `words_language`.
    words: HashMap<String, String>,
    words_language: String,
    /// The comparison shown, worked out again when the looks or the choice
    /// change.
    compared: Option<(Comparison, Result<Compared, NotLoaded>)>,
}

/// What a comparison was worked out of: the looks compared, the files'
/// revision, and the two as settings.json holds them, where older ones are.
type Comparison = (String, Option<String>, u64, [Option<SavedLook>; 2]);

/// What the window asks for.
#[derive(Debug, Default)]
pub struct Outcome {
    /// A setting changed.
    pub changed: bool,
    /// Save the look shown under this name (the app adds the sky).
    pub save: Option<String>,
    /// Load this saved look (the app applies its sky).
    pub apply: Option<String>,
    /// Forget this saved look.
    pub delete: Option<String>,
    /// Save this saved look to a file of the user's choosing.
    pub export: Option<String>,
    /// Load a look from a file.
    pub import: bool,
}

/// Draw the window.
pub fn show(ctx: &egui::Context, p: &Palette, s: &mut Settings, store: &Store, state: &mut State, open: &mut bool) -> Outcome {
    if !*open {
        return Outcome::default();
    }
    let pos = egui::pos2(ctx.content_rect().left() + 40.0, ctx.content_rect().top() + 90.0);
    widgets::Floater::new("aurora_looks", aurora_i18n::tr!("looks-title"), pos, WINDOW_SIZE)
        .show(ctx, p, open, |ui| body(ui, p, s, store, state))
        .unwrap_or_default()
}

fn body(ui: &mut egui::Ui, p: &Palette, s: &mut Settings, store: &Store, state: &mut State) -> Outcome {
    let mut changed = false;
    let (mut save, mut apply, mut delete) = (None, None, None);
    // the reference first, at the very top
    let mut on = crate::looks::reference_on(s);
    if widgets::switch_labeled(ui, p, &mut on, aurora_i18n::tr!("looks-reference")).changed() {
        crate::looks::set_reference(s, on);
        changed = true;
    }
    ui.weak(aurora_i18n::tr!("looks-reference-hint"));
    ui.add_space(8.0);
    widgets::divider(ui, p);

    ui.strong(aurora_i18n::tr!("looks-balance"));
    for (label, value) in [
        (aurora_i18n::tr!("looks-sun-gain"), &mut s.sun_gain),
        (aurora_i18n::tr!("looks-ambient-gain"), &mut s.ambient_gain),
        (aurora_i18n::tr!("looks-reflection-gain"), &mut s.reflection_gain),
    ] {
        ui.label(label);
        changed |= ui
            .add(egui::Slider::new(value, crate::looks::GAIN_RANGE).step_by(0.05).fixed_decimals(2))
            .changed();
    }
    ui.horizontal(|ui| {
        if let Some(stops) = crate::looks::contrast_stops(s.sun_gain, s.ambient_gain) {
            ui.weak(aurora_i18n::tr!("looks-contrast", stops = format!("{stops:+.1}")));
        }
        if ui.button(aurora_i18n::tr!("looks-reset")).clicked() {
            (s.sun_gain, s.ambient_gain, s.reflection_gain) = (1.0, 1.0, 1.0);
            changed = true;
        }
    });
    ui.add_space(8.0);
    widgets::divider(ui, p);

    if let Some(name) = state.comparing.clone() {
        let export = differences(ui, p, s, store, state, &name).then_some(name);
        return Outcome {
            changed,
            export,
            ..Outcome::default()
        };
    }

    ui.strong(aurora_i18n::tr!("looks-saved"));
    ui.horizontal(|ui| {
        widgets::text_field(ui, true, &mut state.name, |b, _| {
            egui::TextEdit::singleline(b)
                .hint_text(aurora_i18n::tr!("looks-name-hint"))
                .desired_width(200.0)
        });
        let name = state.name.trim().to_owned();
        let label = if s.looks.contains_key(&name) || store.get(&name).is_some() {
            aurora_i18n::tr!("looks-replace")
        } else {
            aurora_i18n::tr!("looks-save")
        };
        if ui.add_enabled(!name.is_empty(), egui::Button::new(label)).clicked() {
            save = Some(name);
            state.name.clear();
        }
    });
    let import = ui.button(aurora_i18n::tr!("looks-import")).clicked();
    not_kept(ui, state.not_kept);
    if let Some(notice) = &state.notice {
        ui.weak(notice);
    }
    if !store.unread.is_empty() {
        ui.weak(aurora_i18n::tr!("looks-unread", files = store.unread.join(", ")));
    }
    let names = crate::looks::names(s, store);
    if names.is_empty() {
        ui.weak(aurora_i18n::tr!("looks-none"));
    }
    crate::ui::scroll_area::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for name in names {
                ui.horizontal(|ui| {
                    if ui.button(aurora_i18n::tr!("looks-apply")).clicked() {
                        apply = Some(name.clone());
                    }
                    // a second press deletes
                    let asked = state.deleting.as_deref() == Some(name.as_str());
                    let label = if asked {
                        aurora_i18n::tr!("looks-delete-confirm")
                    } else {
                        aurora_i18n::tr!("looks-delete")
                    };
                    if ui.button(aurora_i18n::tr!("looks-differences")).clicked() {
                        state.comparing = Some(name.clone());
                        state.against = None;
                    }
                    if ui.button(label).clicked() {
                        if asked {
                            delete = Some(name.clone());
                            state.deleting = None;
                        } else {
                            state.deleting = Some(name.clone());
                        }
                    }
                    ui.label(&name);
                });
            }
        });
    Outcome {
        changed,
        save,
        apply,
        delete,
        export: None,
        import,
    }
}

/// Say which of the sky and water a look lacks.
fn not_kept(ui: &mut egui::Ui, (sky, water): (bool, bool)) {
    if sky {
        ui.weak(aurora_i18n::tr!("looks-sky-not-kept"));
    }
    if water {
        ui.weak(aurora_i18n::tr!("looks-water-not-kept"));
    }
}

/// What the saved look `name` changes, against the Reference or another
/// saved look. True: save the look to a file.
fn differences(ui: &mut egui::Ui, p: &Palette, s: &Settings, store: &Store, state: &mut State, name: &str) -> bool {
    let language = aurora_i18n::language().to_string();
    if state.words.is_empty() || state.words_language != language {
        state.words = crate::ui::options::describe_settings()
            .into_iter()
            .map(|(path, label, _)| (path, label))
            .collect();
        state.words_language = language;
    }
    ui.horizontal(|ui| {
        if ui.button(aurora_i18n::tr!("looks-back")).clicked() {
            state.comparing = None;
            state.compared = None;
        }
        ui.strong(name);
    });
    let export = ui
        .button(aurora_i18n::tr!("looks-export"))
        .on_hover_text(aurora_i18n::tr!("looks-export-tip"))
        .clicked();
    let reference = aurora_i18n::tr!("looks-reference");
    let other = state.against.clone().unwrap_or_else(|| reference.to_string());
    ui.horizontal(|ui| {
        ui.label(aurora_i18n::tr!("looks-compared-with"));
        egui::ComboBox::from_id_salt("looks_against")
            .selected_text(other.as_str())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.against, None, reference.to_string());
                for look in crate::looks::names(s, store) {
                    if look != name {
                        ui.selectable_value(&mut state.against, Some(look.clone()), look);
                    }
                }
            });
    });
    if let Some(notice) = &state.notice {
        ui.weak(notice);
    }
    widgets::divider(ui, p);
    let older = [Some(name), state.against.as_deref()].map(|look| look.and_then(|look| s.looks.get(look)));
    let same = state.compared.as_ref().is_some_and(|((left, right, revision, held), _)| {
        left == name && *right == state.against && *revision == store.revision() && held.iter().map(Option::as_ref).eq(older)
    });
    if !same {
        let key = (
            name.to_owned(),
            state.against.clone(),
            store.revision(),
            older.map(|look| look.cloned()),
        );
        let found = crate::looks::compare(s, store, name, state.against.as_deref());
        state.compared = Some((key, found));
    }
    let Some((_, found)) = &state.compared else {
        return export;
    };
    let found = match found {
        Ok(found) => found,
        &Err(NotLoaded::Base(version)) => {
            ui.weak(aurora_i18n::tr!("looks-unknown-reference", version = version.to_string()));
            return export;
        }
        Err(NotLoaded::Unknown) => {
            // deleted while shown: the look itself, or only the other
            if crate::looks::names(s, store).iter().any(|look| look == name) {
                state.against = None;
            } else {
                state.comparing = None;
            }
            return export;
        }
    };
    not_kept(ui, found.not_kept);
    if found.rows.is_empty() && !found.skies_differ && !found.waters_differ {
        ui.weak(aurora_i18n::tr!("looks-no-difference"));
    }
    crate::ui::scroll_area::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if found.skies_differ {
                ui.label(aurora_i18n::tr!("looks-skies-differ"));
            }
            if found.waters_differ {
                ui.label(aurora_i18n::tr!("looks-waters-differ"));
            }
            for row in &found.rows {
                ui.label(state.words.get(&row.path).unwrap_or(&row.path));
                for (side, value) in [(name, &row.left), (other.as_str(), &row.right)] {
                    ui.weak(aurora_i18n::tr!("looks-value", look = side, value = shown(value)));
                }
            }
        });
    export
}

/// A value as the list shows it.
pub fn shown(held: &Held) -> String {
    const LONGEST: usize = 40;
    let value = match held {
        Held::Value(value) => Some(value),
        Held::NotSet => None,
        Held::Unreadable => return aurora_i18n::tr!("looks-unreadable").to_string(),
        Held::Still => return aurora_i18n::tr!("looks-still").to_string(),
    };
    match value {
        None => aurora_i18n::tr!("looks-not-set").to_string(),
        Some(Value::Null) => aurora_i18n::tr!("looks-empty").to_string(),
        Some(Value::Bool(true)) => aurora_i18n::tr!("looks-on").to_string(),
        Some(Value::Bool(false)) => aurora_i18n::tr!("looks-off").to_string(),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(x) if n.is_f64() => {
                let text = format!("{x:.3}");
                text.trim_end_matches('0').trim_end_matches('.').to_owned()
            }
            _ => n.to_string(),
        },
        Some(Value::String(text)) => text.clone(),
        Some(other) => {
            let text = other.to_string();
            match text.char_indices().nth(LONGEST) {
                Some((end, _)) => format!("{}…", &text[..end]),
                None => text,
            }
        }
    }
}
