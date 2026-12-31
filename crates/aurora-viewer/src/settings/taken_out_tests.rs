//! What Aurora had and has no more, in files saved while it had it: they open
//! without an error, what is gone is left out and the rest stays. So far the
//! My Lights window and its file (`my_lights.json`). Every file here is made
//! up.

use super::{Settings, backup::Backup};
use uuid::Uuid;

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

#[test]
fn settings_and_toolbars_saved_with_my_lights_open_without_them() {
    let dir = Folder::new();
    let path = dir.0.join("settings.json");
    let button = |command: &&str| serde_json::json!({"icon": "", "command": command, "tooltip": ""});
    let load = |bottom: &[&str], left: &[&str], block: &[&str]| {
        let mut value = serde_json::to_value(Settings::default()).expect("json");
        value["draw_distance"] = serde_json::json!(200.0);
        value["toolbar_common"] = serde_json::json!({
            "buttons": bottom.iter().map(button).collect::<Vec<_>>(),
            "left": left.iter().map(button).collect::<Vec<_>>(),
            "right": block.iter().map(button).collect::<Vec<_>>(),
        });
        value["snapshot"]["viewfinder"]["hidden_buttons"] = serde_json::json!(["my-lights", "poser"]);
        std::fs::write(&path, serde_json::to_vec(&value).expect("json")).expect("made-up settings");
        Settings::load_from(&path)
    };
    let with = load(&["people", "my_lights", "inventory"], &["my_lights", "radar"], &["my_lights"]);
    let without = load(&["people", "inventory"], &["radar"], &[]);
    assert_eq!(with.draw_distance, 200.0);
    assert!(with.toolbar.is_some());
    assert_eq!(with.toolbar, without.toolbar, "the button is left out, the rest stays");
    assert!(with.snapshot.viewfinder.hidden_buttons.contains("poser"));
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
    let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    old["accounts"][account.to_string()]["my_lights.json"] = serde_json::json!("{}");
    let old = Backup::parse(&serde_json::to_vec(&old).expect("json")).expect("a backup");
    old.write_accounts(&dir.0, None).expect("restored");
    assert_eq!(std::fs::read(&file).expect("still there"), made_up);
}
