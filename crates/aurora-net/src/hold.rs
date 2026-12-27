//! The hold on what leaves this viewer while the user drives a local
//! stand-in (aurora-viewer's `world/standins.rs`). Aurora's own.
//!
//! One gate for every command, deny by default: what is not named in
//! [`allowed_while_held`] is dropped and reported, so that an action nobody
//! redirected does nothing instead of acting on the logged-in avatar. The
//! avatar's controls are frozen with no movement key held.

use std::collections::BTreeSet;

use parking_lot::Mutex;

use crate::types::{AgentControls, NetCommand, control};

/// Commands that read, or upkeep what is already there: they neither move nor
/// dress the avatar, and nobody else sees them.
pub fn allowed_while_held(cmd: &NetCommand) -> bool {
    use NetCommand as C;
    matches!(
        cmd,
        C::Login { .. }
            | C::Logout
            | C::ArrivalGivenUp
            // a teleport moves our own idle avatar; the stand-in is let go on
            // arrival
            | C::TeleportTo { .. }
            | C::TeleportHome
            | C::TeleportLandmark(_)
            | C::TeleportToRegion { .. }
            | C::TeleportCancel
            // resends the frozen controls
            | C::ForceAgentUpdate
            | C::RequestObjects { .. }
            | C::RequestNames { .. }
            // reads another resident's profile, for its picture too
            | C::RequestProfile(_)
            | C::RequestDisplayNames { .. }
            | C::RequestMuteList { .. }
            | C::RequestGroups
            | C::RequestBalance
            | C::FetchInventoryTree { .. }
            | C::FetchInventory { .. }
            | C::InventoryItemsKnown { .. }
            | C::FetchItems { .. }
            | C::FetchAttachmentItems { .. }
            | C::FetchInventoryOrphans { .. }
            | C::FetchInventoryThumbnail { .. }
            // the baked look of what is already worn
            | C::AvatarTexturesRequest { .. }
            | C::QueryCachedBakes { .. }
            | C::RequestServerAppearance { .. }
            | C::ClearObjectCache
            | C::MapBlockRequest { .. }
            | C::MapNameRequest { .. }
            | C::MapItemRequest { .. }
            | C::ParcelInfoRequest { .. }
            | C::RegionHandleRequest { .. }
    )
}

/// Web requests the viewer makes itself, past the command channel, that act
/// for the avatar: refused while held. Others are reads or act for the user;
/// `web_guard.rs` lists them all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebUse {
    /// A snapshot posted to the web profile.
    ProfileUpload,
    /// The region told that a media face shows another page.
    MediaNavigate,
    /// Mouse, wheel or keys into a media face.
    MediaInput,
    /// A photo emailed in the avatar's name, with its position.
    Postcard,
}

/// The controls sent while held: standing still, looking where it looked.
/// Flight is kept, or a flying avatar would fall.
pub fn idle(mut c: AgentControls) -> AgentControls {
    c.control_flags &= control::FLY;
    c.state = 0;
    c.alt_or_ctrl = false;
    c
}

/// The command's variant name, for the report (never its contents).
fn name(cmd: &NetCommand) -> String {
    format!("{cmd:?}").chars().take_while(char::is_ascii_alphanumeric).collect()
}

#[derive(Default)]
struct State {
    held: bool,
    /// Names dropped since the hold began, and those not reported yet.
    dropped: BTreeSet<String>,
    unreported: Vec<String>,
}

impl State {
    fn note(&mut self, name: String) {
        if self.dropped.insert(name.clone()) {
            log::info!("stand-in adopted: {name} not sent");
            self.unreported.push(name);
        }
    }
}

#[derive(Default)]
pub struct Gate(Mutex<State>);

impl Gate {
    pub fn held(&self) -> bool {
        self.0.lock().held
    }

    /// Hold (true if it was not held already).
    pub fn hold(&self) -> bool {
        let mut s = self.0.lock();
        if s.held {
            return false;
        }
        *s = State {
            held: true,
            ..State::default()
        };
        true
    }

    pub fn release(&self) {
        *self.0.lock() = State::default();
    }

    /// Whether `cmd` may leave; a refusal is noted.
    pub fn pass(&self, cmd: &NetCommand) -> bool {
        let mut s = self.0.lock();
        if !s.held || allowed_while_held(cmd) {
            return true;
        }
        s.note(name(cmd));
        false
    }

    /// `pass` for a web request.
    pub fn pass_web(&self, what: WebUse) -> bool {
        let mut s = self.0.lock();
        if !s.held {
            return true;
        }
        s.note(format!("{what:?}"));
        false
    }

    /// The kinds of command dropped for the first time since the last call.
    pub fn take_dropped(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unreported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_gate_passes_everything() {
        let gate = Gate::default();
        assert!(gate.pass(&NetCommand::CancelRegionRestart));
        assert!(gate.take_dropped().is_empty());
    }

    #[test]
    fn held_gate_drops_actions_once_reported_and_passes_reads() {
        let gate = Gate::default();
        assert!(gate.hold());
        assert!(!gate.hold(), "held already");
        assert!(!gate.pass(&NetCommand::CancelRegionRestart));
        assert!(!gate.pass(&NetCommand::CancelRegionRestart));
        assert!(gate.pass(&NetCommand::RequestGroups));
        assert_eq!(gate.take_dropped(), vec!["CancelRegionRestart".to_owned()]);
        assert!(gate.take_dropped().is_empty());
        gate.release();
        assert!(gate.pass(&NetCommand::CancelRegionRestart));
    }

    /// Listed in web_guard.rs under session.rs: the request is made by this
    /// command alone.
    #[test]
    fn a_held_gate_drops_the_maturity_preference() {
        let gate = Gate::default();
        gate.hold();
        assert!(!gate.pass(&NetCommand::SetMaturityPreference(21)));
        assert_eq!(gate.take_dropped(), ["SetMaturityPreference"]);
        gate.release();
        assert!(gate.pass(&NetCommand::SetMaturityPreference(21)));
    }

    #[test]
    fn a_teleport_passes_a_held_gate() {
        let gate = Gate::default();
        gate.hold();
        assert!(gate.pass(&NetCommand::TeleportHome));
        assert!(gate.pass(&NetCommand::TeleportCancel));
        assert!(gate.take_dropped().is_empty());
    }

    #[test]
    fn held_gate_refuses_each_web_use_and_reports_it_once() {
        let gate = Gate::default();
        let uses = [WebUse::ProfileUpload, WebUse::MediaNavigate, WebUse::MediaInput, WebUse::Postcard];
        assert!(uses.iter().all(|&u| gate.pass_web(u)));
        gate.hold();
        assert!(uses.iter().all(|&u| !gate.pass_web(u) && !gate.pass_web(u)));
        assert_eq!(gate.take_dropped(), ["ProfileUpload", "MediaNavigate", "MediaInput", "Postcard"]);
        gate.release();
        assert!(uses.iter().all(|&u| gate.pass_web(u)));
    }

    #[test]
    fn idle_controls_hold_no_key_but_keep_flight() {
        let moving = AgentControls {
            control_flags: control::AT_POS | control::FLY | control::YAW_POS,
            state: 4,
            alt_or_ctrl: true,
            ..AgentControls::default()
        };
        let still = idle(moving);
        assert_eq!(still.control_flags, control::FLY);
        assert_eq!((still.state, still.alt_or_ctrl), (0, false));
        assert_eq!(still.camera_center, moving.camera_center);
    }
}
