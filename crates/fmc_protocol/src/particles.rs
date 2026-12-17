use crate::prelude::*;
use glam::{DVec3, Quat, Vec3, Vec4};

#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ParticleEffect {
    /// Asset id of the particle effect to spawn
    pub asset_id: u32,
    /// World position the effect is spawned at
    pub position: DVec3,
    /// Rotation applied to the effect's local-space positions and velocities
    pub rotation: Quat,
    /// Scale applied to the spawned particles' final size
    pub scale: Vec3,
    /// Paths to the textures each particle picks from, relative to "textures/"
    pub textures: Vec<String>,
    /// Tint
    pub color: Vec4,
}

// TODO: Remove this and replace it with the corresponding features for a model. Added because I
// really need a way to display a billboarded sprite, but the amount of work needed for models to
// support it is tremendous.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct Particle {
    /// Unique id of the particle
    pub id: u32,
    /// Model it should be a child of
    pub parent_model_id: Option<u32>,
    /// Position in world space/relative to the parent
    pub position: DVec3,
    /// Dimensions of the particle
    pub scale: Vec3,
    /// Path to the texture, relative to "textures/"
    pub texture: String,
    /// Tint
    pub color: Vec4,
    /// Duration the textures frames are spread over
    pub animation_duration: Option<f32>,
    /// Only billboard around the y axis
    pub vertical_billboard: bool,
    /// Don't adjust the color brightness based on light level
    pub unlit: bool,
}

#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct DeleteParticle {
    /// Unique id of the particle
    pub id: u32,
}

/// Spawn a particle emitter that repeatedly spawns a particle effect.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ParticleEmitter {
    /// Id used to reference the emitter. If the same id is sent twice, the old emitter will be
    /// replaced.
    pub id: u32,
    /// World position the effect is spawned at
    pub position: DVec3,
    /// Rotation applied to the effect's local-space positions and velocities
    pub rotation: Quat,
    /// Asset id of the particle effect to spawn
    pub effect: u32,
    /// Paths to the textures each particle picks from, relative to "textures/"
    pub textures: Vec<String>,
    /// Tint
    pub color: Vec4,
    /// Minimum and maximum time in seconds between each time the effect is spawned
    pub interval: [f32; 2],
}

/// Delete an existing particle emitter.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct DeleteParticleEmitter {
    /// Id of the particle emitter
    pub id: u32,
}

#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ParticleWind {
    pub velocity: Vec3,
}
