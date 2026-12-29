// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   newview/llpreviewanim.cpp, newview/llpreviewanim.h
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! The animations the inventory's previews play (LLPreviewAnim,
//! indra/newview/llpreviewanim.cpp, originally LGPL 2.1): each preview plays
//! and stops its own, side by side with the others.

use uuid::Uuid;

/// An animation a preview's Play buttons started, until its preview closes
/// or it plays to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewPlay {
    pub asset: Uuid,
    /// Played on this viewer only, not for everyone.
    pub local: bool,
    /// The stand-in it plays on, rather than our avatar.
    pub standin: Option<Uuid>,
    /// Seen among our avatar's motions (mDidStart).
    started: bool,
    /// Started, and no longer among them: the Play buttons are back, and
    /// closing the preview still asks for the stop (LLPreviewAnim::onClose).
    pub over: bool,
}

impl PreviewPlay {
    pub fn new(asset: Uuid, local: bool) -> Self {
        Self {
            asset,
            local,
            standin: None,
            started: false,
            over: false,
        }
    }
}

/// Whether the Play buttons see `play`. With `local_only` (a stand-in has
/// the controls) one for everyone is neither shown nor taken: its stop cannot
/// be sent, and it comes back once the stand-in is released.
fn counts(play: &PreviewPlay, asset: Uuid, local_only: bool) -> bool {
    play.asset == asset && (play.local || !local_only)
}

/// The play of `asset`, unless it is over.
pub fn playing(plays: &[PreviewPlay], asset: Uuid, local_only: bool) -> Option<PreviewPlay> {
    plays.iter().find(|play| counts(play, asset, local_only) && !play.over).copied()
}

/// The plays a stop of all ends, taken from the list. With `held` nothing of
/// ours reaches the region, so one for everyone stays.
pub fn take_stopped(plays: &mut Vec<PreviewPlay>, held: bool) -> Vec<PreviewPlay> {
    let reaches_all = |p: &PreviewPlay| !p.local && p.standin.is_none();
    let (kept, stopped) = std::mem::take(plays).into_iter().partition(|p| held && reaches_all(p));
    *plays = kept;
    stopped
}

/// Take the play of `asset` out, leaving the others.
pub fn take(plays: &mut Vec<PreviewPlay>, asset: Uuid, local_only: bool) -> Option<PreviewPlay> {
    let at = plays.iter().position(|play| counts(play, asset, local_only))?;
    Some(plays.remove(at))
}

/// LLPreviewAnim::draw: note the plays that started, then stopped. One the
/// simulator lists again (a teleport's first list lacked it) plays again.
pub fn follow(plays: &mut [PreviewPlay], active: impl Fn(&PreviewPlay) -> bool) {
    for play in plays {
        let active = active(play);
        play.started |= active;
        play.over = play.started && !active;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_a_stand_in_adopted_a_play_for_everyone_keeps_its_stop_button() {
        let [here, all] = [Uuid::from_u128(10), Uuid::from_u128(11)];
        let both = vec![PreviewPlay::new(here, true), PreviewPlay::new(all, false)];
        let mut plays = both.clone();
        let stopped = take_stopped(&mut plays, true);
        assert_eq!(stopped.iter().map(|p| p.asset).collect::<Vec<_>>(), [here]);
        // ours go on as they were, so the next poll leaves it playing
        follow(&mut plays, |p| p.asset == all);
        follow(&mut plays, |p| p.asset == all);
        assert!(playing(&plays, all, false).is_some());
        let mut plays = both;
        assert_eq!(take_stopped(&mut plays, false).len(), 2);
        assert!(plays.is_empty());
    }

    #[test]
    fn previews_play_side_by_side_and_one_stops_alone() {
        let [first, second] = [Uuid::from_u128(10), Uuid::from_u128(11)];
        let mut plays = vec![PreviewPlay::new(first, true), PreviewPlay::new(second, false)];
        assert_eq!(take(&mut plays, Uuid::from_u128(12), false), None);
        assert_eq!(take(&mut plays, first, false).map(|play| play.asset), Some(first));
        assert!(playing(&plays, first, false).is_none());
        assert!(playing(&plays, second, false).is_some());
    }

    #[test]
    fn a_stopped_play_gives_its_buttons_back_and_is_still_known_at_close() {
        let asset = Uuid::from_u128(10);
        let mut plays = vec![PreviewPlay::new(asset, false)];
        follow(&mut plays, |_| false);
        assert!(playing(&plays, asset, false).is_some(), "asked, not started yet");
        follow(&mut plays, |_| true);
        assert!(playing(&plays, asset, false).is_some());
        follow(&mut plays, |_| false);
        assert!(playing(&plays, asset, false).is_none());
        // a list without it, then one with it again
        follow(&mut plays, |_| true);
        assert!(playing(&plays, asset, false).is_some());
        follow(&mut plays, |_| false);
        assert!(take(&mut plays, asset, false).is_some(), "the close stops it");
    }

    #[test]
    fn a_stand_in_leaves_a_play_for_everyone_as_it_is() {
        let asset = Uuid::from_u128(10);
        let mut plays = vec![PreviewPlay::new(asset, false)];
        assert!(playing(&plays, asset, true).is_none(), "Play locally stays free");
        assert!(take(&mut plays, asset, true).is_none());
        plays.push(PreviewPlay::new(asset, true));
        assert!(playing(&plays, asset, true).is_some_and(|play| play.local));
        assert!(take(&mut plays, asset, true).is_some_and(|play| play.local));
        assert!(
            playing(&plays, asset, false).is_some_and(|play| !play.local),
            "back after the release"
        );
    }
}
