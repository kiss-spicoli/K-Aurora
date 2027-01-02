//! Every source file that sends a web request which changes something, with
//! how it is safe while a local stand-in is driven (hold.rs). A new request
//! fails this test until it is looked at and listed.

use std::path::Path;

/// (file under `crates/`, requests in it, why it is safe)
const KNOWN: &[(&str, usize, &str)] = &[
    ("aurora-net/src/abuse_report.rs", 4, "command hold"),
    ("aurora-net/src/bridge.rs", 1, "command hold"),
    ("aurora-net/src/bridge/query.rs", 1, "command hold"),
    (
        "aurora-net/src/caps.rs",
        6,
        "the helpers, counted where they are called; the seed and event queue are reads",
    ),
    ("aurora-net/src/currency.rs", 1, "command hold"),
    ("aurora-net/src/experience.rs", 3, "command hold"),
    ("aurora-net/src/home.rs", 1, "command hold"),
    ("aurora-net/src/inventory/mesh_upload.rs", 2, "command hold"),
    ("aurora-net/src/inventory/operations.rs", 11, "command hold; fetches are reads"),
    ("aurora-net/src/inventory/orphans.rs", 1, "read"),
    ("aurora-net/src/inventory/thumbnail.rs", 2, "command hold"),
    ("aurora-net/src/inventory/upload.rs", 3, "command hold"),
    ("aurora-net/src/local_bakes.rs", 2, "command hold"),
    ("aurora-net/src/login.rs", 1, "login: nobody is adopted yet"),
    ("aurora-net/src/outfits.rs", 5, "command hold"),
    ("aurora-net/src/outfits/categories.rs", 2, "command hold"),
    ("aurora-net/src/postcard.rs", 2, "photo_held_refusal, in app/snapshot.rs"),
    ("aurora-net/src/scripts.rs", 2, "command hold"),
    ("aurora-net/src/scripts/experiences.rs", 1, "command hold"),
    // among them UpdateAgentInformation, the maturity preference, made for
    // NetCommand::SetMaturityPreference alone:
    // hold.rs a_held_gate_drops_the_maturity_preference.
    // An arrival also sends, held or not: the language, the view's interest
    // list and the default object permissions, the user's own settings.
    (
        "aurora-net/src/session.rs",
        14,
        "command hold; reads; arrival upkeep; the appearance is of what is already worn",
    ),
    ("aurora-net/src/session/build_cmds.rs", 1, "command hold"),
    ("aurora-net/src/session/estate.rs", 3, "command hold"),
    (
        "aurora-net/src/session/render_info_net.rs",
        1,
        "upkeep; app/render_info.rs leaves local copies out of the report",
    ),
    ("aurora-net/src/session/sim_requests.rs", 2, "command hold"),
    ("aurora-net/src/session/slm_net.rs", 3, "command hold"),
    (
        "aurora-net/src/session/wearable_save.rs",
        2,
        "command hold; a save accepted before adopting finishes",
    ),
    ("aurora-net/src/session_chat_service.rs", 1, "command hold"),
    ("aurora-net/src/session_groups.rs", 3, "command hold"),
    ("aurora-net/src/session_land.rs", 5, "command hold; parcel lookups are reads"),
    ("aurora-net/src/session_offline.rs", 3, "command hold; upkeep of what arrived"),
    ("aurora-net/src/session_social.rs", 3, "command hold"),
    ("aurora-net/src/user_info.rs", 1, "command hold"),
    ("aurora-net/src/viewer_stats.rs", 1, "statistics of our own avatar"),
    ("aurora-viewer/src/bug_report/github.rs", 2, "acts for the user, not the avatar"),
    ("aurora-viewer/src/crash/github.rs", 2, "acts for the user, not the avatar"),
    ("aurora-viewer/src/credentials.rs", 1, "the password store, not the web"),
    (
        "aurora-viewer/src/gif_search.rs",
        1,
        "tells the GIF service of a send; acts for the user",
    ),
    ("aurora-viewer/src/media/entry.rs", 1, "read"),
    ("aurora-viewer/src/media/openid.rs", 1, "login: nobody is adopted yet"),
    ("aurora-viewer/src/media/update.rs", 1, "pass_web(MediaNavigate)"),
    ("aurora-viewer/src/scene/legacy_mat.rs", 1, "read"),
    ("aurora-viewer/src/scene/mesh_pack.rs", 2, "the disk cache, not the web"),
    ("aurora-viewer/src/scene/texture_pack.rs", 3, "the disk cache, not the web"),
    ("aurora-viewer/src/snapshot/profile.rs", 1, "photo_held_refusal, in app/snapshot.rs"),
    (
        "aurora-voice/src/session.rs",
        7,
        // two of them send our network addresses after the region's answer
        // (send_candidates, upstream #7673): part of setting the connection up
        "mic off and our own position while adopted; the connection is still set up and closed",
    ),
];

fn sends(line: &str) -> bool {
    let line = line.trim();
    if line.starts_with("//")
        || line.contains("(&mut ")
        || line.contains("fn post_llsd")
        || line.contains("fn send_cap_body")
        || line.contains("fn request_llsd")
    {
        return false;
    }
    [
        ".post(",
        ".patch(",
        ".put(&",
        ".put(url",
        ".put(format!",
        ".delete(&",
        ".delete(url",
        ".delete(format!",
        // caps.rs's helpers post for their caller
        "post_llsd(",
        "post_llsd_as(",
        "send_cap_body(",
        "request_llsd(",
    ]
    .iter()
    .chain(["Method::POST", "Method::PUT", "Method::PATCH", "Method::DELETE"].iter())
    .any(|p| line.contains(p))
}

/// The file without its top-level test modules, wherever they stand.
fn shipped(text: &str) -> String {
    let mut kept = String::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line != "#[cfg(test)]" {
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        let Some(item) = lines.next() else { break };
        if !["mod ", "pub mod ", "pub(crate) mod "].iter().any(|head| item.starts_with(head)) {
            kept.push_str(item);
            kept.push('\n');
        } else if item.ends_with('{') {
            lines.by_ref().take_while(|l| *l != "}").for_each(drop);
        }
    }
    kept
}

fn scan(folder: &Path, crates: &Path, found: &mut Vec<(String, usize)>) {
    for entry in std::fs::read_dir(folder).expect("readable").flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("demo") || name == "tests" || name.ends_with("tests.rs") || name == "web_guard.rs" {
            continue;
        }
        if path.is_dir() {
            scan(&path, crates, found);
        } else if name.ends_with(".rs") {
            let text = std::fs::read_to_string(&path).expect("readable").replace('\r', "");
            let code = shipped(&text);
            let count = code.lines().filter(|l| sends(l)).count();
            if count > 0 {
                let file = path.strip_prefix(crates).expect("inside").to_string_lossy().replace('\\', "/");
                found.push((file, count));
            }
        }
    }
}

#[test]
fn only_a_test_block_is_left_out() {
    for declared in ["mod x;", "mod x; // see the file", "mod x {}"] {
        let text = format!("#[cfg(test)]\n{declared}\nfn post() {{}}\n}}\n");
        assert!(shipped(&text).contains("fn post()"), "{declared}");
    }
    let text = "#[cfg(test)]\nmod x {\n    fn inside() {}\n}\nfn post() {}\n";
    assert_eq!(shipped(text), "fn post() {}\n");
}

#[test]
fn every_web_request_is_listed() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    for name in ["aurora-net", "aurora-viewer", "aurora-voice", "aurora-updater"] {
        scan(&crates.join(name).join("src"), &crates, &mut found);
    }
    found.sort();
    let mut known: Vec<(String, usize)> = KNOWN.iter().map(|k| (k.0.to_owned(), k.1)).collect();
    known.sort();
    assert_eq!(found, known, "a web request was added or removed: see web_guard.rs");
}
