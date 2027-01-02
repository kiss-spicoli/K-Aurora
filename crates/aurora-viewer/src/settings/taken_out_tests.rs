//! What Aurora had and has no more, in files saved while it had it: they open
//! without an error, what is gone is left out and the rest stays. So far the
//! My Lights window, its row of the main menu and its file
//! (`my_lights.json`). Every file here is made up.

use super::{Settings, backup::Backup};
use crate::keybinds::{Binding, Input};
use crate::ui::skin::{Layout, ToolButton};
use crate::ui::toolbar::profile;
use crate::ui::toolbar::selection::{Selection, Source};
use serde_json::{Value, json};
use uuid::Uuid;
use winit::keyboard::KeyCode;

/// My Lights' window and its row of the main menu, as a toolbar holds them.
const GONE: [&str; 2] = ["my_lights", "menu:common-world/toolbar-command-my-lights"];

/// A folder of its own, removed at the end.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new() -> Folder {
        let dir = std::env::temp_dir().join(format!("aurora-taken-out-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("scratch folder");
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn button(command: &str) -> Value {
    json!({"icon": "", "command": command, "tooltip": ""})
}

/// Bars, a drawer and keys, with My Lights among them or without.
fn bars(with: bool) -> Value {
    let list = |gone: &str, kept: &str| {
        let commands = if with { vec![gone, kept] } else { vec![kept] };
        Value::from(commands.into_iter().map(button).collect::<Vec<_>>())
    };
    let key = |code| {
        let binding = Binding {
            input: Input::key(code),
            ctrl: false,
            shift: false,
            alt: false,
        };
        serde_json::to_value(binding).expect("json")
    };
    let mut shortcuts = json!({"people": key(KeyCode::F6)});
    if with {
        shortcuts[GONE[0]] = key(KeyCode::F7);
    }
    json!({
        "buttons": list(GONE[0], "people"),
        "left": list(GONE[1], "radar"),
        "right": [button("drawer:made-up")],
        "drawers": {"drawer:made-up": {"buttons": list(GONE[0], "inventory")}},
        "shortcuts": shortcuts,
    })
}

/// A made-up settings file with these bars and this interface, read.
fn load(dir: &Folder, toolbar: Value, selection: Value) -> Settings {
    let mut value = serde_json::to_value(Settings::default()).expect("json");
    value["draw_distance"] = json!(200.0);
    value["toolbar_common"] = toolbar;
    value["toolbar_selection"] = selection;
    value["snapshot"]["viewfinder"]["hidden_buttons"] = json!(["my-lights", "poser"]);
    let path = dir.0.join("settings.json");
    std::fs::write(&path, serde_json::to_vec(&value).expect("json")).expect("made-up settings");
    Settings::load_from(&path)
}

#[test]
fn settings_and_toolbars_saved_with_my_lights_open_without_them() {
    let dir = Folder::new();
    let with = load(&dir, bars(true), Value::Null);
    let without = load(&dir, bars(false), Value::Null);
    assert_eq!(with.draw_distance, 200.0);
    assert!(with.toolbar.is_some());
    assert_eq!(with.toolbar, without.toolbar, "what is gone is left out, the rest stays");
    assert!(with.snapshot.viewfinder.hidden_buttons.contains("poser"));
}

#[test]
fn an_interface_saved_with_my_lights_is_not_edited_by_their_going() {
    let dir = Folder::new();
    let layout = Layout::default();
    let clean = load(&dir, bars(false), Value::Null).toolbar.expect("bars");
    let mut selection = serde_json::to_value(Selection {
        source: Source::Personal {
            item: Uuid::from_u128(1),
            name: "made up".into(),
            owner: Uuid::nil(),
        },
        baseline: profile::snapshot(&clean, &layout, true),
        revision: 1,
    })
    .expect("json");
    let saved = selection["baseline"]["toolbar"]["buttons"].as_array_mut().expect("bottom bar");
    saved.push(button(GONE[0]));
    let settings = load(&dir, bars(true), selection);
    let current = profile::snapshot(settings.toolbar.as_ref().expect("bars"), &layout, true);
    assert!(settings.toolbar_selection.expect("kept").untouched(&current));
}

#[test]
fn an_interface_applied_with_my_lights_puts_no_dead_button_on_a_bar() {
    let dir = Folder::new();
    let layout = Layout::default();
    let mut settings = load(&dir, bars(false), Value::Null);
    let mut saved = profile::snapshot(settings.toolbar.as_ref().expect("bars"), &layout, true);
    saved.toolbar.buttons.as_mut().expect("bottom bar").push(ToolButton {
        icon: String::new(),
        command: GONE[0].into(),
        tooltip: String::new(),
    });
    profile::apply(saved, &mut settings);
    assert!(!settings.toolbar.expect("bars").placed(GONE[0], &layout));
}

#[test]
fn the_saved_file_of_my_lights_is_neither_taken_nor_written() {
    let dir = Folder::new();
    let account = Uuid::from_u128(7);
    let folder = dir.0.join("accounts").join(account.to_string());
    std::fs::create_dir_all(&folder).expect("account folder");
    let file = folder.join("my_lights.json");
    let made_up = br#"{"lights":[{"name":"made up"}]}"#;
    std::fs::write(&file, made_up).expect("made-up lights");
    let mut backup = Backup::new(&Settings::default(), None);
    backup.read_files(&dir.0);
    let bytes = backup.to_bytes().expect("backup");
    assert!(!String::from_utf8_lossy(&bytes).contains("my_lights.json"));
    // a backup made before, which holds it, restored
    let mut old: Value = serde_json::from_slice(&bytes).expect("json");
    old["accounts"][account.to_string()]["my_lights.json"] = json!("{}");
    let old = Backup::parse(&serde_json::to_vec(&old).expect("json")).expect("a backup");
    old.write_accounts(&dir.0, None).expect("restored");
    assert_eq!(std::fs::read(&file).expect("still there"), made_up);
}
