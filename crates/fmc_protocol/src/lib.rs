mod network_message;

mod audio;
/// Individual changes to blocks
mod blocks;
/// Chunk management
mod chunk;
/// Everything that happens on connection and disconnection
mod connection;
/// User interface
mod interfaces;
mod materials;
/// Things like players, the sun/skybox, arrows. Everything that is not a block.
mod models;
mod particles;
/// Changes to the player.
mod player;
pub mod plugins;
mod shader;

pub mod messages;
pub use network_message::{ClientBound, ServerBound};

mod prelude {
    #[cfg(feature = "bevy")]
    pub use bevy_ecs::{message::Message, resource::Resource};

    pub use fmc_protocol_derive::{ClientBound, ServerBound};
    pub use serde::{Deserialize, Serialize};
}

/// Storage type of blocks.
type BlockId = u16;

#[derive(Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MessageType {
    ClientIdentification,
    ClientReady,
    AssetRequest,
    AssetResponse,
    Disconnect,
    ServerConfig,
    ShaderData,
    Chunk,
    BlockUpdates,
    NewModel,
    DeleteModel,
    ModelPlayAnimation,
    ModelUpdateAsset,
    ModelTransform,
    ModelColor,
    SpawnCustomModel,
    LeftClick,
    RightClick,
    RenderDistance,
    PlayerPosition,
    PlayerRotation,
    GuiSetting,
    Sound,
    ParticleEffect,
    Particle,
    DeleteParticle,
    ParticleEmitter,
    DeleteParticleEmitter,
    ParticleWind,
    Plugin,
    PluginData,
    ModelBone,
    BlockMaterialUpdate,
    // XXX: Always keep this at the bottom, occupies highest discriminant spot, so that when you
    // deserialize a MessageType, you can know that only values below 'MessageType::MAX as u8' are
    // valid.
    MAX,
}
