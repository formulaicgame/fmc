use crate::prelude::*;
use glam::Vec4;

/// Change a property of a block material.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub enum BlockMaterialUpdate {
    /// Set the base_color of a material
    BaseColor { material: String, color: Vec4 },
    /// Set the overlay_color of a material
    OverlayColor { material: String, color: Vec4 },
}

impl BlockMaterialUpdate {
    /// Name of the material that is updated
    pub fn name(&self) -> &str {
        match self {
            Self::BaseColor { material, .. } | Self::OverlayColor { material, .. } => material,
        }
    }
}
