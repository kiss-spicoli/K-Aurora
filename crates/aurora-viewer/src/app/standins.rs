//! Adopting a local stand-in (`world/standins.rs`): the `/standin` chat
//! command, the camera and the network hold that go with it, and the offline
//! scenario `AURORA_DEMO_STANDINS`. Aurora's own.

use crate::ui::appearance::batch;
use crate::ui::inventory::InvAction;
use glam::Vec3;
use uuid::Uuid;

use super::App;
use crate::agent::MoveInput;
use crate::cmdline::StandInCommand;
use crate::theme::Palette;
use crate::ui::{menu, widgets};
use crate::world::standins::dress::{Asking, DressQuestion, ME_WORD, OutfitRow, RowsBuild};
use crate::world::standins::store::{self, Loaded, Saved};
use crate::world::standins::{Change, Refusal, STAND};
use crate::world::standins::{backup, keep_now, outfits, pieces};

/// How far a stand-in steps up (m above its feet), and how far ahead it
/// looks for the next tread.
const STEP_UP: f32 = 0.5;
const STRIDE: f32 = 0.3;
/// How long a message stays over the photo mode's full frame (s).
const NOTE_SECONDS: f64 = 12.0;
/// The line a walking stand-in feels ahead of it, from its feet up and
/// forward at this angle (degrees) for the height of its body: the front of
/// a capsule about this radius (m) wide, which is what a real avatar is.
const FEEL_ANGLE: f32 = 75.0;
/// How far to each side the same line is felt from (m).
const FEEL_SIDE: f32 = 0.3;
/// Dropped by the hold without a word: the viewer sends these by itself.
const QUIET: &[&str] = &[
    "AgentControls",
    "LookAt",
    "PointAt",
    "Beam",
    "SetAlwaysRun",
    "SetFov",
    "SetInterestListMode",
    "SetInterestListRegions",
    "SetHoverHeight",
    "GameControlData",
    "UpdateAgentLanguage",
    "Bridge",
    "BridgeQuery",
];

/// Stand-ins of the `stress` scenario; the capacity is `MAX_STANDINS`.
const DEMO_STRESS: usize = 8;

/// How often "Dress like..." asks again for the outfits not read.
const ME_ASK_SECONDS: f64 = 3.0;

/// What a row of a stand-in's right click menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    Adopt,
    Rename,
    Duplicate,
    Dress,
    DressLike,
    Release,
    Hide(bool),
    Follow(bool),
    Hover,
    Poser,
    LoadPose,
    HoldPose,
    ClearPose,
    ResetPose,
    Delete,
}

/// Of the local plays among `actions`, only the last stays.
fn keep_last_local_play(actions: &mut Vec<InvAction>) {
    fn plays(action: &InvAction) -> bool {
        match action {
            InvAction::Animation { local, start, .. } => *local && *start,
            InvAction::Panel { action, .. } => plays(action),
            _ => false,
        }
    }
    let mut later = actions.iter().filter(|a| plays(a)).count();
    actions.retain(|a| {
        if !plays(a) {
            return true;
        }
        later -= 1;
        later == 0
    });
}

/// The kept stand-ins of a login being made ready.
struct Loading {
    agent: uuid::Uuid,
    grid: String,
    since: std::time::Instant,
    said: bool,
    thread: std::thread::JoinHandle<Kept>,
}

/// What came of it.
struct Kept {
    seals: store::Seals,
    path: std::path::PathBuf,
    loaded: Loaded,
    /// Left for another viewer to close.
    waits: bool,
    has_copy: bool,
    untold: bool,
}

/// How long the reading may take before a word says that it is under way.
const LOADING_WORD: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Default)]
pub(super) struct StandInSession {
    /// The file they are kept in; None when not to be written.
    store: Option<std::path::PathBuf>,
    /// What it holds, and the time since it was last compared.
    saved: Option<store::Saved>,
    since_save: f32,
    /// Messages shown over the full frame, with their time.
    over_photo: Vec<(f64, String)>,
    /// Said already that one waits for our outfit.
    waiting_said: bool,
    /// Their outfits on disk.
    outfits: outfits::Keeper,
    /// The sealing of earlier builds' plain outfit files, started with the
    /// viewer; taken once waited for.
    sealing: Option<std::thread::JoinHandle<()>>,
    /// The kept ones being read, off the frame thread.
    loading: Option<Loading>,
    /// Said this login that outfits are not saved.
    unsaved_said: bool,
    /// The key the list is sealed with.
    seals: Option<store::Seals>,
    /// The list being written, off the frame thread: one at a time.
    writing: Option<Writing>,
    /// A change waited for the write before it.
    unwritten: bool,
    /// When a write of the list failed; told once until one succeeds.
    failed_at: Option<std::time::Instant>,
    failed_said: bool,
    /// A copy of the folder from before a conversion is there.
    has_copy: bool,
    /// Its window, when the user has not been told of it.
    copy_window: bool,
    /// A right click the scenario asks for (pixels).
    click: Option<(f32, f32)>,
    /// The right click menu: whose, and where the click was (pixels).
    menu: Option<(u32, (f32, f32))>,
    tags_at: Vec<(Uuid, Vec3)>,
    places: Vec<(Uuid, (f32, f32))>,
    /// The name being typed for one, and whether the field was given the
    /// keyboard.
    rename: Option<(u32, String, bool)>,
    /// Where each drawn stand-in was on screen (pixels), for the scenario.
    screen: Vec<(Uuid, (f32, f32))>,
    /// The stand-in last made or named, for a command that names none.
    last: Option<u32>,
    /// Whether the adopted one is held by something ahead (to say it once).
    blocked: bool,
    /// Where a double click sent the adopted one, and whether to run.
    goto: Option<(Vec3, bool)>,
    /// The stand-in whose hover height is being set.
    hover: Option<u32>,
    /// "Dress like...", when open: for whom, the word being typed, and when
    /// the "Me" outfits were last asked for.
    dress_like: Option<(u32, String, f64)>,
    /// The outfits marked for "Keep now", in "Dress like..."; forgotten at
    /// a logout.
    marked: std::collections::HashSet<Uuid>,
    /// The outfit and layers last noted by the switch.
    noted: Option<(Uuid, pieces::Layers)>,
    /// The note a "Keep now" run left, as last read; none before it is.
    pub(super) back: Option<keep_now::Note>,
    /// The stand-in whose question about missing pieces its window shows.
    dress_asking: Option<u32>,
    /// Keeping what we wear, piece by piece (boxed: the main thread's stack
    /// is nearly full).
    keeping: Box<pieces::Keeping>,
    /// The outfit list of "Dress like...", while that window is open.
    wardrobe: Option<Box<Wardrobe>>,
    /// The camera as it was before adopting.
    pub home: Option<crate::camera::Camera>,
    /// The stand-in the camera is on.
    viewing: Option<u32>,
    /// Each stand-in's camera as last left, and where it stood then.
    views: std::collections::HashMap<u32, (crate::camera::Camera, Vec3)>,
    /// Keys held across a switch do nothing until they are all let go, so
    /// that none goes on driving the other avatar.
    wait_keys: bool,
    demo: Demo,
    /// Poses loaded onto them, and what their held ones draw.
    poses: crate::ik_edit::poser::StandInPoses,
}

impl StandInSession {
    /// Once a run, and off the frame thread: the outfit files earlier builds
    /// left plain are sealed. A login takes far longer than the pass, so
    /// that it is over before any stand-in is brought in.
    pub(super) fn new() -> Self {
        let sealing = std::thread::Builder::new()
            .name("standin-seal".into())
            .spawn(|| {
                let accounts = crate::settings::accounts_dir();
                let other = crate::logging::another_viewer_open();
                outfits::seal_all(&accounts, &store::Seals::installation(), other)
            })
            .map_err(|e| log::warn!("outfits of stand-ins not sealed: {e}"))
            .ok();
        Self {
            sealing,
            ..Default::default()
        }
    }
}

/// How long a failed write of the list waits to be tried again.
const SAVE_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

struct Writing {
    thread: std::thread::JoinHandle<std::io::Result<()>>,
    path: std::path::PathBuf,
    list: Saved,
}

#[derive(Default)]
struct Demo {
    start: Option<u64>,
    ours: Vec3,
    from: Vec3,
    eye: Vec3,
    objects: usize,
    failures: u32,
    places: Vec<[f32; 3]>,
    since: Option<std::time::Instant>,
    /// Dress like: its window was opened, it asked, and Stop was answered.
    opened: bool,
    asked: bool,
    stopped: bool,
    /// Keep now: the mid-run log is written, the cuff is locked, and since
    /// when the run is over.
    logged: bool,
    locked: bool,
    over: Option<std::time::Instant>,
    /// Wardrobe: how far the scenario is.
    step: u8,
}

/// Seconds between two looks at the outfits for the list.
const ROWS_SECONDS: f64 = 2.0;

/// How long one picture goes on with the list: the next takes it up.
const ROWS_SLICE: std::time::Duration = std::time::Duration::from_millis(3);

/// Height of an outfit's row: its name, and what there is to say of it.
const OUTFIT_NAME: f32 = 12.5;
const OUTFIT_NOTE: f32 = 11.0;

/// The outfit list of "Dress like...".
struct Wardrobe {
    find: String,
    rows: Vec<OutfitRow>,
    /// The rows the words typed find.
    shown: Vec<usize>,
    /// "Me" outfits, not listed.
    left_out: usize,
    at: f64,
    /// The next list, while it is made; the last one is shown meanwhile.
    making: Option<(pieces::PieceStore, RowsBuild)>,
    /// A list has been made, so an empty one means none.
    listed: bool,
    /// What has been asked for, for the outfits not read yet.
    asking: Asking,
    /// An outfit picked, with what is asked before it is put on.
    asked: Option<(Uuid, DressQuestion)>,
}

impl Default for Wardrobe {
    fn default() -> Self {
        Self {
            find: String::new(),
            rows: Vec::new(),
            shown: Vec::new(),
            left_out: 0,
            at: f64::MIN,
            making: None,
            listed: false,
            asking: Asking::default(),
            asked: None,
        }
    }
}

impl Wardrobe {
    fn sift(&mut self) {
        let find = &self.find;
        self.shown = (0..self.rows.len()).filter(|i| self.rows[*i].matches(find)).collect();
    }
}

/// Room for a name and two lines of what there is to say of it.
fn outfit_row_height(ui: &egui::Ui) -> f32 {
    let name = egui::FontId::proportional(OUTFIT_NAME);
    let note = egui::FontId::proportional(OUTFIT_NOTE);
    ui.fonts_mut(|f| f.row_height(&name) + 2.0 * f.row_height(&note)) + 8.0
}

/// One outfit of the list: true when picked, which only a ready one can be.
/// A gray one says why, in full on hover.
fn outfit_row(
    ui: &mut egui::Ui,
    p: &Palette,
    row: &OutfitRow,
    note: &str,
    height: f32,
    marked: &mut std::collections::HashSet<Uuid>,
) -> bool {
    let ready = matches!(row.row, pieces::Row::Ready { .. });
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click());
    let clickable = ready && ui.is_enabled();
    if clickable && resp.hovered() {
        ui.painter()
            .rect_filled(rect, ui.visuals().window_corner_radius, p.raised.gamma_multiply(0.6));
    }
    let title = match row.group.as_str() {
        "" => row.name.clone(),
        group => format!("{group} / {}", row.name),
    };
    // the mark for "Keep now", on those that have something to keep
    let (left, width) = (rect.left() + 30.0, rect.width() - 36.0);
    if can_be_kept(row) {
        let square = egui::Rect::from_min_max(rect.left_top(), egui::pos2(rect.left() + 28.0, rect.bottom()));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(square)
                .layout(egui::Layout::left_to_right(egui::Align::Center))
                .id_salt(("standin_mark", row.id)),
        );
        let mut on = marked.contains(&row.id);
        if widgets::checkbox(&mut child, p, &mut on, "").changed() {
            if on {
                marked.insert(row.id);
            } else {
                marked.remove(&row.id);
            }
        }
    }
    let name = egui::FontId::proportional(OUTFIT_NAME);
    let name_height = ui.fonts_mut(|f| f.row_height(&name));
    let name_at = egui::pos2(
        left,
        if note.is_empty() {
            rect.center().y
        } else {
            rect.top() + 3.0 + name_height / 2.0
        },
    );
    widgets::paint_elided(ui, &title, name_at, width, name, if ready { p.ink } else { p.muted });
    if !note.is_empty() {
        let format = egui::TextFormat::simple(egui::FontId::proportional(OUTFIT_NOTE), p.muted);
        let mut job = egui::text::LayoutJob::single_section(note.to_owned(), format);
        job.wrap = egui::text::TextWrapping {
            max_width: width,
            max_rows: 2,
            break_anywhere: false,
            overflow_character: Some('…'),
        };
        // (a piece's name may be right to left)
        let galley = crate::ui::bidi::galley(ui.ctx(), job, crate::ui::bidi::Base::Auto);
        ui.painter()
            .galley(egui::pos2(left, rect.top() + 5.0 + name_height), galley, p.muted);
    }
    let resp = resp.on_hover_text(if note.is_empty() { title } else { format!("{title}\n{note}") });
    clickable && resp.clicked()
}

/// Whether "Keep now" can keep anything of the outfit.
fn can_be_kept(row: &OutfitRow) -> bool {
    matches!(row.row, pieces::Row::Missing(_) | pieces::Row::Ready { .. })
}

/// A refusal of "What you wear now", naming the outfit and the user's word.
fn dress_words(r: Refusal, outfit: &str, word: &str) -> String {
    let word = if word.trim().is_empty() { ME_WORD } else { word.trim() };
    match r {
        Refusal::MeEmpty => aurora_i18n::tr!("standin-dress-me-empty", outfit = outfit).to_string(),
        Refusal::NoMeOutfit => aurora_i18n::tr!("standin-dress-no-me", word = word).to_string(),
        Refusal::MeTwoFit => aurora_i18n::tr!("standin-dress-two-fit", word = word).to_string(),
        Refusal::MeFailed => aurora_i18n::tr!("standin-dress-unread", word = word).to_string(),
        r => refusal(r).to_string(),
    }
}

/// What the window says will happen. `picked` is the kept outfit asked about;
/// `asking` without one is the question about what we wear now.
fn dress_intro(outfit: &str, picked: Option<&str>, asking: bool) -> String {
    match picked {
        Some(picked) => aurora_i18n::tr!("standin-dress-keeps-picked", outfit = outfit, picked = picked),
        None if asking => aurora_i18n::tr!("standin-dress-keeps", outfit = outfit),
        None => aurora_i18n::tr!("standin-dress-keeps-pick", outfit = outfit),
    }
}

/// What names the "Me" pieces there is no copy of. About a picked outfit we
/// may well be wearing them.
fn me_missing_words(outfit: &str, names: &str, picked: bool) -> String {
    if picked {
        aurora_i18n::tr!("standin-dress-me-not-kept", outfit = outfit, names = names).to_string()
    } else {
        aurora_i18n::tr!("standin-dress-me-missing", outfit = outfit, names = names).to_string()
    }
}

fn refusal(r: Refusal) -> &'static str {
    match r {
        Refusal::NotReady => aurora_i18n::tr!("standin-not-ready"),
        Refusal::Loading => aurora_i18n::tr!("standin-loading"),
        Refusal::OutfitLoading => aurora_i18n::tr!("standin-outfit-loading"),
        Refusal::OutfitShut => aurora_i18n::tr!("standin-dress-shut"),
        Refusal::MeReading => aurora_i18n::tr!("standin-dress-reading"),
        // (the dress window's own texts name the outfit and the word)
        Refusal::MeFailed | Refusal::NoMeOutfit | Refusal::MeEmpty | Refusal::MeTwoFit => {
            aurora_i18n::tr!("standin-dress-no-me-plain")
        }
        Refusal::ListUnread => aurora_i18n::tr!("standin-dress-list-unread"),
        Refusal::TooMuch => aurora_i18n::tr!("standin-dress-too-much"),
        Refusal::OutfitUnread => aurora_i18n::tr!("standin-wardrobe-unread"),
        Refusal::NotKept => aurora_i18n::tr!("standin-wardrobe-not-kept"),
        Refusal::Full => aurora_i18n::tr!("standin-full"),
        Refusal::NoSuchStandIn => aurora_i18n::tr!("standin-unknown"),
        Refusal::NotHere => aurora_i18n::tr!("standin-not-here"),
        Refusal::BadName => aurora_i18n::tr!("standin-bad-name"),
        Refusal::NameTaken => aurora_i18n::tr!("standin-name-taken"),
    }
}

/// The kept pieces in `account` on `grid`, with the key read at its first use.
fn piece_store(seals: &mut Option<store::Seals>, account: &std::path::Path, grid: &str) -> pieces::PieceStore {
    let seals = seals.get_or_insert_with(store::Seals::installation).clone();
    pieces::PieceStore::new(pieces::folder(account, grid), seals.key, seals.kept)
}

impl App {
    pub(super) fn standin_say(&mut self, text: impl Into<String>) {
        let text = text.into();
        // the full frame hides the chat
        if self.photo_full_frame() {
            let now = self.egui_ctx.input(|i| i.time);
            self.standins.over_photo.push((now, text.clone()));
        }
        self.world.system_message(text);
    }

    /// The demo has no asset server for Linden's stand, walk and hover: the
    /// stand-ins are drawn with its own motions (else they are left in T).
    fn standin_demo_clips(&mut self) {
        if !self.demo || self.scene.anims.get(&crate::own_motion::ANIM_STAND).is_some() {
            return;
        }
        for (id, mut anim) in crate::demo::link::animations() {
            // the demo's flying motion leans back, feet first: a stand-in
            // flies head first
            if id == crate::own_motion::ANIM_FLY {
                for joint in anim.joints.iter_mut().filter(|j| j.joint_name == "mPelvis") {
                    for key in &mut joint.rot_keys {
                        key.rotation = key.rotation.inverse();
                    }
                }
            }
            let bound = crate::scene::anim::BoundAnim::bind(anim, &self.scene.avatar_lib.rig);
            self.scene.anims.insert(id, std::sync::Arc::new(bound));
        }
    }

    pub(super) fn standin_command(&mut self, cmd: StandInCommand) {
        self.standin_demo_clips();
        match cmd {
            // a chain stops at the first that is refused
            StandInCommand::Chain(list) => {
                for one in list {
                    if !self.standin_one(one) {
                        break;
                    }
                }
            }
            one => {
                self.standin_one(one);
            }
        }
        self.standin_save();
    }

    /// One line of the file control channel (`standin_verb.rs`): None when it
    /// is not ours, else the answer line, `ok ...` or `error ...`. A verb
    /// addresses stand-ins only.
    #[allow(dead_code)] // called by the file channel once feat/demo-control is merged
    pub(super) fn standin_verb(&mut self, line: &str) -> Option<String> {
        let parsed = crate::standin_verb::parse(line)?;
        let verb = match parsed {
            Ok(verb) => verb,
            Err(reason) => return Some(format!("error {reason}")),
        };
        self.standin_demo_clips();
        let answer = self.standin_verb_run(verb);
        // the stand-ins are kept as they are after a verb, as after a command
        if !matches!(answer, Ok(ref a) if a.starts_with("avatar.standin.")) {
            self.standin_save();
        }
        Some(match answer {
            Ok(words) => format!("ok {words}"),
            Err(reason) => format!("error {reason}"),
        })
    }

    fn standin_verb_run(&mut self, verb: crate::standin_verb::Verb) -> Result<String, String> {
        use crate::standin_verb::Verb;
        // it can come before the frame has asked for the kept ones
        self.standin_load();
        let known = |app: &Self, n: u32| {
            if app.world.standin_name(n).is_some() {
                Ok(())
            } else {
                Err(format!("no stand-in n={n}"))
            }
        };
        let said = |r: Refusal, n: u32| match r {
            Refusal::NoSuchStandIn => format!("no stand-in n={n}"),
            Refusal::NotReady => "not ready: our avatar is not drawn yet".to_owned(),
            Refusal::Loading => "not ready: the kept stand-ins are being read".to_owned(),
            Refusal::OutfitLoading => "not ready: our outfit is still loading".to_owned(),
            Refusal::OutfitShut => format!("the saved outfit of n={n} cannot be opened"),
            Refusal::MeReading => "not ready: our outfits are still being read".to_owned(),
            Refusal::MeFailed => "a \"Me\" outfit could not be read".to_owned(),
            Refusal::NoMeOutfit => "no \"Me\" outfit is worn or noted".to_owned(),
            Refusal::MeEmpty => "the \"Me\" outfit has no attachments now".to_owned(),
            Refusal::MeTwoFit => "two \"Me\" outfits fit".to_owned(),
            Refusal::ListUnread => "not ready: the Current Outfit folder is not read".to_owned(),
            Refusal::TooMuch => "too much for one stand-in".to_owned(),
            Refusal::OutfitUnread => "not ready: that outfit is not read".to_owned(),
            Refusal::NotKept => "not every piece of that outfit is kept".to_owned(),
            Refusal::Full => "no room for another stand-in".to_owned(),
            Refusal::NotHere => format!("stand-in n={n} is in another region"),
            Refusal::BadName => "bad name: one word, not a number".to_owned(),
            Refusal::NameTaken => "name taken".to_owned(),
        };
        match verb {
            Verb::New { name, follow } => {
                let n = self.world.new_standin(follow).map_err(|r| said(r, 0))?;
                self.standins.last = Some(n);
                if let Some(Err(r)) = name.map(|name| self.world.rename_standin(n, &name)) {
                    let _ = self.delete_standin(n);
                    return Err(said(r, n));
                }
                let name = self.world.standin_name(n).unwrap_or_default();
                Ok(format!("avatar standin new n={n} name={name}"))
            }
            Verb::Duplicate(n) => {
                known(self, n)?;
                let new = self.world.duplicate_standin(n).map_err(|r| said(r, n))?;
                self.standins.last = Some(new);
                Ok(format!("avatar standin duplicate n={new} from={n}"))
            }
            Verb::Adopt(n) => {
                known(self, n)?;
                self.standins.last = Some(n);
                self.adopt_standin(n).map_err(|r| said(r, n))?;
                Ok(format!("avatar standin adopt n={n}"))
            }
            Verb::Release => {
                self.release_standin();
                Ok("avatar standin release".to_owned())
            }
            Verb::Delete(n) => {
                known(self, n)?;
                self.delete_standin(n).map_err(|r| said(r, n))?;
                Ok(format!("avatar standin delete n={n}"))
            }
            Verb::Rename(n, name) => {
                known(self, n)?;
                self.world.rename_standin(n, &name).map_err(|r| said(r, n))?;
                Ok(format!("avatar standin rename n={n} name={name}"))
            }
            Verb::Hide(n, hidden) => {
                known(self, n)?;
                self.hide_standin(n, hidden).map_err(|r| said(r, n))?;
                Ok(format!("avatar standin {} n={n}", if hidden { "hide" } else { "show" }))
            }
            Verb::Follow(n, follow) => {
                known(self, n)?;
                self.world.set_standin_follow(n, follow).map_err(|r| said(r, n))?;
                Ok(format!("avatar standin follow n={n} {}", if follow { "on" } else { "off" }))
            }
            Verb::Hover(n, height) => {
                known(self, n)?;
                let (min, max) = (crate::world::hover_height::MIN, crate::world::hover_height::MAX);
                if !(min..=max).contains(&height) {
                    return Err(format!("height_m out of range {min}..{max}"));
                }
                let old = self.world.standin_hover_height(n).unwrap_or(0.0);
                self.world.set_standin_hover(n, height).map_err(|r| said(r, n))?;
                Ok(format!("avatar standin hover n={n} height_m={height} old height_m={old}"))
            }
            Verb::Move(n, [x, y, z]) => {
                known(self, n)?;
                if self.world.adopted_standin() != Some(n) {
                    return Err(format!("stand-in n={n} is not adopted"));
                }
                self.world.move_adopted_standin(Vec3::new(x, y, z));
                self.standins.goto = None;
                Ok(format!("avatar standin move n={n} x_m={x} y_m={y} z_m={z}"))
            }
            Verb::Dress(n) => {
                known(self, n)?;
                self.world.dress_standin_as_me(n).map_err(|r| said(r, n))?;
                Ok(format!("avatar standin dress n={n}"))
            }
            Verb::List => {
                let numbers: Vec<String> = self.world.standin_list().iter().map(|s| s.0.to_string()).collect();
                Ok(format!("avatar.standin.list [{}] -", numbers.join(",")))
            }
            Verb::Position(n) => {
                known(self, n)?;
                let p = self
                    .world
                    .standin_place(n)
                    .ok_or_else(|| format!("stand-in n={n} is in another region"))?;
                Ok(format!(
                    "avatar.standin.position n={n} {{\"x_m\":{},\"y_m\":{},\"z_m\":{}}} m",
                    p.x, p.y, p.z
                ))
            }
        }
    }

    /// The stand-in a command names, or, with none named, the one last made
    /// or named (else the adopted one). It becomes the one last named.
    fn standin_target(&mut self, who: Option<&str>) -> Result<u32, Refusal> {
        let number = match who {
            Some(who) => self.standin_named(who)?,
            None => self
                .standins
                .last
                .filter(|n| self.world.standin_name(*n).is_some())
                .or_else(|| self.world.adopted_standin())
                .ok_or(Refusal::NoSuchStandIn)?,
        };
        self.standins.last = Some(number);
        Ok(number)
    }

    /// Carry out one command; false when it was refused (or not understood).
    fn standin_one(&mut self, cmd: StandInCommand) -> bool {
        self.standin_load();
        let result = match cmd {
            StandInCommand::New { follow } => self.world.new_standin(follow).map(|n| {
                self.standins.last = Some(n);
                self.standin_say(aurora_i18n::tr!("standin-new", number = n));
            }),
            // "me" is the avatar we logged in as
            StandInCommand::Adopt(Some(who)) if who.eq_ignore_ascii_case("me") => {
                self.release_standin();
                Ok(())
            }
            StandInCommand::Adopt(who) => self.standin_target(who.as_deref()).and_then(|n| self.adopt_standin(n)),
            StandInCommand::Release => {
                self.release_standin();
                Ok(())
            }
            StandInCommand::Delete(Some(spec)) => self.standin_delete_spec(&spec),
            StandInCommand::Delete(None) => self.standin_target(None).and_then(|n| self.delete_standin(n)),
            StandInCommand::Hide(who) => self.standin_target(who.as_deref()).and_then(|n| self.hide_standin(n, true)),
            StandInCommand::Reveal(who) => self.standin_target(who.as_deref()).and_then(|n| self.hide_standin(n, false)),
            StandInCommand::Rename(who, name) => self.standin_target(who.as_deref()).and_then(|n| {
                self.world.rename_standin(n, &name)?;
                self.standin_say(aurora_i18n::tr!("standin-named", number = n, name = name.as_str()));
                Ok(())
            }),
            StandInCommand::Follow(who, follow) => self
                .standin_target(who.as_deref())
                .and_then(|n| self.world.set_standin_follow(n, follow)),
            StandInCommand::List { all } => {
                self.standin_list_command(all);
                Ok(())
            }
            StandInCommand::Usage => {
                self.standin_say(aurora_i18n::tr!("standin-usage"));
                return false;
            }
            StandInCommand::Chain(_) => Ok(()),
        };
        match result {
            Ok(()) => true,
            Err(r) => {
                self.standin_say(refusal(r));
                false
            }
        }
    }

    /// One line of `/standin list`: number, name, then every status.
    fn standin_line(&self, number: u32, follows: bool, adopted: bool, drawn: bool) -> String {
        let hidden = self.world.standin_hidden(number);
        let name = self.world.standin_name(number).unwrap_or_default();
        let (flying, away) = self.world.standin_state(number).unwrap_or_default();
        let mut words = vec![if hidden {
            aurora_i18n::tr!("standin-is-hidden").to_string()
        } else {
            aurora_i18n::tr!("standin-is-shown").to_string()
        }];
        if adopted {
            words.push(aurora_i18n::tr!("standin-is-adopted").to_string());
        }
        words.push(if follows {
            aurora_i18n::tr!("standin-follows").to_string()
        } else {
            aurora_i18n::tr!("standin-stays").to_string()
        });
        if flying {
            words.push(aurora_i18n::tr!("standin-is-flying").to_string());
        }
        match away {
            Some(metres) => {
                let metres = format!("{metres:.0}");
                words.push(aurora_i18n::tr!("standin-away", metres = metres.as_str()).to_string());
            }
            None => words.push(aurora_i18n::tr!("standin-elsewhere").to_string()),
        }
        // (not drawn here though it should be: still arriving)
        if !drawn && !hidden && away.is_some() {
            words.push(aurora_i18n::tr!("standin-not-drawn").to_string());
        }
        format!("#{number} {name} · {}", words.join(" · "))
    }

    /// The grid as the user writes it: agni, aditi or the custom login's host.
    fn standin_grid(&self) -> (String, String) {
        use crate::settings::GridChoice;
        let key = crate::world::social_history::grid_key(&self.settings.grid, &self.settings.custom_login_uri);
        let label = match self.settings.grid {
            GridChoice::Custom => {
                let uri = self.settings.custom_login_uri.trim();
                let host = uri.split("://").last().unwrap_or(uri);
                host.split('/').next().unwrap_or(host).to_owned()
            }
            _ => key.clone(),
        };
        (key, label)
    }

    fn standin_list_command(&mut self, all: bool) {
        let (key, grid) = self.standin_grid();
        let mut lines = Vec::new();
        for (number, follows, adopted, drawn) in self.world.standin_list() {
            if !all && !self.world.standin_here(number) {
                continue;
            }
            let line = self.standin_line(number, follows, adopted, drawn);
            lines.push(if all {
                let sim = self.world.standin_sim(number).unwrap_or_else(|| "?".into());
                format!("{grid}/{sim}/ {line}")
            } else {
                line
            });
        }
        if all && self.standin_persists() {
            let folder = crate::settings::account_dir(&self.world.agent_id);
            for (file_key, _, saved) in store::others(&folder, &key, &self.standin_seals()) {
                let grid = if saved.grid.is_empty() { file_key } else { saved.grid };
                for s in saved.standins {
                    let sim = s.sim.unwrap_or_else(|| "?".into());
                    let name = s
                        .name
                        .unwrap_or_else(|| aurora_i18n::tr!("standin-made", number = s.number).to_string());
                    let shown = if s.hidden {
                        aurora_i18n::tr!("standin-is-hidden")
                    } else {
                        aurora_i18n::tr!("standin-is-shown")
                    };
                    let follows = if s.follows {
                        aurora_i18n::tr!("standin-follows")
                    } else {
                        aurora_i18n::tr!("standin-stays")
                    };
                    lines.push(format!("{grid}/{sim}/ #{} {name} · {shown} · {follows}", s.number));
                }
            }
        }
        if lines.is_empty() {
            lines.push(if all {
                aurora_i18n::tr!("standin-none").to_string()
            } else {
                aurora_i18n::tr!("standin-none-here").to_string()
            });
        }
        for line in lines {
            self.standin_say(line);
        }
    }

    /// `delete WHO`, or `delete grid/sim/WHO` for one anywhere.
    fn standin_delete_spec(&mut self, spec: &str) -> Result<(), Refusal> {
        let mut parts = spec.rsplitn(3, '/').map(str::trim);
        let who = parts.next().unwrap_or_default();
        let (sim, grid) = (parts.next(), parts.next());
        let (Some(sim), Some(grid)) = (sim, grid) else {
            let number = self.standin_named(spec)?;
            return self.delete_standin(number);
        };
        let (key, label) = self.standin_grid();
        let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
        if same(grid, &label) || same(grid, &key) {
            let number = self.standin_named(who)?;
            let there = self.world.standin_sim(number).unwrap_or_else(|| "?".into());
            if !same(sim, &there) {
                return Err(Refusal::NoSuchStandIn);
            }
            return self.delete_standin(number);
        }
        if !self.standin_persists() {
            return Err(Refusal::NoSuchStandIn);
        }
        let folder = crate::settings::account_dir(&self.world.agent_id);
        self.standin_written(true);
        let seals = self.standin_seals();
        for (file_key, path, mut saved) in store::others(&folder, &key, &seals) {
            if !same(grid, &saved.grid) && !same(grid, &file_key) {
                continue;
            }
            let found = saved.standins.iter().position(|s| {
                let named = who.parse() == Ok(s.number) || s.name.as_deref().is_some_and(|n| same(n, who));
                named && same(sim, s.sim.as_deref().unwrap_or("?"))
            });
            let Some(index) = found else { continue };
            // still an earlier version's: writing it would copy its folder here
            if store::must_wait(&path, true) {
                self.standin_say(if crate::logging::another_viewer_open() {
                    aurora_i18n::tr!("standin-other-window-delete")
                } else if !seals.kept {
                    aurora_i18n::tr!("standin-no-key")
                } else {
                    aurora_i18n::tr!("standin-no-copy")
                });
                return Ok(());
            }
            let removed = saved.standins.remove(index);
            match store::save(&path, &saved, &seals) {
                Ok(()) => {
                    let name = removed
                        .name
                        .unwrap_or_else(|| aurora_i18n::tr!("standin-made", number = removed.number).to_string());
                    self.standin_say(aurora_i18n::tr!("standin-deleted", name = name.as_str()));
                }
                Err(e) => {
                    log::warn!("stand-ins not saved: {e}");
                    self.standin_say(aurora_i18n::tr!("standin-delete-failed"));
                }
            }
            return Ok(());
        }
        Err(Refusal::NoSuchStandIn)
    }

    fn standin_named(&self, who: &str) -> Result<u32, Refusal> {
        self.world.find_standin(who).ok_or(Refusal::NoSuchStandIn)
    }

    fn delete_standin(&mut self, number: u32) -> Result<(), Refusal> {
        if self.world.adopted_standin() == Some(number) {
            self.release_standin();
        }
        let name = self.world.standin_name(number).unwrap_or_default();
        self.world.remove_standin(number)?;
        self.standins.views.remove(&number);
        self.standin_say(aurora_i18n::tr!("standin-deleted", name = name.as_str()));
        Ok(())
    }

    fn hide_standin(&mut self, number: u32, hidden: bool) -> Result<(), Refusal> {
        if hidden && self.world.adopted_standin() == Some(number) {
            self.release_standin();
        }
        self.world.set_standin_hidden(number, hidden)?;
        let name = self.world.standin_name(number).unwrap_or_default();
        self.standin_say(if hidden {
            aurora_i18n::tr!("standin-hidden", name = name.as_str())
        } else {
            aurora_i18n::tr!("standin-revealed", name = name.as_str())
        });
        Ok(())
    }

    /// What is under a stand-in at `position` (its root `half` above its
    /// feet), object or land, up to `step` above its feet.
    pub(super) fn standin_floor(&self, position: Vec3, half: f32, step: f32) -> Option<f32> {
        self.scene
            .preview_floor(&self.world, position, position.z - half + step)
            .or_else(|| self.world.ground_height(position))
    }

    /// What the adopted stand-in walks on: under it, and a stride ahead, so
    /// that a stair's next tread takes it up as a body's front foot would.
    pub(super) fn adopted_floor(&self) -> Option<f32> {
        let number = self.world.adopted_standin()?;
        let half = self.world.standin_half(number);
        let at = self.world.agent.position;
        let here = self.standin_floor(at, half, STEP_UP);
        let heading = self.world.agent.velocity.truncate();
        if heading.length_squared() < 0.25 {
            return here;
        }
        let ahead = at + heading.normalize().extend(0.0) * STRIDE;
        match (here, self.standin_floor(ahead, half, STEP_UP)) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    /// A name over each drawn stand-in (not under Hide Name Tags).
    pub(super) fn standin_tags(&mut self, ctx: &egui::Context, p: &Palette, projector: &crate::ui::hud::Projector) {
        let now = std::time::Instant::now();
        let (ids, tags): (Vec<Uuid>, Vec<(Vec3, String, bool)>) = self
            .world
            .standin_tags()
            .into_iter()
            .filter_map(|(name, id, flying, adopted)| {
                let index = self.world.objects.index_of_uuid(&id)?;
                let position = crate::scene::Scene::object_transform(&self.world, index, now, 0)?.0;
                // flying, the body lies nearly level
                let lift = if flying { 0.7 } else { 1.1 };
                let at = position + self.scene.standin_shift(&self.world, &id) + Vec3::Z * lift;
                Some((id, (at, name, adopted)))
            })
            .unzip();
        crate::ui::hud::standin_tags(ctx, p, projector, &tags);
        // (for the demo: where the names are, in the world)
        self.standins.tags_at = ids.iter().zip(&tags).map(|(id, tag)| (*id, tag.0)).collect();
        let ppp = ctx.pixels_per_point();
        self.standins.screen = self
            .world
            .standin_tags()
            .into_iter()
            .filter_map(|(_, id, ..)| {
                let index = self.world.objects.index_of_uuid(&id)?;
                let position = self
                    .scene
                    .joint_world(&self.world, &id, "mPelvis", now)
                    .or_else(|| Some(crate::scene::Scene::object_transform(&self.world, index, now, 0)?.0))?;
                let (point, _) = projector.project(position)?;
                Some((id, (point.x * ppp, point.y * ppp)))
            })
            .collect();
        // (for the demo: where their places are, a posed body or not)
        self.standins.places = self
            .standins
            .screen
            .iter()
            .filter_map(|(id, _)| {
                let index = self.world.objects.index_of_uuid(id)?;
                let (point, _) = projector.project(crate::scene::Scene::object_transform(&self.world, index, now, 0)?.0)?;
                Some((*id, (point.x * ppp, point.y * ppp)))
            })
            .collect();
    }

    pub(super) fn standin_demo_click(&mut self) {
        if let Some(at) = self.standins.click.take() {
            self.cursor_pos = at;
            self.open_context_menu();
        }
    }

    /// A right click on `id` (or on what it wears): the stand-in's menu.
    pub(super) fn standin_right_click(&mut self, id: Option<Uuid>) -> bool {
        self.standins.menu = None;
        let Some(number) = id.and_then(|id| self.world.standin_number(&id)) else {
            return false;
        };
        self.context_menu = None;
        self.standins.menu = Some((number, self.cursor_pos));
        // (read by the time one of them is asked for)
        self.standin_read_me_outfits();
        true
    }

    fn standin_menu_do(&mut self, number: u32, action: MenuAction) {
        self.standin_load();
        self.standins.last = Some(number);
        let result = match action {
            MenuAction::Adopt => self.adopt_standin(number),
            MenuAction::Rename => {
                let name = self.world.standin_name(number).unwrap_or_default();
                // (the default "Stand-in 3" has a space: not a name to edit)
                let text = if name.contains(' ') { String::new() } else { name };
                self.standins.rename = Some((number, text, false));
                Ok(())
            }
            MenuAction::Duplicate => self.world.duplicate_standin(number).map(|new| {
                let name = self.world.standin_name(new).unwrap_or_default();
                self.standins.last = Some(new);
                self.standin_say(aurora_i18n::tr!("standin-duplicated", number = new, name = name.as_str()));
            }),
            MenuAction::Dress => self.world.dress_standin_as_me(number).map(|()| {
                let name = self.world.standin_name(number).unwrap_or_default();
                self.standin_say(aurora_i18n::tr!("standin-dressed", name = name.as_str()));
            }),
            MenuAction::DressLike => {
                let word = self.settings.standin_me_word.clone();
                self.standins.dress_like = Some((number, word, f64::MIN));
                self.standins.wardrobe = None;
                Ok(())
            }
            MenuAction::Release => {
                self.release_standin();
                Ok(())
            }
            MenuAction::Hide(hidden) => self.hide_standin(number, hidden),
            MenuAction::Follow(follow) => self.world.set_standin_follow(number, follow),
            MenuAction::Hover => {
                self.standins.hover = Some(number);
                Ok(())
            }
            MenuAction::Poser => {
                self.standin_open_poser(number);
                Ok(())
            }
            MenuAction::LoadPose => {
                if let Some(id) = self.world.standin_id(number) {
                    self.standins.poses.choose_file(id);
                }
                Ok(())
            }
            MenuAction::HoldPose => {
                self.standin_hold_pose(number);
                Ok(())
            }
            MenuAction::ClearPose => {
                if let Some(id) = self.world.standin_id(number) {
                    self.ik_editor.stop_pose_session(id);
                    if self.world.set_standin_held(&id, None) {
                        self.scene.forget_motions(id);
                        self.ik_editor.forget_pose_session(id);
                    }
                }
                Ok(())
            }
            MenuAction::ResetPose => {
                self.standin_reset_pose(number);
                Ok(())
            }
            MenuAction::Delete => self.delete_standin(number),
        };
        if let Err(r) = result {
            self.standin_say(refusal(r));
        }
        self.standin_save();
    }

    fn standin_open_poser(&mut self, number: u32) {
        let Some(id) = self.world.standin_id(number) else {
            return;
        };
        // else the window would open on whoever it showed last: ourselves
        if !crate::ik_edit::Editor::can_pose(&self.world, id) {
            self.standin_say(refusal(Refusal::NotReady));
            return;
        }
        self.ik_editor.open_poser();
        self.ik_editor.select_pose_subject(&self.world, id);
        let window = self.ik_editor.poser_window(&self.settings.poser);
        crate::ui::widgets::open_floater(&self.egui_ctx, window, &mut self.ik_editor.open);
    }

    /// Every joint back to the start, and only then the history of what the
    /// stand-in showed: its pose and the poser's undo steps.
    fn standin_reset_pose(&mut self, number: u32) {
        let Some(id) = self.world.standin_id(number) else {
            return;
        };
        if !self.world.reset_standin_pose(&id) {
            self.standin_say(aurora_i18n::tr!("standin-pose-not-reset"));
            return;
        }
        self.scene.forget_motions(id);
        self.ik_editor.forget_pose_session(id);
        self.inventory_ui.plays.retain(|play| play.standin != Some(id));
        self.standin_say(aurora_i18n::tr!("standin-pose-reset"));
    }

    /// Freeze what the stand-in shows now.
    fn standin_hold_pose(&mut self, number: u32) {
        let Some(id) = self.world.standin_id(number) else {
            return;
        };
        // what it holds is what it shows: taken again, the user's own changes
        // would count as captured, and no export would write them
        if self.world.standin_held(&id).is_some() && !self.world.standin_moving(&id) {
            self.standin_say(aurora_i18n::tr!("standin-pose-already-held"));
            return;
        }
        let pose = self
            .scene
            .skeleton_base(&id)
            .and_then(|base| crate::ik_edit::poser::StandInPoses::hold(&self.world, id, base));
        if let Some(pose_rights) = pose.as_ref().map(|p| p.rights.clone()) {
            if let Some(why) = crate::ik_edit::poser::held_refusal(&pose_rights) {
                self.standin_say(why);
            }
            self.ik_editor.forget_pose_session(id);
            self.world.set_standin_held(&id, pose);
        } else {
            self.standin_say(refusal(Refusal::NotReady));
        }
    }

    /// A stand-in plays one animation at a time: of several chosen at once
    /// only the last is asked of it, so that none counts as shown unseen.
    pub(super) fn standin_one_play(&mut self, actions: &mut Vec<InvAction>) {
        if self.world.adopted_standin().is_none() {
            return;
        }
        let chosen = actions.len();
        keep_last_local_play(actions);
        if actions.len() < chosen {
            self.standin_say(aurora_i18n::tr!("standin-one-at-a-time"));
        }
    }

    /// True, and says why, when a stand-in has the controls: nothing is
    /// played for others then.
    pub(super) fn standin_keeps_local(&mut self) -> bool {
        let held = self.net.held();
        if held {
            self.standin_say(aurora_i18n::tr!("standin-local-only"));
        }
        held
    }

    /// Before a play: true when it is only warned of this time, so that
    /// nothing shows before the warning was read. Another play forgets it.
    pub(super) fn standin_play_held_back(&mut self, asset: Uuid, local: bool) -> bool {
        if !local {
            self.world.standin_take_asked();
            return false;
        }
        let warning = crate::ik_edit::poser::held_play_held_back(&mut self.world, asset);
        let held_back = warning.is_some();
        if let Some(warning) = warning {
            self.standin_say(warning);
        }
        held_back
    }

    /// A local play of an animation preview: the adopted stand-in plays it.
    pub(super) fn standin_play(&mut self, asset: Uuid) -> Option<Uuid> {
        let id = self.world.standin_id(self.world.adopted_standin()?)?;
        if !self.world.standin_act(asset, true) {
            return None;
        }
        if self.world.standin_held(&id).is_some() {
            self.standin_say(aurora_i18n::tr!("standin-pose-hides"));
        }
        Some(id)
    }

    /// What the Poser changed, and what a chosen file brought.
    pub(super) fn standin_poses_from_poser(&mut self) {
        for (id, pose) in self.ik_editor.take_held_poses() {
            if self.world.set_standin_held(&id, pose) {
                self.scene.forget_motions(id);
            }
        }
        let (loaded, said) = self
            .standins
            .poses
            .tick(&self.scene.jobs, &self.egui_ctx, &self.world, |id| self.scene.skeleton_base(&id));
        for (id, pose) in loaded {
            self.ik_editor.forget_pose_session(id);
            self.world.set_standin_held(&id, Some(pose));
        }
        if let Some(said) = said {
            self.standin_say(said);
        }
    }

    /// Draw the held poses, under a pose the Poser is showing.
    pub(super) fn standin_pose_layers(&mut self) {
        for (id, pose) in self.standins.poses.layers(&self.world, |id| self.scene.skeleton_base(&id)) {
            self.scene.poser.entry(id).or_insert(pose);
        }
    }

    fn standin_rename(&mut self, number: u32, name: &str) -> bool {
        match self.world.rename_standin(number, name) {
            Ok(()) => {
                self.standin_save();
                self.standin_say(aurora_i18n::tr!("standin-named", number = number, name = name));
                true
            }
            Err(r) => {
                self.standin_say(refusal(r));
                false
            }
        }
    }

    /// The right click menu and the card of its Rename.
    pub(super) fn standin_windows(&mut self, ctx: &egui::Context, p: &Palette) {
        self.standin_copy_window(ctx, p);
        self.standin_menu_window(ctx, p);
        self.standin_rename_window(ctx, p);
        self.standin_hover_window(ctx, p);
        self.standin_dress_window(ctx, p);
        self.outfit_keep_back_window(ctx, p);
    }

    fn standin_read_me_outfits(&mut self) {
        self.world.set_me_word(&self.settings.standin_me_word);
        for command in self.world.fetch_me_outfits() {
            self.send(command);
        }
    }

    /// "Dress like...": nothing changes until a choice is picked.
    fn standin_dress_window(&mut self, ctx: &egui::Context, p: &Palette) {
        self.world.set_me_word(&self.settings.standin_me_word);
        let Some((number, mut word, mut asked)) = self.standins.dress_like.take() else {
            self.standins.wardrobe = None;
            return;
        };
        let Some(name) = self.world.standin_name(number) else {
            return;
        };
        let me = self.world.standin_me_outfit(number);
        // (a read can fail or find the queue full: asked again, slowly)
        let now = ctx.input(|i| i.time);
        if now - asked >= ME_ASK_SECONDS {
            self.standin_read_me_outfits();
            asked = now;
        }
        if matches!(me, Err(Refusal::MeReading | Refusal::MeFailed)) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(ME_ASK_SECONDS));
        }
        let mut wardrobe = self.standins.wardrobe.take().unwrap_or_default();
        if wardrobe.making.is_none() && now - wardrobe.at >= ROWS_SECONDS {
            let store = self.standin_piece_store();
            let build = self.world.standin_rows_start(&store, number);
            wardrobe.making = Some((store, build));
        }
        if let Some((store, mut build)) = wardrobe.making.take() {
            match self.world.standin_rows_step(&store, &mut build, ROWS_SLICE) {
                Some((rows, left_out)) => {
                    (wardrobe.rows, wardrobe.left_out, wardrobe.listed) = (rows, left_out, true);
                    wardrobe.sift();
                    wardrobe.at = now;
                    for command in self.world.fetch_outfits(&wardrobe.rows, &mut wardrobe.asking) {
                        self.send(command);
                    }
                }
                None => {
                    wardrobe.making = Some((store, build));
                    ctx.request_repaint();
                }
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(ROWS_SECONDS));
        let (mut worn, mut cancel) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        let mut picked = None;
        // (asked about one stand-in's missing pieces, and only that one's)
        let asking = self.standins.dress_asking.take() == Some(number);
        let kept = wardrobe.asked.take().filter(|_| me.is_ok());
        let question = match &kept {
            Some((_, question)) => Some(question.clone()),
            None => asking
                .then(|| self.world.standin_dress_question(number).ok())
                .flatten()
                .filter(|q| q.pieces().next().is_some()),
        };
        let named = |folder: Uuid, items: &[Uuid]| {
            let names: Vec<String> = items
                .iter()
                .map(|item| {
                    self.world
                        .standin_piece_name_in(folder, *item)
                        .unwrap_or_else(|| aurora_i18n::tr!("standin-dress-unnamed").to_string())
                })
                .collect();
            names.join(", ")
        };
        let outfit = self.world.standin_me_name(number).unwrap_or_default();
        let lines: Vec<String> = question
            .iter()
            .flat_map(|q| {
                let mut lines = Vec::new();
                if !q.unlisted.is_empty() {
                    let names = named(Uuid::nil(), &q.unlisted);
                    lines.push(aurora_i18n::tr!("standin-dress-unlisted", names = names.as_str()).to_string());
                }
                if !q.me_missing.is_empty() {
                    let folder = me.as_ref().map_or(Uuid::nil(), |(id, _)| *id);
                    let (outfit, names) = (outfit.as_str(), named(folder, &q.me_missing));
                    lines.push(me_missing_words(outfit, &names, kept.is_some()));
                }
                if !q.comes_off.is_empty() {
                    let names = named(Uuid::nil(), &q.comes_off);
                    lines.push(aurora_i18n::tr!("standin-dress-comes-off", names = names.as_str()).to_string());
                }
                lines
            })
            .collect();
        let word_now = self.settings.standin_me_word.trim();
        let word_now = if word_now.is_empty() { ME_WORD } else { word_now }.to_owned();
        let note = |row: &OutfitRow| -> String {
            match &row.row {
                pieces::Row::Unread => aurora_i18n::tr!("standin-wardrobe-reading").to_string(),
                pieces::Row::Nothing => aurora_i18n::tr!("standin-wardrobe-nothing").to_string(),
                pieces::Row::LayersOnly => aurora_i18n::tr!("standin-wardrobe-layers-only").to_string(),
                pieces::Row::Missing(items) => {
                    use crate::world::standins::dress::Lack;
                    let mut said = Vec::new();
                    for lack in [Lack::NotKept, Lack::Gone, Lack::Unread] {
                        let these: Vec<Uuid> = items
                            .iter()
                            .copied()
                            .filter(|item| self.world.standin_lack(*item) == lack)
                            .collect();
                        if these.is_empty() {
                            continue;
                        }
                        let names = named(row.id, &these);
                        let names = names.as_str();
                        let words = match lack {
                            Lack::NotKept => aurora_i18n::tr!("standin-wardrobe-missing", names = names),
                            Lack::Gone => aurora_i18n::tr!("standin-wardrobe-gone", names = names),
                            Lack::Unread => aurora_i18n::tr!("standin-wardrobe-unreadable", names = names),
                        };
                        said.push(words.to_string());
                    }
                    said.join("; ")
                }
                pieces::Row::Ready { layers: true } => aurora_i18n::tr!("standin-wardrobe-layers").to_string(),
                pieces::Row::Ready { layers: false } => String::new(),
            }
        };
        // (the question about a picked outfit names the one that goes on)
        let picked_name = kept.as_ref().map(|(id, _)| {
            wardrobe
                .rows
                .iter()
                .find(|r| r.id == *id)
                .map(|r| r.name.clone())
                .unwrap_or_default()
        });
        let typed_already = word != self.settings.standin_me_word;
        let mut entered = false;
        let mut marked = std::mem::take(&mut self.standins.marked);
        let mut keep_now = false;
        let was_on = self.standin_keep_state().unwrap_or_default();
        let mut keep = was_on;
        let mut forget = false;
        egui::Area::new(egui::Id::unique("standin_dress_like"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                widgets::overlay(ui, p, egui::Margin::same(14), |ui| {
                    ui.set_width(320.0);
                    // (taller than a small window once outfits are marked: what
                    // is above the foot scrolls, and Cancel stays in sight)
                    let most = (ui.ctx().content_rect().height() - 104.0).max(200.0);
                    crate::ui::scroll_area::ScrollArea::vertical()
                        .id_salt("standin_dress_scroll")
                        .max_height(most)
                        .min_scrolled_height(most)
                        .show(ui, |ui| {
                            ui.label(aurora_i18n::tr!("standin-dress-like-title", name = name.as_str()));
                            match &me {
                                Ok((_, outfit)) => {
                                    ui.label(dress_intro(outfit, picked_name.as_deref(), question.is_some()));
                                }
                                Err(r) => {
                                    ui.label(dress_words(*r, &outfit, &self.settings.standin_me_word));
                                }
                            }
                            // (not before what it would keep is shown for the word typed)
                            ui.add_enabled_ui(me.is_ok() && !typed_already, |ui| {
                                if question.is_some() {
                                    for line in &lines {
                                        ui.label(line.as_str());
                                    }
                                    worn = widgets::flat_button(ui, p, aurora_i18n::tr!("standin-dress-go-on")).clicked();
                                    return;
                                }
                                worn = widgets::flat_button(ui, p, aurora_i18n::tr!("standin-dress-worn")).clicked();
                                widgets::divider(ui, p);
                                ui.label(aurora_i18n::tr!("standin-wardrobe-title"));
                                let find = widgets::text_field(ui, true, &mut wardrobe.find, |b, _| {
                                    egui::TextEdit::singleline(b)
                                        .desired_width(f32::INFINITY)
                                        .hint_text(aurora_i18n::tr!("standin-wardrobe-find"))
                                });
                                if find.changed() {
                                    wardrobe.sift();
                                }
                                let (rows, shown) = (&wardrobe.rows, &wardrobe.shown);
                                let height = outfit_row_height(ui);
                                crate::ui::scroll_area::ScrollArea::vertical()
                                    .id_salt("standin_wardrobe")
                                    .max_height(4.0 * height)
                                    .show_rows(ui, height, shown.len(), |ui, range| {
                                        for row in shown[range].iter().map(|i| &rows[*i]) {
                                            if outfit_row(ui, p, row, &note(row), height, &mut marked) {
                                                picked = Some(row.id);
                                            }
                                        }
                                    });
                                if shown.is_empty() {
                                    ui.label(if wardrobe.listed {
                                        aurora_i18n::tr!("standin-wardrobe-none")
                                    } else {
                                        aurora_i18n::tr!("standin-wardrobe-reading")
                                    });
                                }
                                // (found by its folder's name too, so this marks a folder)
                                ui.horizontal(|ui| {
                                    if widgets::flat_button(ui, p, aurora_i18n::tr!("standin-keep-now-mark-found")).clicked() {
                                        marked.extend(shown.iter().map(|i| &rows[*i]).filter(|r| can_be_kept(r)).map(|r| r.id));
                                    }
                                    if !marked.is_empty()
                                        && widgets::flat_button(ui, p, aurora_i18n::tr!("standin-keep-now-unmark")).clicked()
                                    {
                                        marked.clear();
                                    }
                                });
                                // (those the run gets: a list made anew may have lost some)
                                let count = rows.iter().filter(|r| marked.contains(&r.id)).count();
                                if count > 0 {
                                    let open = aurora_i18n::tr!("standin-keep-now-open", count = count);
                                    keep_now = widgets::flat_button(ui, p, &open).clicked();
                                }
                                if wardrobe.left_out > 0 {
                                    let count = wardrobe.left_out;
                                    ui.label(aurora_i18n::tr!(
                                        "standin-wardrobe-left-out",
                                        count = count,
                                        word = word_now.as_str()
                                    ));
                                }
                            });
                            widgets::divider(ui, p);
                            ui.label(aurora_i18n::tr!("standin-dress-me-word"));
                            let field = widgets::text_field(ui, true, &mut word, |b, _| {
                                egui::TextEdit::singleline(b).desired_width(f32::INFINITY).char_limit(32)
                            });
                            entered = field.lost_focus();
                            widgets::divider(ui, p);
                            widgets::checkbox(ui, p, &mut keep, aurora_i18n::tr!("standin-pieces-keep"));
                            ui.label(aurora_i18n::tr!("standin-pieces-keep-note"));
                            forget = widgets::flat_button(ui, p, aurora_i18n::tr!("standin-pieces-forget")).clicked();
                        });
                    // (the foot, outside what scrolls)
                    let foot = if question.is_some() {
                        aurora_i18n::tr!("standin-dress-stop")
                    } else {
                        aurora_i18n::tr!("common-cancel")
                    };
                    cancel |= widgets::flat_button(ui, p, foot).clicked();
                });
            });
        let chosen: Vec<Uuid> = wardrobe.rows.iter().map(|r| r.id).filter(|id| marked.contains(id)).collect();
        self.standins.marked = marked;
        if keep_now {
            // (the run's window takes this one's place)
            self.outfit_keep_open(chosen);
            return;
        }
        // (the switch and "Forget" act at once, whatever is picked after)
        if keep != was_on {
            self.standin_set_keeping(keep);
        }
        // (a list half made knows the old word, or pieces since forgotten)
        if entered || forget {
            (wardrobe.at, wardrobe.making) = (f64::MIN, None);
        }
        if forget {
            self.standin_forget_pieces();
        }
        let mut word_changed = false;
        // Cancel leaves everything as it was, the word too
        if entered && !cancel && word != self.settings.standin_me_word {
            self.settings.standin_me_word = word.clone();
            self.settings.save();
            asked = f64::MIN;
            word_changed = true;
        }
        // a piece that is not here: named first, and asked again when another
        // has gone meanwhile
        let mut asking = question.is_some() && kept.is_none();
        // an outfit of the list, picked or asked about and gone on with
        let outfit_picked = match &kept {
            Some((id, question)) if worn && !cancel => Some((*id, question.pieces().copied().collect::<Vec<_>>())),
            _ => picked.map(|id| (id, Vec::new())),
        };
        if let Some((id, accepted)) = outfit_picked
            && !cancel
        {
            self.standin_load();
            let store = self.standin_piece_store();
            let outfit = wardrobe
                .rows
                .iter()
                .find(|r| r.id == id)
                .map(|r| r.name.clone())
                .unwrap_or_default();
            match self.world.dress_standin_in(number, id, &accepted, &store) {
                Ok(Some(question)) => wardrobe.asked = Some((id, question)),
                Ok(None) => {
                    self.standin_say(aurora_i18n::tr!(
                        "standin-wardrobe-dressed",
                        name = name.as_str(),
                        outfit = outfit.as_str()
                    ));
                    self.standin_save();
                    return;
                }
                Err(r) => {
                    let me = self.world.standin_me_name(number).unwrap_or_default();
                    self.standin_say(dress_words(r, &me, &self.settings.standin_me_word));
                    // (the rows say what is missing, from now on)
                    (wardrobe.at, wardrobe.making) = (f64::MIN, None);
                }
            }
            worn = false;
        } else if !worn && !cancel {
            wardrobe.asked = kept;
        } else if kept.is_some() {
            worn = false;
        } else if worn && !cancel {
            self.standin_load();
            let accepted: Vec<Uuid> = question.iter().flat_map(|q| q.pieces().copied()).collect();
            match self.world.dress_standin_in_worn(number, &accepted) {
                Ok(Some(_)) => (asking, worn) = (true, false),
                Ok(None) => self.standin_say(aurora_i18n::tr!("standin-dressed-worn", name = name.as_str())),
                Err(r) => {
                    let outfit = self.world.standin_me_name(number).unwrap_or_default();
                    self.standin_say(dress_words(r, &outfit, &self.settings.standin_me_word));
                }
            }
            // (one that cannot be drawn here has its outfit all the same)
            if !asking {
                self.standin_save();
            }
        }
        if !worn && !cancel {
            self.standins.dress_like = Some((number, word, asked));
            self.standins.dress_asking = asking.then_some(number);
            if word_changed {
                wardrobe.asked = None;
            }
            self.standins.wardrobe = Some(wardrobe);
        }
    }

    /// What stand-ins said lately, over the photo mode's full frame.
    pub(super) fn standin_notes_over_photo(&mut self, ctx: &egui::Context, p: &Palette) {
        // a photo with the interface does not take them in
        if self.snapshots.capturing.is_some_and(|c| c.interface) {
            return;
        }
        let now = ctx.input(|i| i.time);
        self.standins.over_photo.retain(|(at, _)| now - at < NOTE_SECONDS);
        if self.standins.over_photo.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("standin-notes-over-photo"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 64.0])
            .interactable(false)
            .show(ctx, |ui| {
                widgets::overlay(ui, p, egui::Margin::symmetric(16, 10), |ui| {
                    ui.set_max_width(480.0);
                    for (_, text) in &self.standins.over_photo {
                        ui.label(text);
                    }
                });
            });
    }

    fn standin_menu_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((number, at)) = self.standins.menu else {
            return;
        };
        let Some(name) = self.world.standin_name(number) else {
            self.standins.menu = None;
            return;
        };
        let adopted = self.world.adopted_standin() == Some(number);
        let adoptable = !adopted && self.world.can_adopt(number).is_ok();
        let hidden = self.world.standin_hidden(number);
        let follows = self.world.standin_follows(number);
        let id = self.world.standin_id(number);
        let held = id.is_some_and(|id| self.world.standin_held(&id).is_some());
        let here = !hidden && id.is_some_and(|id| self.world.objects.index_of_uuid(&id).is_some());
        let pos = egui::pos2(at.0, at.1) / ctx.pixels_per_point();
        let mut open = true;
        let mut chosen = None;
        let (has_copy, mut remove_copy) = (self.standins.has_copy, false);
        menu::popup_at(ctx, egui::Id::unique("standin_menu"), pos, &mut open, p, |ui| {
            menu::item_if(ui, p, "user-filled", &name, false);
            menu::separator(ui, p);
            if menu::item_if(ui, p, "user-filled", aurora_i18n::tr!("standin-menu-adopt"), adoptable) {
                chosen = Some(MenuAction::Adopt);
            }
            if menu::item(ui, p, "pencil-filled", aurora_i18n::tr!("standin-menu-rename")) {
                chosen = Some(MenuAction::Rename);
            }
            if menu::item(ui, p, "copy-filled", aurora_i18n::tr!("standin-menu-duplicate")) {
                chosen = Some(MenuAction::Duplicate);
            }
            if menu::item(ui, p, "shirt-filled", aurora_i18n::tr!("standin-menu-make-like-me")) {
                chosen = Some(MenuAction::Dress);
            }
            if menu::item(ui, p, "shirt-filled", aurora_i18n::tr!("standin-menu-dress-like")) {
                chosen = Some(MenuAction::DressLike);
            }
            if menu::item_if(ui, p, "logout", aurora_i18n::tr!("standin-menu-release"), adopted) {
                chosen = Some(MenuAction::Release);
            }
            if menu::check(ui, p, "eye-off", aurora_i18n::tr!("standin-menu-hide"), hidden, true) {
                chosen = Some(MenuAction::Hide(!hidden));
            }
            if menu::check(ui, p, "walk", aurora_i18n::tr!("standin-menu-follow"), follows, true) {
                chosen = Some(MenuAction::Follow(!follows));
            }
            if menu::item(ui, p, "arrows-down-up", aurora_i18n::tr!("standin-menu-hover")) {
                chosen = Some(MenuAction::Hover);
            }
            menu::separator(ui, p);
            if menu::item_if(ui, p, "accessible-filled", aurora_i18n::tr!("standin-menu-poser"), here) {
                chosen = Some(MenuAction::Poser);
            }
            if menu::item_if(ui, p, "accessible-filled", aurora_i18n::tr!("standin-menu-load-pose"), here) {
                chosen = Some(MenuAction::LoadPose);
            }
            if menu::item_if(
                ui,
                p,
                "accessible-filled",
                aurora_i18n::tr!("standin-menu-hold-pose"),
                here && !held,
            ) {
                chosen = Some(MenuAction::HoldPose);
            }
            if menu::item_if(ui, p, "x", aurora_i18n::tr!("standin-menu-clear-pose"), held) {
                chosen = Some(MenuAction::ClearPose);
            }
            if menu::item_if(ui, p, "restore", aurora_i18n::tr!("standin-menu-reset-pose"), here) {
                chosen = Some(MenuAction::ResetPose);
            }
            menu::separator(ui, p);
            if menu::item(ui, p, "trash-filled", aurora_i18n::tr!("standin-menu-delete")) {
                chosen = Some(MenuAction::Delete);
            }
            if has_copy {
                menu::separator(ui, p);
                if menu::item(ui, p, "trash-filled", aurora_i18n::tr!("standin-menu-remove-copy")) {
                    remove_copy = true;
                }
            }
        });
        if remove_copy {
            self.standins.menu = None;
            self.standin_remove_copy();
        }
        if !open || chosen.is_some() {
            self.standins.menu = None;
        }
        if let Some(action) = chosen {
            self.standin_menu_do(number, action);
        }
    }

    /// The hover height of one stand-in alone: a slider under its name.
    fn standin_hover_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(number) = self.standins.hover else {
            return;
        };
        let (Some(name), Some(mut value)) = (self.world.standin_name(number), self.world.standin_hover_height(number)) else {
            self.standins.hover = None;
            return;
        };
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let before = value;
        egui::Area::new(egui::Id::unique("standin_hover"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                widgets::overlay(ui, p, egui::Margin::same(14), |ui| {
                    ui.set_width(300.0);
                    ui.label(format!("{} · {name}", aurora_i18n::tr!("standin-menu-hover")));
                    ui.add(
                        egui::Slider::new(&mut value, crate::world::hover_height::MIN..=crate::world::hover_height::MAX)
                            .suffix(" m")
                            .step_by(0.01),
                    );
                    close |= widgets::flat_button(ui, p, aurora_i18n::tr!("common-close")).clicked();
                });
            });
        if value != before {
            let _ = self.world.set_standin_hover(number, value);
        }
        if close {
            self.standins.hover = None;
        }
    }

    fn standin_rename_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((number, mut text, focused)) = self.standins.rename.take() else {
            return;
        };
        if self.world.standin_name(number).is_none() {
            return;
        }
        let (mut save, mut cancel) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        egui::Area::new(egui::Id::unique("standin_rename"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                widgets::overlay(ui, p, egui::Margin::same(14), |ui| {
                    ui.set_width(260.0);
                    ui.label(aurora_i18n::tr!("standin-menu-rename"));
                    let field = widgets::text_field(ui, true, &mut text, |b, _| {
                        egui::TextEdit::singleline(b).desired_width(f32::INFINITY).char_limit(32)
                    });
                    if !focused {
                        field.request_focus();
                    }
                    save = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        save |= widgets::flat_button(ui, p, aurora_i18n::tr!("common-save")).clicked();
                        cancel |= widgets::flat_button(ui, p, aurora_i18n::tr!("common-cancel")).clicked();
                    });
                });
            });
        // a refused name stays in the field, to be corrected
        if !cancel && !(save && self.standin_rename(number, text.trim())) {
            self.standins.rename = Some((number, text, !save));
        }
    }

    /// Keep the camera of the stand-in we are leaving.
    fn standin_keep_view(&mut self) {
        if let Some(number) = self.standins.viewing.take()
            && let Some(position) = self.world.standin_place(number)
        {
            self.world.set_standin_view(number, self.camera.view_record());
            self.standins.views.insert(number, (self.camera.clone(), position));
        }
    }

    /// The camera of the stand-in as last left; behind it when it is new, or
    /// when a view fixed on a point was left and it has moved since.
    fn standin_take_view(&mut self, number: u32) {
        let position = self.world.standin_place(number).unwrap_or_default();
        match self.standins.views.get(&number) {
            Some((view, at)) if view.focus_on_avatar() || at.distance(position) < 2.0 => {
                self.camera = view.clone();
                self.camera.snap();
            }
            _ => match self.world.standin_view(number) {
                Some(view) => self.camera.apply_view_record(view),
                None => self.camera.default_view(),
            },
        }
        self.standins.viewing = Some(number);
    }

    pub(super) fn adopt_standin(&mut self, number: u32) -> Result<(), Refusal> {
        if self.world.adopted_standin() == Some(number) {
            return Ok(());
        }
        // checked first: a refusal must leave the hold and the camera alone
        self.world.can_adopt(number)?;
        self.standins.goto = None;
        // the network first: nothing of the switch reaches the region
        self.net.hold();
        if self.standins.home.is_none() {
            self.standins.home = Some(self.camera.clone());
        }
        // where the camera looked before the switch
        let looked = self.camera.forward();
        self.standin_keep_view();
        self.world.adopt_standin(number)?;
        self.standins.wait_keys = true;
        // a turn or a walk begun on one body does not go on with another
        self.selection_turn = None;
        self.autopilot = None;
        // turned to face where we looked only with "Turn toward the object I
        // select"
        if self.settings.turn_to_selected && looked.truncate().length_squared() > 1e-6 {
            self.world.agent.yaw = looked.y.atan2(looked.x);
        }
        self.standin_take_view(number);
        let name = self.world.standin_name(number).unwrap_or_default();
        self.standin_say(aurora_i18n::tr!("standin-adopted", name = name.as_str()));
        Ok(())
    }

    /// A double click on the world while a stand-in is driven: it goes
    /// there (the double-click action chosen: Teleport puts it there at once,
    /// Walk and Run walk it there), and nothing is asked of the region. True
    /// when it took the click.
    pub(super) fn standin_double_click(&mut self, point: Vec3, action: crate::autopilot::DoubleClick) -> bool {
        use crate::autopilot::DoubleClick;
        let Some(number) = self.world.adopted_standin() else {
            return false;
        };
        match action {
            DoubleClick::Nothing => {}
            DoubleClick::Teleport => {
                self.standins.goto = None;
                self.world.move_adopted_standin(point);
            }
            DoubleClick::Walk => self.standins.goto = Some((point, false)),
            DoubleClick::Run => self.standins.goto = Some((point, true)),
        }
        let _ = number;
        true
    }

    /// The keys that drive the adopted stand-in: ours, or, on its way to
    /// where a double click sent it, forward toward there until it arrives
    /// or a movement key is pressed.
    pub(super) fn standin_drive_input(&mut self) -> MoveInput {
        let input = self.standin_goto_input();
        self.standin_collide(input)
    }

    /// What is in the way of a stand-in that walks: it does not go through
    /// an object. Where a real avatar would step up, it has been raised
    /// already (`adopted_floor`); what is left ahead stops it. Flying, it
    /// goes where it likes, and a double click puts it where it is wanted.
    fn standin_collide(&mut self, mut input: MoveInput) -> MoveInput {
        let agent = &self.world.agent;
        let Some(number) = self.world.adopted_standin() else {
            return input;
        };
        let heading = walk_heading(&input, agent.yaw);
        if agent.flying || heading == Vec3::ZERO {
            self.standins.blocked = false;
            return input;
        }
        let half = self.world.standin_half(number);
        // from the feet, or from the tread it has just been raised onto
        let feet = (agent.position.z - half).max(self.adopted_floor().unwrap_or(f32::MIN));
        let blocked = feel_rays(agent.position, feet + 0.05, heading, half * 2.0)
            .into_iter()
            .any(|(origin, dir, length)| self.scene.preview_blocked(&self.world, origin, dir, length));
        if blocked != self.standins.blocked {
            self.standins.blocked = blocked;
            log::info!(
                "stand-in {number}: {} (feet {feet:.2}, heading {:.2}, {:.2})",
                if blocked { "held by an object ahead" } else { "free to walk on" },
                heading.x,
                heading.y
            );
        }
        if blocked {
            input.forward = false;
            input.back = false;
            input.strafe_left = false;
            input.strafe_right = false;
            self.standins.goto = None;
        }
        input
    }

    fn standin_goto_input(&mut self) -> MoveInput {
        let mut input = self.input;
        let Some((target, run)) = self.standins.goto else {
            return input;
        };
        let keys = input.forward || input.back || input.strafe_left || input.strafe_right || input.up || input.down;
        let delta = (target - self.world.agent.position).truncate();
        if keys || delta.length() < 0.4 || !delta.is_finite() {
            self.standins.goto = None;
            return input;
        }
        self.world.agent.yaw = delta.y.atan2(delta.x);
        input.forward = true;
        input.run = run;
        input
    }

    pub(super) fn release_standin(&mut self) {
        self.standins.goto = None;
        if let Some(number) = self.world.release_standin() {
            let name = self.world.standin_name(number).unwrap_or_default();
            self.standin_say(aurora_i18n::tr!("standin-released", name = name.as_str()));
        }
        self.standin_restore();
    }

    /// A logout, a quit or a lost link: back to the logged-in avatar first,
    /// so that the leaving itself (the bridge released, waiting rights, the
    /// place to reconnect to) is its own and nothing of it is held back.
    pub(super) fn end_standin_session(&mut self) {
        self.standins.marked.clear();
        self.standins.noted = None;
        self.standins.back = None;
        // (the note of a run stays, for the next login)
        self.outfit_keep_left();
        // (a piece being written is let finish, and what is gone is removed)
        self.standin_keep_end();
        let adopted = self.world.release_standin().is_some();
        self.standin_restore();
        self.standin_written(true);
        let waiting = std::mem::take(&mut self.standins.unwritten) | self.standins.failed_at.take().is_some();
        if self.standins.outfits.try_again() || adopted || waiting {
            self.standin_save();
            self.standin_written(true);
        }
    }

    /// The camera and the network given back, once none is adopted.
    fn standin_restore(&mut self) {
        if self.world.adopted_standin().is_some() {
            return;
        }
        self.standin_keep_view();
        if let Some(home) = self.standins.home.take() {
            self.selection_turn = None;
            self.autopilot = None;
            self.camera = home;
            self.camera.snap();
            self.standins.wait_keys = true;
        }
        if self.net.held() {
            self.net.release_hold();
        }
    }

    /// After the keys were read, before anything moves.
    pub(super) fn standin_keys(&mut self) {
        if self.standins.wait_keys {
            if self.input == MoveInput::default() {
                self.standins.wait_keys = false;
            } else {
                self.input = MoveInput::default();
            }
        }
        self.standin_demo_input();
    }

    /// Once a frame, after the movement.
    /// Scripted runs keep nothing, but for those that test keeping.
    fn standin_persists(&self) -> bool {
        !self.demo
            || matches!(
                Self::demo_mode().as_deref(),
                None | Some("save" | "restore" | "locks" | "locks-restore" | "offset" | "offset-restore" | "dress" | "dress-restore")
                    | Some("wardrobe" | "wardrobe-restore")
                    | Some("keepnow" | "keepnow-cut" | "keepnow-back" | "keepnow-faults")
            )
    }

    /// Once in the world, bring in what was kept for this account and grid.
    /// The files are copied, converted and read on a thread of their own; the
    /// stand-ins come when it is done, and none is made before.
    fn standin_load(&mut self) {
        if self.world.standins_loaded() || !self.world.standins_ready() {
            return;
        }
        let agent = self.world.agent_id;
        let grid = crate::world::social_history::grid_key(&self.settings.grid, &self.settings.custom_login_uri);
        if !self.standin_persists() {
            self.standin_forget_login();
            self.standin_bring_in(Saved::default());
            return;
        }
        // none is made until the kept ones are in: from the first frame of
        // every login, a job of an earlier one still running or not
        self.world.standins_loading();
        match self.standins.loading.take() {
            Some(mut job) if !job.thread.is_finished() => {
                if !job.said && job.since.elapsed() >= LOADING_WORD {
                    job.said = true;
                    self.standin_say(aurora_i18n::tr!("standin-loading"));
                }
                self.standins.loading = Some(job);
            }
            Some(job) if job.agent == agent && job.grid == grid => {
                let kept = job.thread.join();
                let saved = match kept {
                    Ok(kept) => self.standin_take_kept(kept),
                    Err(_) => {
                        log::warn!("stand-ins not read: the reading stopped short");
                        self.standin_say(aurora_i18n::tr!("standin-file-left"));
                        Saved::default()
                    }
                };
                self.standin_bring_in(saved);
            }
            // none yet, or one of another login
            _ => self.standin_start_loading(agent, grid),
        }
    }

    /// Nothing of an earlier login's stays.
    fn standin_forget_login(&mut self) {
        self.standins.keeping.forget_login();
        self.standin_written(true);
        self.standins.unwritten = false;
        self.standins.failed_at = None;
        self.standins.failed_said = false;
        self.standins.has_copy = false;
        self.standins.copy_window = false;
        self.standins.store = None;
        self.standins.saved = None;
        self.standins.views.clear();
        self.standins.viewing = None;
        self.standins.outfits = outfits::Keeper::default();
        self.standins.unsaved_said = false;
    }

    fn standin_start_loading(&mut self, agent: uuid::Uuid, grid: String) {
        self.standin_forget_login();
        let account = crate::settings::account_dir(&agent);
        let accounts = crate::settings::accounts_dir();
        let other_open = crate::logging::another_viewer_open();
        let (sealing, seals) = (self.standins.sealing.take(), self.standins.seals.clone());
        let of_grid = grid.clone();
        let thread = std::thread::Builder::new().name("standin-load".into()).spawn(move || {
            // before any outfit is read
            if sealing.is_some_and(|pass| pass.join().is_err()) {
                log::warn!("outfits of stand-ins: the sealing stopped short");
            }
            let seals = seals.unwrap_or_else(store::Seals::installation);
            let (loaded, waits) = store::open_account(&accounts, &account, &of_grid, &seals, other_open);
            Kept {
                path: store::path(&account, &of_grid),
                has_copy: !backup::copies(&account).is_empty(),
                untold: backup::untold(&account).is_some(),
                seals,
                loaded,
                waits,
            }
        });
        match thread {
            Ok(thread) => {
                self.standins.loading = Some(Loading {
                    agent,
                    grid,
                    since: std::time::Instant::now(),
                    said: false,
                    thread,
                });
            }
            Err(e) => {
                log::warn!("stand-ins not read: {e}");
                self.standin_say(aurora_i18n::tr!("standin-file-left"));
                self.standin_bring_in(Saved::default());
            }
        }
    }

    /// What to say of the reading, and the list to bring in.
    fn standin_take_kept(&mut self, kept: Kept) -> Saved {
        let Kept {
            seals,
            path,
            loaded,
            waits,
            has_copy,
            untold,
        } = kept;
        let keeps = seals.kept;
        self.standins.seals = Some(seals);
        let saved = match loaded {
            loaded @ (Loaded::Ok(_) | Loaded::Nothing) => {
                self.standins.store = Some(path);
                if !keeps {
                    self.standin_say(aurora_i18n::tr!("standin-unkept"));
                }
                match loaded {
                    Loaded::Ok(saved) => saved,
                    _ => Saved::default(),
                }
            }
            Loaded::NoCopy => {
                self.standin_say(aurora_i18n::tr!("standin-no-copy"));
                Saved::default()
            }
            Loaded::SetAside => {
                self.standin_say(aurora_i18n::tr!("standin-file-bad"));
                self.standins.store = Some(path);
                Saved::default()
            }
            Loaded::LeaveAlone => {
                self.standin_say(if waits {
                    aurora_i18n::tr!("standin-other-window")
                } else if !keeps {
                    aurora_i18n::tr!("standin-no-key")
                } else {
                    aurora_i18n::tr!("standin-file-left")
                });
                Saved::default()
            }
        };
        self.standins.has_copy = has_copy;
        self.standins.copy_window = untold;
        saved
    }

    fn standin_bring_in(&mut self, kept: Saved) {
        let folder = self.standins.store.as_deref().map(outfits::folder);
        let cache = self.scene.textures.cache_dir().to_owned();
        let keeper = &mut self.standins.outfits;
        let unread = self
            .world
            .restore_standins(kept, |id| keeper.read(folder.as_deref().ok_or(outfits::Unread::Lost)?, &cache, id));
        // what each names on disk, before anything is dressed anew
        keeper.name(&mut self.world.saved_standins());
        for (number, why) in unread {
            let name = self.world.standin_name(number).unwrap_or_default();
            self.standin_say(match why {
                outfits::Unread::Lost => aurora_i18n::tr!("standin-outfit-lost", name = name.as_str()),
                outfits::Unread::Locked => aurora_i18n::tr!("standin-outfit-locked", name = name.as_str()),
            });
        }
    }

    /// Write the file if what it should hold has changed.
    fn standin_save(&mut self) {
        self.standin_written(false);
        let Some(path) = self.standins.store.clone().filter(|_| self.world.standins_loaded()) else {
            return;
        };
        if self.standins.writing.is_some() {
            self.standins.unwritten = true;
            return;
        }
        if let Some(number) = self.world.adopted_standin() {
            self.world.set_standin_view(number, self.camera.view_record());
        }
        // the outfits first, so that the file never names one not yet written
        let (folder, worn) = (outfits::folder(&path), self.world.standin_outfits());
        let cache = self.scene.textures.cache_dir().to_owned();
        if !self.standins.outfits.keep(&folder, &cache, &worn) && !std::mem::replace(&mut self.standins.unsaved_said, true) {
            self.standin_say(aurora_i18n::tr!("standin-outfit-unsaved"));
        }
        if self.standins.outfits.take_failure() {
            self.standin_say_save_failed();
        }
        let mut kept = self.world.saved_standins();
        self.standins.outfits.name(&mut kept);
        kept.grid = self.standin_grid().1;
        // compared before it is written out: that costs milliseconds with
        // many held poses, every second
        let seals = self.standin_seals();
        // (no key kept: said at the load)
        if !seals.kept || self.standins.failed_at.is_some_and(|at| at.elapsed() < SAVE_RETRY) {
            return;
        }
        self.standins.unwritten = false;
        if self.standins.saved.as_ref() != Some(&kept) {
            let (to, list) = (path.clone(), kept.clone());
            let thread = std::thread::Builder::new()
                .name("standin-save".into())
                .spawn(move || store::save(&to, &list, &seals));
            match thread {
                Ok(thread) => self.standins.writing = Some(Writing { thread, path, list: kept }),
                Err(e) => log::warn!("stand-ins not saved: {e}"),
            }
        }
    }

    /// The end of the write under way, waited for when `wait`.
    fn standin_written(&mut self, wait: bool) {
        if self.standins.writing.as_ref().is_none_or(|w| !wait && !w.thread.is_finished()) {
            return;
        }
        let Some(writing) = self.standins.writing.take() else {
            return;
        };
        match writing.thread.join() {
            Ok(Ok(())) => {
                // only once the file, read back, no longer names them
                self.standins.outfits.forget(&outfits::folder(&writing.path), &writing.list);
                self.standins.saved = Some(writing.list);
                self.standins.failed_at = None;
                if self.standins.outfits.all_written() {
                    self.standins.failed_said = false;
                }
            }
            failed => {
                match failed {
                    Ok(Err(e)) => log::warn!("stand-ins not saved: {e}"),
                    _ => log::warn!("stand-ins not saved: the writing stopped short"),
                }
                self.standins.failed_at = Some(std::time::Instant::now());
                self.standin_say_save_failed();
            }
        }
    }

    fn standin_say_save_failed(&mut self) {
        if !std::mem::replace(&mut self.standins.failed_said, true) {
            self.standin_say(aurora_i18n::tr!("standin-save-failed"));
        }
    }

    fn standin_seals(&mut self) -> store::Seals {
        self.standins.seals.get_or_insert_with(store::Seals::installation).clone()
    }

    /// While the account's switch is on: keep what we wear, so that a stand-in
    /// can be dressed in it later without our wearing it. Off, nothing is
    /// written. Either way the pieces of items gone for good are removed.
    fn standin_keep(&mut self, elapsed: f32) {
        if self.world.agent_id.is_nil() || !self.standin_persists() {
            return;
        }
        let account = crate::settings::account_dir(&self.world.agent_id);
        if !self.world.standins_loaded() {
            return;
        }
        let grid = crate::world::social_history::grid_key(&self.settings.grid, &self.settings.custom_login_uri);
        let seals = &mut self.standins.seals;
        // (no key is made or read until there is something to do with it)
        let ended = self
            .standins
            .keeping
            .tick(&mut self.world, elapsed, &account, || piece_store(seals, &account, &grid));
        if let Some(Err(e)) = ended
            && !std::mem::replace(&mut self.standins.keeping.said, true)
        {
            log::warn!("pieces for stand-ins not kept: {e}");
            self.standin_say(aurora_i18n::tr!("standin-pieces-unsaved"));
        }
        self.standin_note_worn_layers();
    }

    /// The account's switch; none before a login, or where nothing is kept.
    pub(super) fn standin_keep_state(&self) -> Option<bool> {
        (!self.world.agent_id.is_nil() && self.standin_persists())
            .then(|| pieces::is_on(&crate::settings::account_dir(&self.world.agent_id)))
    }

    /// Press the switch, in "Dress like..." or in the Preferences.
    pub(super) fn standin_set_keeping(&mut self, on: bool) {
        if self.standin_keep_state().is_none() {
            return;
        }
        let account = crate::settings::account_dir(&self.world.agent_id);
        if let Err(e) = pieces::set_on(&account, on) {
            log::warn!("the switch for kept pieces not saved: {e}");
            self.standin_say(aurora_i18n::tr!("standin-pieces-switch-unsaved"));
        }
        self.standins.keeping.reset();
    }

    /// Where this account's "Keep now" notes what we wore.
    fn standin_note_file(&self) -> keep_now::NoteFile {
        let grid = crate::world::social_history::grid_key(&self.settings.grid, &self.settings.custom_login_uri);
        let account = crate::settings::account_dir(&self.world.agent_id);
        keep_now::NoteFile::new(&account, self.world.agent_id, &grid)
    }

    /// Why no "Keep now" run can be begun, as far as the stand-ins go.
    pub(super) fn standin_keep_now_blocked(&mut self) -> Option<batch::Blocked> {
        let loaded = self.standin_keep_state().is_some() && self.world.standins_loaded();
        if !loaded || !self.standins.seals.get_or_insert_with(store::Seals::installation).kept {
            Some(batch::Blocked::NoKey)
        } else if self.standin_note_file().there() {
            Some(batch::Blocked::Unfinished)
        } else if self.world.adopted_standin().is_some() {
            Some(batch::Blocked::Adopted)
        } else {
            None
        }
    }

    /// Before the first wear of a run: what we wear noted on disk, the
    /// pieces asked for whatever the switch says, and no look of its own.
    pub(super) fn standin_keep_now_begin(&mut self, start: &keep_now::Start) -> std::io::Result<()> {
        let seals = self.standins.seals.get_or_insert_with(store::Seals::installation).clone();
        let note = self.standin_note_file();
        note.write(start, &seals.key, seals.kept)?;
        self.standins.back = None;
        if let Err(e) = self.standin_piece_store().ask_begin() {
            let _ = note.remove();
            return Err(e);
        }
        self.standins.keeping.hold(true);
        Ok(())
    }

    /// See [`pieces::Keeping::keep_now`].
    pub(super) fn standin_keep_now_write(&mut self) -> std::io::Result<bool> {
        let store = self.standin_piece_store();
        self.standins.keeping.keep_now(&self.world, store)
    }

    pub(super) fn standin_keep_now_answer(&mut self) -> Option<pieces::Asked> {
        self.standins.keeping.answer()
    }

    /// The attachments of `outfit` that are not kept, and how many it has;
    /// none while it is not all read.
    pub(super) fn standin_keep_now_not_kept(
        &mut self,
        outfit: Uuid,
        unwritable: &std::collections::HashSet<Uuid>,
    ) -> Option<(usize, Vec<Uuid>)> {
        let objects = self.world.standin_outfit_objects(outfit)?;
        let left = self.standin_piece_store().not_kept(&objects, unwritable);
        Some((objects.len(), left))
    }

    /// Those of `outfits` whose attachments are all kept, the store listed
    /// once for all of them.
    pub(super) fn standin_keep_now_kept(&mut self, outfits: &[Uuid]) -> std::collections::HashSet<Uuid> {
        if self.standin_keep_state().is_none() {
            return Default::default();
        }
        let objects: Vec<(Uuid, Vec<Uuid>)> = outfits
            .iter()
            .filter_map(|id| Some((*id, self.world.standin_outfit_objects(*id)?)))
            .collect();
        let stored = self
            .standin_piece_store()
            .stored(objects.iter().flat_map(|(_, items)| items.iter().copied()));
        objects
            .into_iter()
            .filter(|(_, items)| items.iter().all(|item| stored.contains(item)))
            .map(|(id, _)| id)
            .collect()
    }

    /// The layers and shape of `outfit`, noted with the pieces.
    pub(super) fn standin_note_layers(&mut self, outfit: Uuid) -> std::io::Result<()> {
        match self.world.standin_outfit_layers(outfit) {
            Some(layers) => self.standin_piece_store().note_layers(outfit, &layers),
            None => Ok(()),
        }
    }

    /// While the switch is on: the layers of the outfit worn, once it is
    /// saved as that outfit and when they change.
    fn standin_note_worn_layers(&mut self) {
        let inv = &self.world.inventory;
        let Some(outfit) = crate::world::appearance::base(inv).filter(|_| !crate::world::appearance::dirty(inv)) else {
            return;
        };
        if self.standin_keep_state() != Some(true) {
            return;
        }
        let Some(layers) = self.world.standin_outfit_layers(outfit) else {
            return;
        };
        let noted = (outfit, layers);
        if self.standins.noted.as_ref() == Some(&noted) {
            return;
        }
        if let Err(e) = self.standin_piece_store().note_layers(noted.0, &noted.1) {
            log::warn!("layers of an outfit not noted: {e}");
        }
        self.standins.noted = Some(noted);
    }

    /// The run wears nothing more: what we wear is looked at by the switch
    /// again.
    pub(super) fn standin_keep_now_end(&mut self) {
        self.standins.keeping.hold(false);
        self.standin_piece_store().ask_end();
    }

    /// The note a run left behind, read once; none before it can be read:
    /// without our key it would look shut.
    pub(super) fn standin_keep_now_note(&mut self) -> Option<keep_now::Note> {
        if self.standins.back.is_none() {
            if self.standin_keep_state().is_none() || !self.world.standins_loaded() {
                return None;
            }
            let seals = self.standins.seals.get_or_insert_with(store::Seals::installation).clone();
            if !seals.kept {
                return None;
            }
            let note = self.standin_note_file().read(&seals.key, seals.other.as_ref());
            self.standins.back = Some(note);
        }
        self.standins.back.clone()
    }

    /// What we wore is on again, or the note is pressed away.
    pub(super) fn standin_keep_now_back(&mut self) {
        self.standins.back = None;
        if let Err(e) = self.standin_note_file().remove() {
            log::warn!("the note of a \"Keep now\" run not removed: {e}");
        }
    }

    /// The kept pieces of this account on this grid.
    pub(super) fn standin_piece_store(&mut self) -> pieces::PieceStore {
        let grid = crate::world::social_history::grid_key(&self.settings.grid, &self.settings.custom_login_uri);
        let account = crate::settings::account_dir(&self.world.agent_id);
        piece_store(&mut self.standins.seals, &account, &grid)
    }

    /// As we leave: see [`pieces::Keeping::end`].
    fn standin_keep_end(&mut self) {
        const AT_MOST: std::time::Duration = std::time::Duration::from_secs(2);
        if self.world.agent_id.is_nil() || !self.standin_persists() {
            self.standins.keeping.wait_briefly(AT_MOST);
            return;
        }
        let account = crate::settings::account_dir(&self.world.agent_id);
        let grid = crate::world::social_history::grid_key(&self.settings.grid, &self.settings.custom_login_uri);
        let seals = &mut self.standins.seals;
        let store = || piece_store(seals, &account, &grid);
        self.standins.keeping.end(&mut self.world, &account, store, AT_MOST);
    }

    /// "Forget kept pieces": all of this account's, on every grid, and the
    /// switch off with them.
    pub(super) fn standin_forget_pieces(&mut self) {
        if self.standin_keep_state().is_none() {
            return;
        }
        // (a run would keep again what is to be forgotten)
        self.outfit_keep_forgotten();
        let _ = self.standins.keeping.wait();
        let account = crate::settings::account_dir(&self.world.agent_id);
        let removed = pieces::forget(&account);
        self.standins.noted = None;
        self.standins.keeping.reset();
        self.world.standin_pieces_forgotten();
        // (a list half made knows pieces now gone)
        if let Some(wardrobe) = &mut self.standins.wardrobe {
            (wardrobe.at, wardrobe.making) = (f64::MIN, None);
        }
        match removed {
            Ok(()) => self.standin_say(aurora_i18n::tr!("standin-pieces-forgotten")),
            Err(e) => {
                log::warn!("the kept pieces not removed: {e}");
                self.standin_say(aurora_i18n::tr!("standin-pieces-not-forgotten"));
            }
        }
    }

    fn standin_remove_copy(&mut self) {
        let account = crate::settings::account_dir(&self.world.agent_id);
        match backup::remove(&account) {
            Ok(()) => self.standin_say(aurora_i18n::tr!("standin-copy-removed")),
            Err(e) => {
                log::warn!("the copy of the stand-ins not removed: {e}");
                self.standin_say(aurora_i18n::tr!("standin-copy-not-removed"));
            }
        }
        self.standins.has_copy = !backup::copies(&account).is_empty();
        self.standins.copy_window = false;
    }

    /// Once: the folder was copied before it was converted.
    fn standin_copy_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.standins.copy_window {
            return;
        }
        let account = crate::settings::account_dir(&self.world.agent_id);
        let shown = backup::copies(&account);
        let folder = shown.last().map(|c| crate::cache_location::display(c)).unwrap_or_default();
        let (mut remove, mut keep) = (false, false);
        let modal = widgets::Modal::new(egui::Id::unique("standin_copy")).show(ctx, |ui| {
            ui.set_width(460.0);
            let text = aurora_i18n::tr!("standin-copy-kept", folder = folder.as_str());
            ui.add(
                egui::Label::new(egui::RichText::new(text).size(12.5).color(p.ink))
                    .wrap()
                    .selectable(true),
            );
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(aurora_i18n::tr!("standin-copy-old-poses"))
                        .size(12.5)
                        .color(p.muted),
                )
                .wrap()
                .selectable(true),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                use widgets::ActionKind::{Flat, Primary};
                let size = egui::vec2(160.0, 30.0);
                keep = widgets::action_button(ui, p, "check", aurora_i18n::tr!("standin-copy-keep"), Primary, size).clicked();
                remove = widgets::action_button(ui, p, "trash-filled", aurora_i18n::tr!("standin-copy-remove"), Flat, size).clicked();
            });
        });
        if remove {
            self.standin_remove_copy();
        } else if keep || modal.should_close() {
            backup::told(&account, std::time::SystemTime::now());
            self.standins.copy_window = false;
        }
    }

    fn standin_report_arrival(&mut self) {
        let Some(arrival) = self.world.take_standin_arrival() else {
            return;
        };
        let names = |numbers: &[u32]| {
            numbers
                .iter()
                .map(|&n| {
                    let name = self.world.standin_name(n).unwrap_or_default();
                    if self.world.standin_hidden(n) {
                        format!("{name} ({})", aurora_i18n::tr!("standin-is-hidden"))
                    } else {
                        name
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (came, found) = (names(&arrival.came), names(&arrival.found));
        if !came.is_empty() {
            self.standin_say(aurora_i18n::tr!("standin-came", names = came.as_str()));
        }
        if !found.is_empty() {
            self.standin_say(aurora_i18n::tr!("standin-found", names = found.as_str()));
        }
    }

    pub(super) fn standin_frame(&mut self, dt: f32) {
        self.standin_load();
        self.media.gate = self.net.web_gate();
        let held = self.net.held();
        self.inventory_ui.standin_adopted = held;
        self.egui_ctx
            .data_mut(|d| d.insert_temp(egui::Id::unique(crate::ui::web_view::ACTS_AS_YOU), held));
        match self.world.update_standins(dt) {
            Some(Change::Released(number)) => {
                let name = self.world.standin_name(number).unwrap_or_default();
                self.standin_say(aurora_i18n::tr!("standin-released", name = name.as_str()));
            }
            Some(Change::Resume(number)) => {
                if let Err(r) = self.adopt_standin(number) {
                    self.standin_say(refusal(r));
                }
            }
            None => {}
        }
        let waiting = self.world.standin_awaits_outfit();
        if waiting && !self.standins.waiting_said {
            self.standin_say(aurora_i18n::tr!("standin-outfit-waiting"));
        }
        self.standins.waiting_said = waiting;
        // (a logout or a new world drops the adoption by itself)
        self.standin_restore();
        for (number, position) in self.world.unsettled_standins() {
            let half = self.world.standin_half(number);
            let floor = self.standin_floor(position, half, STEP_UP);
            self.world.settle_standin(number, floor);
        }
        for name in self.net.take_dropped() {
            if !QUIET.contains(&name.as_str()) {
                self.standin_say(aurora_i18n::tr!("standin-not-sent", action = name));
            }
        }
        for (number, position) in self.world.rechecks_due() {
            let half = self.world.standin_half(number);
            let floor = self.standin_floor(position, half, STEP_UP);
            self.world.recheck_standin(number, floor);
        }
        self.standin_report_arrival();
        self.standin_demo();
        self.standins.since_save += dt;
        if self.standins.since_save >= 1.0 {
            self.standins.since_save = 0.0;
            self.standin_save();
            self.standin_keep(1.0);
        }
    }

    fn demo_mode() -> Option<String> {
        std::env::var("AURORA_DEMO_STANDINS").ok()
    }

    fn standin_demo_input(&mut self) {
        if !self.demo || Self::demo_mode().is_none() {
            return;
        }
        if let Some(start) = self.standins.demo.start
            && ((start + 60..start + 180).contains(&self.frame_count) || (start + 420..start + 560).contains(&self.frame_count))
            && self.world.adopted_standin().is_some()
        {
            self.input = MoveInput {
                forward: true,
                ..Default::default()
            };
        }
    }

    fn demo_check(&mut self, ok: bool, what: &str) {
        if ok {
            log::info!("demo standins: ok: {what}");
        } else {
            self.standins.demo.failures += 1;
            log::error!("demo standins: FAIL: {what}");
        }
    }

    /// Before a scripted walk: the adopted stand-in goes where nothing of
    /// the demo scene is ahead of it (the plaza's fountain is solid and
    /// stops it), and the walk is measured from there.
    fn standin_demo_to_clear_ground(&mut self) {
        let clear = self.world.own_agent().position + Vec3::new(0.0, 3.0, -STAND);
        self.world.move_adopted_standin(clear);
        self.standins.demo.from = self.world.agent.position;
    }

    fn standin_position(&self, number: u32) -> Option<Vec3> {
        let id = self.world.standin_id(number)?;
        let index = self.world.objects.index_of_uuid(&id)?;
        Some(self.world.objects.get(index)?.position)
    }

    /// `AURORA_DEMO_STANDINS=offset`: the Poser's avatar position moves a
    /// stand-in's drawn body away from its place; its name, a right click and
    /// what it is left out of the picture by go with it. `=offset-restore` in
    /// a second run checks the same of the kept pose.
    fn standin_demo_offset(&mut self, first: bool) {
        if self.frame_count < 600 || !self.world.standins_loaded() {
            return;
        }
        let Some(start) = self.standins.demo.start else {
            self.standin_demo_clips();
            if first {
                for (number, ..) in self.world.standin_list() {
                    let _ = self.world.remove_standin(number);
                }
                if self.world.new_standin(false).is_err() {
                    return;
                }
            }
            self.standins.demo.start = Some(self.frame_count);
            return;
        };
        let Some(number) = self.world.standin_list().first().map(|s| s.0) else {
            if self.frame_count == start + 1 {
                self.demo_check(false, "a stand-in is here");
            }
            return;
        };
        let Some(id) = self.world.standin_id(number) else {
            return;
        };
        let step = self.frame_count - start;
        let mut done = false;
        match (first, step) {
            (true, 90) => self.standin_open_poser(number),
            // posed and not moved: nothing to shift
            (true, 175) => {
                let shift = self.scene.standin_shift(&self.world, &id).length();
                self.demo_check(shift < 0.2, &format!("posed and not moved, it stays at its place ({shift:.2} m)"));
            }
            (true, 180) => {
                let by = Vec3::new(1.5, 1.5, 0.6);
                let moved = self
                    .ik_editor
                    .demo_standin_pose(&self.world, id, &[], &[("mPelvis", by)], &["mPelvis"]);
                self.demo_check(moved.is_some(), "the whole avatar moved in the Poser");
            }
            (true, 260) => self.standin_demo_follows(id, "posed"),
            (false, 200) => self.standin_demo_follows(id, "found again"),
            (true, 265) | (false, 205) => {
                self.standins.click = self.standins.screen.iter().find(|s| s.0 == id).map(|s| s.1);
            }
            (true, 280) | (false, 220) => {
                let menu = self.standins.menu.map(|m| m.0);
                self.demo_check(
                    menu == Some(number),
                    &format!("a right click on the drawn body opens its menu ({menu:?})"),
                );
                self.standins.menu = None;
            }
            (true, 285) | (false, 225) => {
                self.standins.click = self.standins.places.iter().find(|s| s.0 == id).map(|s| s.1);
            }
            (true, 295) | (false, 235) => {
                let menu = self.standins.menu.map(|m| m.0);
                self.demo_check(
                    menu.is_none(),
                    &format!("a right click on its empty place opens nothing of it ({menu:?})"),
                );
                self.standins.menu = None;
                self.context_menu = None;
            }
            // farther than a posed body may stand from its place and still
            // have bounds of its own (4 m): looked at from here
            (true, 300) => {
                let by = Vec3::new(2.0, 2.0, 0.0);
                self.ik_editor
                    .demo_standin_pose(&self.world, id, &[], &[("mPelvis", by)], &["mPelvis"]);
            }
            (true, 380) => {
                self.standin_demo_follows(id, "moved far");
                // back into view for the second run
                let by = Vec3::new(-2.0, -2.0, 0.0);
                self.ik_editor
                    .demo_standin_pose(&self.world, id, &[], &[("mPelvis", by)], &["mPelvis"]);
            }
            // the pose is held once the Poser is closed
            (true, 400) => self.ik_editor.stop_editing(),
            (true, 450) => self.standin_demo_follows(id, "held, the Poser closed"),
            (true, 455) => {
                self.standins.click = self.standins.screen.iter().find(|s| s.0 == id).map(|s| s.1);
            }
            (true, 470) => {
                let menu = self.standins.menu.map(|m| m.0);
                self.demo_check(
                    menu == Some(number),
                    &format!("held: a right click on it opens its menu ({menu:?})"),
                );
                self.standins.menu = None;
            }
            (true, 480) | (false, 300) => done = true,
            _ => {}
        }
        if done {
            let failures = self.standins.demo.failures;
            log::info!(
                "demo standins: {} ({failures} failures)",
                if failures == 0 { "PASS" } else { "FAIL" }
            );
        }
    }

    /// The name and the bounds of the stand-in are where its body is drawn.
    fn standin_demo_follows(&mut self, id: Uuid, when: &str) {
        let now = std::time::Instant::now();
        let drawn = self.scene.joint_world(&self.world, &id, "mPelvis", now);
        let index = self.world.objects.index_of_uuid(&id);
        let place = index.and_then(|i| self.world.objects.get(i)).map(|o| o.position);
        let (Some(drawn), Some(place), Some(index)) = (drawn, place, index) else {
            self.demo_check(false, &format!("{when}: a body to look at"));
            return;
        };
        let away = drawn.truncate().distance(place.truncate());
        self.demo_check(away > 1.5, &format!("{when}: the body is drawn {away:.1} m from its place"));
        let tag = self.standins.tags_at.iter().find(|s| s.0 == id).map(|s| s.1);
        let off = tag.map(|at| (at.truncate().distance(drawn.truncate()), at.z - drawn.z));
        self.demo_check(
            off.is_some_and(|(level, up)| level < 0.25 && (0.6..1.6).contains(&up)),
            &format!("{when}: its name is over the body (level, up: {off:?})"),
        );
        let bounds = self.scene.avatar_bounds(index);
        let held = bounds.map(|(pick, sphere, radius)| (pick.distance(drawn), sphere.distance(drawn), radius));
        self.demo_check(
            held.is_some_and(|(pick, sphere, radius)| pick < 0.4 && sphere < 0.6 && radius > 0.3),
            &format!("{when}: it is picked and culled where it is drawn (click, sphere, radius: {held:?})"),
        );
        // (with AURORA_DEMO_MESH_BODY: a rigged mesh body and stockings)
        let worn = self.scene.rigged_worn_spheres(index);
        let out = worn.iter().filter(|(at, radius)| at.distance(drawn) > *radius).count();
        self.demo_check(
            out == 0,
            &format!("{when}: its {} rigged meshes too ({out} left behind)", worn.len()),
        );
    }

    /// `AURORA_DEMO_STANDINS=save`, then `=restore` in a second run: three are
    /// made, named, hidden and kept; the next run finds them.
    fn standin_demo_store(&mut self, save: bool) {
        if self.standins.demo.start.is_some() || self.frame_count < 600 || !self.world.standins_loaded() {
            return;
        }
        self.standin_demo_clips();
        if save {
            for (number, ..) in self.world.standin_list() {
                let _ = self.world.remove_standin(number);
            }
            let made: Vec<u32> = (0..3).filter_map(|_| self.world.new_standin(false).ok()).collect();
            if made.len() < 3 {
                return;
            }
            let ok = self.world.rename_standin(made[1], "Rose").is_ok()
                && self.world.set_standin_hidden(made[2], true).is_ok()
                && self.world.set_standin_follow(made[0], true).is_ok();
            self.demo_check(ok, "three made, one named, one hidden");
            self.standin_save();
            self.standin_written(true);
            let written = self.standins.saved.as_ref().is_some_and(|s| s.standins.len() == 3);
            self.demo_check(written, "kept on disk");
        } else {
            let list = self.world.standin_list();
            self.demo_check(list.len() == 3, &format!("three found again ({})", list.len()));
            let rose = self.world.find_standin("Rose");
            self.demo_check(rose.is_some_and(|n| self.standin_position(n).is_some()), "Rose is here");
            let hidden = list.iter().filter(|s| self.world.standin_hidden(s.0)).count();
            self.demo_check(hidden == 1, "one still hidden");
        }
        self.standins.demo.start = Some(self.frame_count);
        let verdict = if self.standins.demo.failures == 0 { "PASS" } else { "FAIL" };
        log::info!("demo standins: {verdict} ({} failures)", self.standins.demo.failures);
    }

    /// `AURORA_DEMO_STANDINS=dress`: one stand-in in a yellow piece of a
    /// made-up "Me" outfit and a blue one, while we change the blue for a red
    /// one. Its menu and "What you wear now" are clicked from outside; the
    /// verdict is what it wears then. `=dress-restore` looks at it again.
    fn standin_demo_dress(&mut self, first: bool) {
        use crate::world::standins::dress::{DEMO_BLUE, DEMO_RED, DEMO_YELLOW};
        let done = self.standins.demo.failures > 0 || !self.standins.demo.places.is_empty();
        if done {
            return;
        }
        if first && self.frame_count == 300 {
            self.world.demo_me_outfit();
        }
        if self.frame_count < 600 || !self.world.standins_loaded() {
            return;
        }
        if self.standins.demo.since.is_none() {
            self.standin_demo_clips();
            if !first || self.world.new_standin(false).is_ok() {
                self.standins.demo.start = Some(self.frame_count);
                self.standins.demo.since = Some(std::time::Instant::now());
            }
            return;
        }
        let number = self.world.standin_list().first().map_or(0, |s| s.0);
        let worn = self.world.standin_worn_items(number);
        let has = |id: u128| worn.contains(&Uuid::from_u128(id));
        let open = self.standins.dress_like.is_some();
        self.standins.demo.opened |= open;
        self.standins.demo.asked |= self.standins.dress_asking.is_some();
        let as_before = has(DEMO_YELLOW) && has(DEMO_BLUE) && !has(DEMO_RED);
        if self.standins.demo.asked && !self.standins.demo.stopped && !open && as_before {
            self.standins.demo.stopped = true;
            self.demo_check(true, "it asked, and Stop took nothing off");
        }
        if first && self.standins.demo.start.is_some_and(|s| self.frame_count == s + 30) {
            let as_made = has(DEMO_YELLOW) && has(DEMO_BLUE) && !has(DEMO_RED);
            self.demo_check(as_made, "made in the yellow piece and the blue one");
            self.world.demo_change_worn();
        }
        // (dressed by presses from outside, or found again: each takes a while)
        let waited = self.standins.demo.since.map_or(0.0, |s| s.elapsed().as_secs_f32());
        let late = waited > if first { 300.0 } else { 40.0 };
        if has(DEMO_YELLOW) && has(DEMO_RED) && !has(DEMO_BLUE) {
            if first {
                let stopped = self.standins.demo.stopped;
                self.demo_check(stopped, "asked before it dressed, and Stop was answered once");
            }
            self.demo_check(true, "it wears the Me piece and ours, and the other one is off");
            // (said once)
            self.standins.demo.places.push([0.0; 3]);
            let verdict = if self.standins.demo.failures == 0 { "PASS" } else { "FAIL" };
            log::info!("demo standins: {verdict} ({} failures)", self.standins.demo.failures);
        } else if late && first && !self.standins.demo.opened {
            // (nothing was pressed: that says nothing about the feature)
            self.standins.demo.places.push([0.0; 3]);
            log::info!("demo standins: not run (the window was never opened)");
        } else if late {
            self.demo_check(false, &format!("dressed, {} pieces worn", worn.len()));
            log::info!("demo standins: FAIL ({} failures)", self.standins.demo.failures);
        }
    }

    /// `AURORA_DEMO_STANDINS=wardrobe`: one stand-in in the yellow piece and
    /// the blue one, while we change the blue for a red one, and made-up
    /// outfits of every kind. The switch and a row are pressed from outside;
    /// the verdict is that it wears the red piece after we took it off.
    /// `=wardrobe-restore` shows the list again, and "Forget" is pressed.
    fn standin_demo_wardrobe(&mut self, first: bool) {
        use crate::world::standins::dress::{DEMO_BLUE, DEMO_RED, DEMO_YELLOW};
        const DONE: u8 = 9;
        if self.standins.demo.step == DONE {
            return;
        }
        if self.frame_count == 300 {
            self.world.demo_me_outfit();
            self.world.demo_outfits();
        }
        if self.frame_count < 600 || !self.world.standins_loaded() {
            return;
        }
        if self.standins.demo.since.is_none() {
            self.standin_demo_clips();
            if !first || self.world.new_standin(false).is_ok() {
                self.standins.demo.start = Some(self.frame_count);
                self.standins.demo.since = Some(std::time::Instant::now());
            }
            return;
        }
        let number = self.world.standin_list().first().map_or(0, |s| s.0);
        let worn = self.world.standin_worn_items(number);
        let has = |id: u128| worn.contains(&Uuid::from_u128(id));
        let red = Uuid::from_u128(DEMO_RED);
        let kept = self.standin_piece_store().stored([red]).contains(&red);
        let waited = self.standins.demo.since.map_or(0.0, |s| s.elapsed().as_secs_f32());
        let start = self.standins.demo.start.unwrap_or_default();
        let mut finish = false;
        if self.standins.demo.step == 0 && self.frame_count == start + 30 {
            if first {
                let as_made = has(DEMO_YELLOW) && has(DEMO_BLUE) && !has(DEMO_RED);
                self.demo_check(as_made, "made in the yellow piece and the blue one");
                self.world.demo_change_worn();
                let off = self.standin_keep_state() == Some(false) && !kept;
                self.demo_check(off, "the switch is off until pressed, and nothing is kept");
            }
            self.standin_read_me_outfits();
            self.standin_menu_do(number, MenuAction::DressLike);
            self.standins.demo.step = 1;
        } else if self.standins.demo.step == 1 && first && self.standin_keep_state() == Some(true) && kept {
            self.demo_check(true, "the switch is on and the red hat we wear is kept");
            self.world.demo_take_off(DEMO_RED);
            let off = !self.world.outfit_attachment_items().contains(&red);
            self.demo_check(off, "and it is off us again");
            self.standins.demo.step = 2;
        } else if self.standins.demo.step == 2 && first {
            let asking = self.standins.wardrobe.as_ref().is_some_and(|w| w.asked.is_some());
            self.standins.demo.asked |= asking;
            let as_before = has(DEMO_YELLOW) && has(DEMO_BLUE) && !has(DEMO_RED);
            if self.standins.demo.asked && !self.standins.demo.stopped && self.standins.dress_like.is_none() && as_before {
                self.standins.demo.stopped = true;
                self.demo_check(true, "it asked about the piece never kept, and Stop took nothing off");
                self.standin_menu_do(number, MenuAction::DressLike);
            }
            if has(DEMO_YELLOW) && has(DEMO_RED) && !has(DEMO_BLUE) {
                let stopped = self.standins.demo.stopped;
                self.demo_check(stopped, "asked before it dressed, and Stop was answered once");
                let off = !self.world.outfit_attachment_items().contains(&red);
                self.demo_check(off, "it wears the red hat from the kept pieces, which we do not wear");
                finish = true;
            }
        } else if self.standins.demo.step == 1 && !first {
            let ready = self.standins.wardrobe.as_ref().is_some_and(|w| {
                w.rows
                    .iter()
                    .any(|r| r.name == "Demo apple-red evening" && matches!(r.row, pieces::Row::Ready { .. }))
            });
            if ready {
                let still = kept && self.standin_keep_state() == Some(true);
                self.demo_check(still, "after a restart the switch is on, the red hat kept and its outfit ready");
                self.standins.demo.step = 2;
            }
        } else if self.standins.demo.step == 2 && !first && !kept {
            let off = self.standin_keep_state() == Some(false);
            self.demo_check(off, "Forget removed the kept red hat and switched keeping off");
            finish = true;
        }
        if !finish && waited > 420.0 {
            if self.standins.demo.step < 2 {
                log::info!("demo standins: not run (step {})", self.standins.demo.step);
                self.standins.demo.step = DONE;
                return;
            }
            self.demo_check(false, &format!("waited too long, {} pieces worn", worn.len()));
            finish = true;
        }
        if finish {
            self.standins.demo.step = DONE;
            let verdict = if self.standins.demo.failures == 0 { "PASS" } else { "FAIL" };
            log::info!("demo standins: {verdict} ({} failures)", self.standins.demo.failures);
        }
    }

    /// `AURORA_DEMO_STANDINS=keepnow`: we wear the made-up "Me" outfit, and
    /// "Dress like..." opens. The marks, "Keep now", Start and Stop are
    /// pressed from outside. `=keepnow-cut` ends the program in the middle of
    /// the run, as a crash does; `=keepnow-back` is the start after it, where
    /// "put back" is pressed, with "Demo autumn suit" on. `=keepnow-faults`
    /// has a piece that cannot be written, one that is gone and one that gets
    /// locked. What is on us is logged before, during and after.
    fn standin_demo_keep_now(&mut self, way: &str) {
        use crate::world::standins::dress::DEMO_RED;
        const DONE: u8 = 9;
        if self.standins.demo.step == DONE {
            return;
        }
        let me = Uuid::from_u128(0x57a9_d001);
        if self.frame_count == 300 {
            self.world.demo_me_outfit();
            self.world.demo_outfits();
            self.world.demo_me_layers();
            if way == "-faults" {
                self.world.demo_keep_faults();
                self.settings.rlva_enabled = true;
                self.rlva_sync_settings();
            }
        }
        if self.frame_count < 600 || !self.world.standins_loaded() {
            return;
        }
        if self.standins.demo.since.is_none() {
            self.standin_demo_clips();
            if self.world.new_standin(false).is_ok() {
                self.standins.demo.start = Some(self.frame_count);
                self.standins.demo.since = Some(std::time::Instant::now());
            }
            return;
        }
        let number = self.world.standin_list().first().map_or(0, |s| s.0);
        let base = crate::world::appearance::base(&self.world.inventory);
        let noted = self.standin_note_file().there();
        let off = self.standin_keep_state() == Some(false);
        let waited = self.standins.demo.since.map_or(0.0, |s| s.elapsed().as_secs_f32());
        let start = self.standins.demo.start.unwrap_or_default();
        let seen = self.outfit_keep_seen();
        let mut finish = false;
        match self.standins.demo.step {
            0 if way == "-back" && self.frame_count >= start + 400 => {
                let untouched = noted && base != Some(me);
                self.demo_check(untouched, "the note is there and nothing was put on by itself");
                let suit = Uuid::from_u128(0x57a9_d102);
                self.apply_appearance_action(crate::world::appearance::Action::Wear(suit, false));
                self.standins.demo.step = 3;
            }
            0 if way != "-back" && self.frame_count == start + 30 => {
                self.apply_appearance_action(crate::world::appearance::Action::Wear(me, false));
                self.standins.demo.step = 1;
            }
            // (the made-up avatar's body parts are not in "Me": saved, as Start
            // asks)
            1 if base == Some(me) && self.frame_count == start + 150 => {
                if crate::world::appearance::dirty(&self.world.inventory) {
                    self.apply_appearance_action(crate::world::appearance::Action::Save(None));
                }
            }
            1 if base == Some(me) && self.frame_count >= start + 200 && !crate::world::appearance::dirty(&self.world.inventory) => {
                self.demo_check(off && !noted, "we wear Me, the switch is off and there is no note");
                self.standin_demo_log_worn("before Start");
                if way == "-faults"
                    && let Err(e) = self.standin_piece_store().demo_block(Uuid::from_u128(DEMO_RED))
                {
                    log::info!("demo standins: the red hat's file could not be blocked: {e}");
                }
                self.standin_read_me_outfits();
                self.standin_menu_do(number, MenuAction::DressLike);
                self.standins.demo.step = 2;
            }
            3 if self.frame_count >= start + 700 && base != Some(me) => {
                self.standin_demo_log_worn("before put back");
                self.standins.demo.step = 2;
            }
            2 if way == "-back" => {
                if !noted && base == Some(me) && self.standin_demo_settled() {
                    self.standin_demo_log_worn("after put back");
                    self.demo_check(true, "put back: we wear Me again and the note is gone");
                    finish = true;
                }
            }
            2 => {
                if way == "-faults" {
                    self.standin_demo_lock_cuff();
                }
                if let Some((true, done, _)) = seen {
                    if !self.standins.demo.asked {
                        self.standins.demo.asked = true;
                        self.demo_check(noted && off, "the run began with a note, the switch still off");
                    }
                    if done > 0 && base != Some(me) && !self.standins.demo.logged {
                        self.standins.demo.logged = true;
                        self.standin_demo_log_worn("during the run");
                    }
                    if way == "-cut" && done > 0 && base != Some(me) {
                        log::info!(
                            "demo standins: PASS (cut after {done} outfits, {} failures)",
                            self.standins.demo.failures
                        );
                        std::process::exit(0);
                    }
                } else if let Some((false, done, chosen)) = seen
                    && self.standins.demo.asked
                    && self.standin_demo_settled()
                {
                    self.standin_demo_log_worn("after the run");
                    log::info!("demo standins: the run ended with {done} of {chosen} outfits done");
                    let back = base == Some(me) && !noted && off;
                    self.demo_check(back, "Me is on again, the note gone and the switch off");
                    let red = Uuid::from_u128(DEMO_RED);
                    let kept = self.standin_piece_store().stored([red]).contains(&red);
                    let worn = self.world.outfit_attachment_items().contains(&red);
                    if way == "-faults" {
                        let cuff = Uuid::from_u128(crate::world::standins::dress::DEMO_CUFF);
                        let left = self.world.outfit_attachment_items().contains(&cuff);
                        self.demo_check(!kept && !worn && left, "the red hat is not kept and off us, the cuff stays on");
                    } else {
                        // (a run stopped early may not have reached it)
                        self.demo_check((kept || done < chosen) && !worn, "the red hat is kept and off us");
                    }
                    finish = true;
                }
            }
            _ => {}
        }
        if !finish && waited > 600.0 {
            log::info!("demo standins: not run (step {})", self.standins.demo.step);
            self.standins.demo.step = DONE;
        }
        if finish {
            self.standins.demo.step = DONE;
            let verdict = if self.standins.demo.failures == 0 { "PASS" } else { "FAIL" };
            log::info!("demo standins: {verdict} ({} failures)", self.standins.demo.failures);
        }
    }

    /// Ten seconds since the first call: what was sent has arrived.
    fn standin_demo_settled(&mut self) -> bool {
        self.standins
            .demo
            .over
            .get_or_insert_with(std::time::Instant::now)
            .elapsed()
            .as_secs()
            >= 10
    }

    fn standin_demo_log_worn(&self, when: &str) {
        for line in self.world.demo_worn_lines() {
            log::info!("demo standins: worn {when}: {line}");
        }
    }

    /// The cuff of `=keepnow-faults`, once on us, locks itself.
    fn standin_demo_lock_cuff(&mut self) {
        let cuff = Uuid::from_u128(crate::world::standins::dress::DEMO_CUFF);
        let Some(object) = self.world.demo_attachment_object(cuff) else {
            return;
        };
        if self.standins.demo.locked || self.world.rlva_attachment_item(object) != Some(cuff) {
            return;
        }
        self.standins.demo.locked = true;
        let said = aurora_net::ChatMessage {
            from_name: "Demo locked cuff".to_owned(),
            source_id: object,
            owner_id: self.world.agent_id,
            source_type: aurora_net::ChatSourceType::Object,
            chat_type: aurora_net::ChatType::OwnerSay,
            region: None,
            position: Vec3::ZERO,
            message: "@detach=n".to_owned(),
        };
        let taken = self.world.rlva.receive_with(&said, None);
        log::info!("demo standins: the cuff asked to be locked, taken: {taken}");
    }

    /// A looping motion that bends a finger, drops the jaw and moves a wrist
    /// out of its place: what Reset pose has to clear.
    fn standin_demo_grimace(&mut self) -> Uuid {
        use aurora_assets::anim::{JointMotion, PosKey, RotKey};
        let id = Uuid::from_u128(0x57a9d1);
        let joint = |name: &str, turn: f32, place: Option<Vec3>| JointMotion {
            joint_name: name.into(),
            priority: -1,
            rot_keys: vec![RotKey {
                time: 0.0,
                rotation: glam::Quat::from_rotation_y(turn),
            }],
            pos_keys: place.into_iter().map(|position| PosKey { time: 0.0, position }).collect(),
        };
        let Some((_, mut clip)) = crate::demo::link::animations().into_iter().next() else {
            return id;
        };
        clip.joints = vec![
            joint("mHandIndex1Left", 1.2, None),
            joint("mFaceJaw", 0.6, None),
            joint("mWristRight", 0.8, Some(Vec3::new(0.0, -0.4, 0.0))),
        ];
        let bound = crate::scene::anim::BoundAnim::bind(clip, &self.scene.avatar_lib.rig);
        self.scene.anims.insert(id, std::sync::Arc::new(bound));
        id
    }

    /// Where the drawn left hand and both feet are, seen from the stand-in's
    /// floor.
    fn standin_demo_places(&self, id: Uuid) -> Option<Vec<[f32; 3]>> {
        let from_floor = self.world.avatar_floors.get(&id)?.inverse() * *self.world.avatar_models.get(&id)?;
        let pose = self.world.avatar_poses.get(&id)?;
        ["mWristLeft", "mAnkleLeft", "mAnkleRight"]
            .into_iter()
            .map(|name| {
                let joint = pose.get(*self.world.avatar_lib.rig.names.get(name)?)?;
                Some(from_floor.transform_point3(joint.w_axis.truncate()).to_array())
            })
            .collect()
    }

    fn standin_demo_in_place(&mut self, id: Uuid, when: &str) {
        let now = self.standin_demo_places(id).unwrap_or_default();
        let noted = &self.standins.demo.places;
        let off = (now.len() == noted.len() && !noted.is_empty()).then(|| {
            noted
                .iter()
                .zip(&now)
                .fold(0.0f32, |worst, (a, b)| worst.max(Vec3::from(*a).distance(Vec3::from(*b))))
        });
        self.demo_check(
            off.is_some_and(|d| d < 0.03),
            &format!("the locked joints are in place {when} (off {off:?} m)"),
        );
    }

    /// `AURORA_DEMO_STANDINS=locks`: on stand-in 1 a hand and a foot are
    /// locked, the other hand and foot and the hips dragged, and the locks
    /// kept on disk, and stay in place as it walks, flies and is dressed.
    /// Stand-in 2 plays, is posed, reset and compared with one made as it is
    /// reset. `=locks-restore` in a second run compares the locked places with
    /// the first run's and drags the hips of what was kept.
    fn standin_demo_locks(&mut self, first: bool) {
        const HIPS: &str = "mPelvis";
        const LOCKED: [&str; 3] = ["mWristLeft", "mAnkleLeft", "mAnkleRight"];
        const WATCH: [&str; 4] = ["mWristLeft", "mAnkleLeft", "mAnkleRight", HIPS];
        if self.frame_count < 600 || !self.world.standins_loaded() {
            return;
        }
        let Some(start) = self.standins.demo.start else {
            self.standin_demo_clips();
            if first {
                for (number, ..) in self.world.standin_list() {
                    let _ = self.world.remove_standin(number);
                }
                if (0..3).filter(|_| self.world.new_standin(false).is_ok()).count() < 3 {
                    return;
                }
            }
            self.standins.demo.start = Some(self.frame_count);
            return;
        };
        let numbers: Vec<u32> = self.world.standin_list().iter().map(|s| s.0).collect();
        let ids: Vec<Uuid> = numbers.iter().filter_map(|&n| self.world.standin_id(n)).collect();
        if ids.len() < 3 {
            if self.frame_count == start + 1 {
                self.demo_check(false, "three stand-ins are here");
            }
            return;
        }
        let step = self.frame_count - start;
        let mut done = false;
        match (first, step) {
            (true, 90) => self.standin_open_poser(numbers[0]),
            (true, 180) => {
                let hips = -Vec3::Z * 0.1;
                let before = self.ik_editor.demo_standin_pose(&self.world, ids[0], &LOCKED[..2], &[], &WATCH);
                let after = self.ik_editor.demo_standin_pose(
                    &self.world,
                    ids[0],
                    &[],
                    &[("mWristRight", Vec3::new(0.05, 0.0, 0.1)), ("mAnkleRight", Vec3::Z * 0.08)],
                    &WATCH,
                );
                let locked = self
                    .ik_editor
                    .demo_standin_pose(&self.world, ids[0], &LOCKED[2..], &[(HIPS, hips)], &WATCH);
                let ok = before.zip(after).zip(locked).is_some_and(|((before, after), locked)| {
                    let stayed = (0..2).all(|i| before[i].distance(locked[i]) < 0.02);
                    let foot = after[2].distance(before[2]) > 0.02 && after[2].distance(locked[2]) < 0.02;
                    stayed && foot && locked[3].distance(after[3]) > 0.05
                });
                self.demo_check(ok, "hand, foot and hips dragged; the locked joints stay");
            }
            (true, 240) => {
                let held = self.world.standin_held(&ids[0]);
                let locked = held.map_or(0, |h| h.joints.iter().filter(|j| j.locked).count());
                self.demo_check(locked == 3, &format!("kept with {locked} locked joints"));
                self.standins.demo.places = self.standin_demo_places(ids[0]).unwrap_or_default();
            }
            (true, 250) => {
                let adopted = self.adopt_standin(numbers[0]).is_ok();
                self.demo_check(adopted, "the locked one adopted");
                self.standin_demo_to_clear_ground();
                let ahead = self.world.agent.position + self.world.agent.forward() * 3.0;
                self.standins.goto = Some((ahead, false));
            }
            (true, 400) => {
                let walked = self
                    .standin_position(numbers[0])
                    .map_or(0.0, |p| p.distance(self.standins.demo.from));
                self.demo_check(walked > 1.5, &format!("walked {walked:.1} m with its locks"));
                self.standin_demo_in_place(ids[0], "after the walk");
                self.world.agent.flying = true;
                self.world.agent.shift(Vec3::Z * 3.0);
                self.standins.demo.from = self.standin_position(numbers[0]).unwrap_or_default();
                let ahead = self.world.agent.position + self.world.agent.forward() * 3.0;
                self.standins.goto = Some((ahead, false));
            }
            (true, 480) => self.standins.goto = None,
            // stopped: a held pose waits while it is on the move
            (true, 600) => {
                // level distance: the lift is not flight
                let from = self.standins.demo.from.truncate();
                let flown = self.standin_position(numbers[0]).map_or(0.0, |p| p.truncate().distance(from));
                let up = self.world.agent.flying;
                self.demo_check(up && flown > 1.5, &format!("flew {flown:.1} m with its locks"));
                self.standin_demo_in_place(ids[0], "in flight");
                self.world.agent.flying = false;
            }
            (true, 700) => {
                self.standin_demo_in_place(ids[0], "after landing");
                // back within sight: how far it flew depends on the frame
                // rate, and the second run looks at it from where we stand
                self.standin_demo_to_clear_ground();
                self.standin_menu_do(numbers[0], MenuAction::Dress);
            }
            (true, 750) => {
                self.standin_demo_in_place(ids[0], "dressed again");
                self.release_standin();
                self.standin_save();
                // where they are, for the second run
                let places = self.standin_demo_places(ids[0]).unwrap_or_default();
                let text = serde_json::to_string(&places).unwrap_or_default();
                let written = self
                    .standins
                    .store
                    .as_ref()
                    .is_some_and(|p| std::fs::write(p.with_extension("places"), text).is_ok());
                self.demo_check(written && places.len() == 3, "the places of the locks noted");
                self.standin_open_poser(numbers[1]);
            }
            (true, 760) => {
                // stand-in 2 plays something over fingers, face and a place
                let adopted = self.adopt_standin(numbers[1]).is_ok();
                let clip = self.standin_demo_grimace();
                // its rights are not known: warned first, played on the second
                self.play_preview_animation(clip, true, true);
                let held_back = self.world.standin_acting(&ids[1]).is_none();
                self.demo_check(adopted && held_back, "stand-in 2 is warned before it plays");
            }
            (true, 770) => {
                let clip = self.standin_demo_grimace();
                self.play_preview_animation(clip, true, true);
                let plays = self.world.standin_acting(&ids[1]).is_some();
                self.demo_check(plays, "stand-in 2 plays on the second press");
            }
            (true, 830) => {
                let posed = self.ik_editor.demo_standin_pose(
                    &self.world,
                    ids[1],
                    &[],
                    &[("mWristRight", Vec3::new(0.05, 0.0, 0.2)), (HIPS, -Vec3::Z * 0.2)],
                    &[],
                );
                self.demo_check(posed.is_some(), "stand-in 2 posed");
            }
            (true, 890) => {
                // made in the same frame, so both ease into the stand together
                self.standin_menu_do(numbers[1], MenuAction::ResetPose);
                let idle = self.world.standin_acting(&ids[1]).is_none();
                self.demo_check(idle, "nothing plays after the reset");
                self.world.release_standin();
                let made = self.world.new_standin(false).is_ok();
                self.demo_check(made, "a fresh stand-in beside the reset");
            }
            (true, 1020) => {
                // the head and eyes turn by where each one stands: the eyes are
                // left out, and the rest stays within hundredths, where a pose
                // left on is off by tenths
                let rig = &self.world.avatar_lib.rig;
                let poses = &self.world.avatar_poses;
                // the largest difference of any matrix term, and its joint
                let worst = ids
                    .get(3)
                    .and_then(|fresh| poses.get(&ids[1]).zip(poses.get(fresh)))
                    .and_then(|(a, b)| {
                        a.iter()
                            .zip(b)
                            .zip(rig.canonical_names.iter().zip(&rig.default_world_inv))
                            .filter(|(_, (name, _))| !name.contains("Eye"))
                            .map(|((a, b), (name, inverse))| {
                                let terms = a.to_cols_array().into_iter().zip(b.to_cols_array());
                                let off = terms.fold(0.0f32, |worst, (a, b)| worst.max((a - b).abs()));
                                (off, name, *a * inverse.inverse(), *b * inverse.inverse())
                            })
                            .max_by(|a, b| a.0.total_cmp(&b.0))
                    });
                let off = worst.as_ref().map(|w| w.0);
                // as the joint itself has it: how far turned, how far away
                let which = worst.map(|(_, name, a, b)| {
                    let (_, turn_a, at_a) = a.to_scale_rotation_translation();
                    let (_, turn_b, at_b) = b.to_scale_rotation_translation();
                    let (turn, place) = (turn_a.angle_between(turn_b), at_a.distance(at_b));
                    let kind = if place > turn { "a place" } else { "a turn" };
                    format!("{name}, {kind}: turned {:.1} deg, {place:.3} m away", turn.to_degrees())
                });
                let clean = self.world.standin_held(&ids[1]).is_none() && self.world.standin_sources(&ids[1]).is_empty();
                self.demo_check(
                    clean && off.is_some_and(|d| d < 0.05),
                    &format!("reset: as a new one stands (off {off:?} at {which:?})"),
                );
                done = true;
            }
            (false, 90) => {
                let noted = self
                    .standins
                    .store
                    .as_ref()
                    .and_then(|p| std::fs::read_to_string(p.with_extension("places")).ok());
                self.standins.demo.places = noted.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
                self.standin_demo_in_place(ids[0], "after a restart");
                self.standin_open_poser(numbers[0]);
            }
            (false, 180) => {
                let before = self.ik_editor.demo_standin_pose(&self.world, ids[0], &[], &[], &WATCH);
                let after = self
                    .ik_editor
                    .demo_standin_pose(&self.world, ids[0], &[], &[(HIPS, -Vec3::Z * 0.05)], &WATCH);
                let ok = before.zip(after).is_some_and(|(before, after)| {
                    (0..3).all(|i| before[i].distance(after[i]) < 0.02) && after[3].distance(before[3]) > 0.02
                });
                self.demo_check(ok, "after a restart the locked joints still hold");
                done = true;
            }
            _ => {}
        }
        if done {
            let failures = self.standins.demo.failures;
            let verdict = if failures == 0 { "PASS" } else { "FAIL" };
            log::info!("demo standins: {verdict} ({failures} failures)");
        }
    }

    /// `AURORA_DEMO_STANDINS=walk`: five are made, one is adopted, walked,
    /// seen to leave us where we are and to send nothing, then released.
    /// `=stress`: eight, adopted and released in turn for 1200 frames, then
    /// removed. Each check is logged; the last line says PASS or FAIL.
    fn standin_demo(&mut self) {
        if !self.demo {
            return;
        }
        let Some(mode) = Self::demo_mode() else {
            return;
        };
        if mode == "offset" || mode == "offset-restore" {
            self.standin_demo_offset(mode == "offset");
            return;
        }
        if mode == "locks" || mode == "locks-restore" {
            self.standin_demo_locks(mode == "locks");
            return;
        }
        if mode == "save" || mode == "restore" {
            self.standin_demo_store(mode == "save");
            return;
        }
        if mode == "dress" || mode == "dress-restore" {
            self.standin_demo_dress(mode == "dress");
            return;
        }
        if mode == "wardrobe" || mode == "wardrobe-restore" {
            self.standin_demo_wardrobe(mode == "wardrobe");
            return;
        }
        if let Some(way) = mode.strip_prefix("keepnow") {
            self.standin_demo_keep_now(way);
            return;
        }
        let frame = self.frame_count;
        let stress = mode == "stress";
        let Some(start) = self.standins.demo.start else {
            if frame < 600 {
                return;
            }
            self.standin_demo_clips();
            let ours = self.world.own_agent().position;
            let objects = self.world.objects.iter().count();
            // (tried again next frame while we are not dressed and arrived)
            if self.world.new_standin(false).is_ok() {
                let count = if stress { DEMO_STRESS } else { 5 };
                let made = 1 + (1..count).filter(|_| self.world.new_standin(false).is_ok()).count();
                self.standins.demo = Demo {
                    start: Some(frame),
                    ours,
                    objects,
                    ..Demo::default()
                };
                self.demo_check(made == count, &format!("{made} of {count} stand-ins made"));
            }
            return;
        };
        let step = frame - start;
        if stress {
            self.standin_demo_stress(step);
            return;
        }
        match step {
            30 => {
                let ok = self.adopt_standin(1).is_ok();
                self.demo_check(ok && self.net.held(), "adopted, network held");
                self.standins.demo.from = self.standin_position(1).unwrap_or_default();
                // westward, over the open plaza: the fountain beside it is
                // solid and would stop it
                self.world.agent.yaw = std::f32::consts::PI;
            }
            31 => {
                self.standin_menu_do(1, MenuAction::HoldPose);
                let held = self.standin_demo_holds(1);
                self.demo_check(held.0, "pose held");
            }
            100 => {
                let held = self.standin_demo_holds(1);
                self.demo_check(held == (true, false), "a held pose waits while it walks");
            }
            210 => {
                let held = self.standin_demo_holds(1);
                self.demo_check(held == (true, true), "shown again once it stops");
            }
            220 => self.standin_menu_do(1, MenuAction::ClearPose),
            225 => {
                let held = self.standin_demo_holds(1);
                self.demo_check(held == (false, false), "pose cleared");
            }
            190 => {
                let moved = self.standin_position(1).map_or(0.0, |p| p.distance(self.standins.demo.from));
                self.demo_check(moved > 2.0, &format!("the stand-in walked {moved:.1} m"));
                let stayed = self.world.own_agent().position.distance(self.standins.demo.ours);
                self.demo_check(stayed < 0.1, &format!("our avatar moved {stayed:.2} m"));
                let keys = self.net.current_controls().control_flags & !aurora_net::control::FLY;
                self.demo_check(keys == 0, "no movement key sent");
                let before = self.net.current_controls().camera_center;
                self.demo_check(
                    before.distance(self.camera.position) > 0.5,
                    "the camera sent is not the camera used",
                );
                self.net.send(aurora_net::NetCommand::CancelRegionRestart);
                self.demo_check(
                    self.net.take_dropped().iter().any(|n| n == "CancelRegionRestart"),
                    "an action is refused",
                );
                let at = self.world.agent.position;
                // (by its own height: a body is not the nominal one)
                let half = self.world.standin_half(1);
                let off = self.standin_floor(at, half, 0.5).map_or(f32::MAX, |f| (at.z - half - f).abs());
                self.demo_check(off < 0.1, &format!("it stands on what is under it ({off:.2} m off)"));
                // a view of its own, to find again
                self.camera.orbit_yaw = 1.0;
            }
            230 => self.standins.demo.eye = self.camera.position,
            240 => {
                self.release_standin();
                self.demo_check(!self.net.held() && self.world.adopted_standin().is_none(), "released");
            }
            270 => {
                let named = self.world.rename_standin(2, "Rose").is_ok();
                self.demo_check(named && self.world.find_standin("rose") == Some(2), "renamed, found by name");
                let turn = std::mem::replace(&mut self.settings.turn_to_selected, false);
                let before = self
                    .world
                    .standin_id(2)
                    .and_then(|id| self.world.objects.index_of_uuid(&id))
                    .and_then(|i| self.world.objects.get(i))
                    .map(|o| o.rotation * Vec3::X);
                let ok = self.adopt_standin(2).is_ok();
                let kept = before.is_some_and(|b| ok && b.distance(self.world.agent.forward()) < 0.01);
                self.demo_check(kept, "not turned when the option is off");
                self.settings.turn_to_selected = turn;
                self.release_standin();
                let hidden = self.hide_standin(3, true).is_ok() && self.standin_position(3).is_none();
                self.demo_check(hidden, "hidden");
                let shown = self.adopt_standin(3).is_ok() && self.standin_position(3).is_some();
                self.demo_check(shown, "a hidden one adopted and shown");
                self.release_standin();
                self.demo_check(self.standin_position(3).is_none(), "hidden again once left");
                let revealed = self.hide_standin(3, false).is_ok() && self.standin_position(3).is_some();
                self.demo_check(revealed, "revealed");
                let deleted = self.delete_standin(4).is_ok() && self.world.find_standin("4").is_none();
                self.demo_check(deleted, "deleted");
                let _ = self.hide_standin(5, true);
                self.standin_command(StandInCommand::List { all: false });
            }
            285 => {
                let at = self
                    .world
                    .standin_id(2)
                    .and_then(|id| self.standins.screen.iter().find(|s| s.0 == id))
                    .map(|s| s.1);
                self.demo_check(at.is_some(), "Rose is on screen");
                // made once the frame is done: a click needs the graphics,
                // which the frame holds here
                self.standins.click = at;
            }
            295 => {
                let menu = self.standins.menu.map(|m| m.0);
                self.demo_check(menu == Some(2), &format!("a right click opens its menu ({menu:?})"));
            }
            297 => {
                self.standins.menu = None;
                self.standin_menu_do(2, MenuAction::Duplicate);
                let copy = self.world.find_standin("Rose-2");
                self.demo_check(copy.is_some(), "duplicated");
                if let Some(copy) = copy {
                    let named = self.standin_rename(copy, "Lily") && self.world.find_standin("lily") == Some(copy);
                    self.demo_check(named, "renamed");
                    self.standin_menu_do(copy, MenuAction::Follow(true));
                    self.demo_check(self.world.standin_follows(copy), "follows");
                    self.standin_menu_do(copy, MenuAction::Delete);
                    self.demo_check(self.world.find_standin("Lily").is_none(), "deleted from the menu");
                }
                // left open for a screenshot
                self.standin_menu_do(2, MenuAction::Rename);
            }
            300 => {
                let asked = self.standins.rename.take().is_some_and(|r| r.0 == 2 && r.1 == "Rose");
                self.demo_check(asked, "Rename asks for the name");
                let turn = std::mem::replace(&mut self.settings.turn_to_selected, false);
                let ok = self.adopt_standin(1).is_ok();
                self.settings.turn_to_selected = turn;
                self.demo_check(ok, "adopted again");
            }
            360 => {
                let off = self.camera.position.distance(self.standins.demo.eye);
                self.demo_check(off < 0.5, &format!("its camera view is found again ({off:.2} m off)"));
                // seen from the side, flying forward
                self.camera.orbit_yaw = std::f32::consts::FRAC_PI_2;
                self.world.agent.flying = true;
                self.world.agent.shift(Vec3::Z * 3.0);
            }
            580 => {
                self.release_standin();
                let failures = self.standins.demo.failures;
                let verdict = if failures == 0 { "PASS" } else { "FAIL" };
                log::info!("demo standins: {verdict} ({failures} failures)");
            }
            _ => {}
        }
    }

    /// Whether a stand-in holds a pose, and whether the last frame drew it.
    fn standin_demo_holds(&self, number: u32) -> (bool, bool) {
        self.world.standin_id(number).map_or((false, false), |id| {
            (self.world.standin_held(&id).is_some(), self.scene.poser.contains_key(&id))
        })
    }

    fn standin_demo_stress(&mut self, step: u64) {
        let count = DEMO_STRESS as u64;
        if (30..1230).contains(&step) && step.is_multiple_of(8) {
            let number = 1 + (step / 8 % count) as u32;
            if step.is_multiple_of(40) {
                self.release_standin();
            } else {
                let ok = self.adopt_standin(number).is_ok();
                if !ok {
                    self.demo_check(false, &format!("adopting {number}"));
                }
            }
        } else if step == 1240 {
            self.release_standin();
            let stayed = self.world.own_agent().position.distance(self.standins.demo.ours);
            self.demo_check(stayed < 0.1, &format!("our avatar moved {stayed:.2} m"));
            for number in 1..=count as u32 {
                let ok = self.world.remove_standin(number).is_ok();
                if !ok {
                    self.demo_check(false, &format!("removing {number}"));
                }
            }
        } else if step == 1260 {
            let left = self.world.objects.iter().count();
            let before = self.standins.demo.objects;
            self.demo_check(left <= before + 2, &format!("objects: {before} before, {left} after"));
            self.demo_check(!self.net.held(), "network released");
            let failures = self.standins.demo.failures;
            let verdict = if failures == 0 { "PASS" } else { "FAIL" };
            log::info!("demo standins: {verdict} ({failures} failures)");
        }
    }
}

/// The way the keys walk it, a unit vector along the ground (zero when no
/// key walks it): forward and back along its heading, strafing across.
fn walk_heading(input: &MoveInput, yaw: f32) -> Vec3 {
    let forward = Vec3::new(yaw.cos(), yaw.sin(), 0.0);
    let left = Vec3::new(-yaw.sin(), yaw.cos(), 0.0);
    let ahead = f32::from(i8::from(input.forward) - i8::from(input.back));
    let aside = f32::from(i8::from(input.strafe_left) - i8::from(input.strafe_right));
    (forward * ahead + left * aside).normalize_or_zero()
}

/// The three lines felt ahead of a body standing at `position` (its feet at
/// `feet`), walking along `heading`: one from its middle and one from each
/// side, each (origin, unit direction, length), rising at `FEEL_ANGLE` for
/// the `height` of the body.
fn feel_rays(position: Vec3, feet: f32, heading: Vec3, height: f32) -> [(Vec3, Vec3, f32); 3] {
    let angle = FEEL_ANGLE.to_radians();
    let dir = (heading * angle.cos()).with_z(angle.sin());
    let across = Vec3::new(-heading.y, heading.x, 0.0) * FEEL_SIDE;
    let from = position.with_z(feet);
    [(from, dir, height), (from + across, dir, height), (from - across, dir, height)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_about_a_picked_outfit_names_it_as_what_goes_on() {
        let picked = dress_intro("Me", Some("Demo apple-red evening"), true);
        let expected = aurora_i18n::tr!("standin-dress-keeps-picked", outfit = "Me", picked = "Demo apple-red evening").to_string();
        assert!(picked == expected && picked.contains("Demo apple-red evening"), "{picked}");
        assert_eq!(
            dress_intro("Me", None, true),
            aurora_i18n::tr!("standin-dress-keeps", outfit = "Me").to_string()
        );
        // over the list either can follow, so it promises neither alone
        assert_eq!(
            dress_intro("Me", None, false),
            aurora_i18n::tr!("standin-dress-keeps-pick", outfit = "Me").to_string()
        );
    }

    #[test]
    fn a_picked_outfits_question_does_not_say_we_do_not_wear_the_piece() {
        let picked = me_missing_words("Me", "Demo head", true);
        let expected = aurora_i18n::tr!("standin-dress-me-not-kept", outfit = "Me", names = "Demo head").to_string();
        assert!(picked == expected && picked.contains("Demo head"), "{picked}");
        let worn = me_missing_words("Me", "Demo head", false);
        let expected = aurora_i18n::tr!("standin-dress-me-missing", outfit = "Me", names = "Demo head").to_string();
        assert!(worn == expected && worn != picked, "{worn}");
    }

    #[test]
    fn the_keys_give_the_way_it_walks() {
        let w = MoveInput {
            forward: true,
            ..Default::default()
        };
        // facing +y (yaw 90 degrees): forward is +y
        let ahead = walk_heading(&w, std::f32::consts::FRAC_PI_2);
        assert!((ahead - Vec3::Y).length() < 1e-5);
        let back = MoveInput {
            back: true,
            ..Default::default()
        };
        assert!((walk_heading(&back, 0.0) + Vec3::X).length() < 1e-5);
        let both = MoveInput {
            forward: true,
            back: true,
            ..Default::default()
        };
        assert_eq!(walk_heading(&both, 0.0), Vec3::ZERO);
        let left = MoveInput {
            strafe_left: true,
            ..Default::default()
        };
        assert!((walk_heading(&left, 0.0) - Vec3::Y).length() < 1e-5);
        assert_eq!(walk_heading(&MoveInput::default(), 0.0), Vec3::ZERO);
    }

    #[test]
    fn the_lines_felt_rise_steeply_over_the_whole_body_and_reach_about_a_capsule() {
        let rays = feel_rays(Vec3::new(10.0, 20.0, 31.0), 30.0, Vec3::X, 1.9);
        for (origin, dir, length) in rays {
            assert!((dir.length() - 1.0).abs() < 1e-5, "a unit direction");
            assert!(dir.x > 0.0 && dir.z > 0.9, "forward and steeply up");
            assert_eq!(origin.z, 30.0, "from the feet");
            assert_eq!(length, 1.9);
            // where it ends: about its height up, and about a capsule ahead
            let end = origin + dir * length;
            assert!((end.z - 30.0 - 1.84).abs() < 0.02);
            assert!((end.x - origin.x - 0.49).abs() < 0.02);
        }
        assert!(
            (rays[1].0.y - 20.3).abs() < 1e-5 && (rays[2].0.y - 19.7).abs() < 1e-5,
            "one to each side"
        );
    }

    #[test]
    fn of_several_local_plays_chosen_at_once_the_last_stays() {
        let play = |n, local| InvAction::Animation {
            asset: Uuid::from_u128(n),
            local,
            start: true,
        };
        let mut actions = vec![play(1, true), play(2, false), play(3, true)];
        keep_last_local_play(&mut actions);
        let left: Vec<u128> = actions
            .iter()
            .filter_map(|a| match a {
                InvAction::Animation { asset, .. } => Some(asset.as_u128()),
                _ => None,
            })
            .collect();
        assert_eq!(left, [2, 3]);
    }
}
