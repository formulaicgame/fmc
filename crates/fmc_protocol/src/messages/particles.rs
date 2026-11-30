use crate::prelude::*;
use glam::{DVec3, Quat, Vec4};

#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ParticleEffect {
    /// Asset id of the particle effect to spawn
    pub id: u32,
    /// World position the effect is spawned at
    pub position: DVec3,
    /// Rotation applied to the effect's local-space positions and velocities
    pub rotation: Quat,
    /// Path to the texture, relative to "textures/"
    pub texture: String,
    /// Tint
    pub color: Vec4,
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
    /// Path to the texture, relative to "textures/"
    pub texture: String,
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
