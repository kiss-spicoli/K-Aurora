//! The pose a stand-in holds, kept with it on disk. Aurora's own.
//!
//! Every joint is kept, so that the joints the user never posed stay as they
//! were. Positions and scales are measured from the shaped skeleton, so that a
//! held pose follows a change of shape or of worn meshes.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HeldPose {
    pub joints: Vec<HeldJoint>,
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
}
