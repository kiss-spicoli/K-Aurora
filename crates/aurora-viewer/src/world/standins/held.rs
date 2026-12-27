//! The pose a stand-in holds, kept with it on disk. Aurora's own.
//!
//! Every joint is kept, so that the joints the user never posed stay as they
//! were. Positions and scales are measured from the shaped skeleton, so that a
//! held pose follows a change of shape or of worn meshes.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HeldPose {
    pub joints: Vec<HeldJoint>,
    /// The rights of what the stand-in showed when the pose was taken: they
    /// stay with it, whatever is changed by hand.
    #[serde(default)]
    pub rights: Rights,
}

/// Whether a held pose may leave its stand-in: saved, or exported.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum Rights {
    /// Not known, so not: an animation we hold no item of, or a pose kept
    /// before rights were.
    #[default]
    Unknown,
    /// All it came from may be copied, changed and passed on.
    Free,
    /// It came from this animation of ours, which may not be.
    Refused(String),
}

impl Rights {
    /// What holds of a pose that came from both.
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Refused(name), _) | (_, Self::Refused(name)) => Self::Refused(name),
            (Self::Free, Self::Free) => Self::Free,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldJoint {
    /// The joint's canonical name.
    pub name: String,
    /// Local rotation.
    pub rotation: [f32; 4],
    /// Added to the skeleton's local position.
    pub offset: [f32; 3],
    /// Times the skeleton's scale.
    pub scale: [f32; 3],
    /// Set on a joint the user posed or loaded: what the stand-in showed
    /// before, which an export does not write. None: the joint is as it was
    /// captured, and an export writes nothing of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<HeldFrom>,
    /// Locked in-world (the poser's pin): the joint holds its place while the
    /// rest of the body is posed. Kept as a flag: the place is where the
    /// pose puts the joint, wherever the stand-in then stands.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

/// A posed joint as the stand-in showed it when it was captured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldFrom {
    pub rotation: [f32; 4],
    pub offset: [f32; 3],
    pub scale: [f32; 3],
    /// The rotation the joint's change counts from (`Pose::origin`).
    pub origin: [f32; 4],
    /// `Pose::hold_rotation`.
    pub hold: bool,
}
