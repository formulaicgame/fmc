use glam::{DVec3, Quat, Vec3, Vec4};

use crate::prelude::*;

#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub enum Model {
    /// Spawn a new model.
    Spawn {
        /// Id used to reference it when updating. If the same id is sent twice, the old model will
        /// be replaced.
        model_id: u32,
        /// Inherit position/rotation from another model. If the parent transform changes, this
        /// model will change in the same way.
        parent_id: Option<u32>,
        /// The bone the of the parent the model should be attached to.
        parent_bone: Option<usize>,
        /// Position of the model
        position: DVec3,
        /// Rotation of the model
        rotation: Quat,
        /// Scale of the model
        scale: Vec3,
        /// Id of asset that should be used to render the model
        asset: u32,
    },
    /// Delete an existing model.
    Delete {
        /// Id of the model
        model_id: u32,
    },
}

/// Spawn a custom model that is not part of the assets
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone, Default)]
pub struct CustomModel {
    /// Id used to reference it when updating. If the same id is sent twice, the old model will be
    /// replaced.
    pub model_id: u32,
    /// Inherit position/rotation from another model. If the parent transform changes, this model
    /// will change in the same way.
    pub parent_id: Option<u32>,
    /// The bone the of the parent the model should be attached to.
    pub parent_bone: Option<usize>,
    /// Position of the model
    pub position: DVec3,
    /// Rotation of the model
    pub rotation: Quat,
    /// Scale of the model
    pub scale: Vec3,
    /// Mesh Indices
    pub mesh_indices: Vec<u32>,
    /// Mesh vertices
    pub mesh_vertices: Vec<[f32; 3]>,
    /// Mesh normals
    pub mesh_normals: Vec<[f32; 3]>,
    /// Texture uvs
    pub mesh_uvs: Option<Vec<[f32; 2]>>,
    /// Color texture of the mesh
    pub material_color_texture: Option<String>,
    /// Texture used for parallax mapping
    pub material_parallax_texture: Option<String>,
    /// Alpha blend mode, 0 = Opaque, 1 = mask, 2 = blend
    pub material_alpha_mode: u8,
    /// Alpha channel cutoff if the blend mode is Mask
    pub material_alpha_cutoff: f32,
    /// Render mesh from both sides
    pub material_double_sided: bool,
}

/// Update the asset used by a model.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ModelUpdateAsset {
    /// Id of the model
    pub model_id: u32,
    /// Asset id
    pub asset: u32,
}

/// Update the transform of a model.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ModelTransform {
    /// Id of the model
    pub model_id: u32,
    /// Position update
    pub position: DVec3,
    /// Rotation update
    pub rotation: Quat,
    /// Scale update
    pub scale: Vec3,
}

/// Play an animation of a model
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub enum ModelAnimation {
    Start {
        /// Id of the model
        model_id: u32,
        /// Index of the animation
        animation_index: u32,
        /// Restart the animation if it's already playing
        restart: bool,
        /// Makes the animation loop
        repeat: bool,
        /// Replace an old animation with this one,
        /// (animation_index, transition_time)
        transition: Option<(u32, f32)>,
    },
    Stop {
        /// Id of the model
        model_id: u32,
        /// Index of the animation
        animation_index: u32,
    },
}

impl ModelAnimation {
    pub fn model_id(&self) -> u32 {
        match self {
            Self::Start { model_id, .. } | Self::Stop { model_id, .. } => *model_id,
        }
    }

    pub fn index(&self) -> u32 {
        match self {
            Self::Start {
                animation_index, ..
            }
            | Self::Stop {
                animation_index, ..
            } => *animation_index,
        }
    }
}

/// Update the state of one of a model's bones
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ModelBone {
    /// Id of the model
    pub model_id: u32,
    /// Index of the bone
    pub bone: usize,
    /// If true the bone is visible, if false it is hidden
    pub visible: bool,
    /// Local transform of the bone, None leaves it unchanged
    pub transform: Option<(Vec3, Quat, Vec3)>,
}

/// Change the base color of a model's material
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ModelColor {
    /// Id of the model
    pub model_id: u32,
    /// Color that should be applied
    pub color: Vec4,
}
