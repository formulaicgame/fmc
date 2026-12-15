mod network_message;

/// Everything that happens on connection and disconnection
mod connection;
/// Chunk management
mod chunk;
/// Individual changes to blocks
mod blocks;
/// Things like players, the sun/skybox, arrows. Everything that is not a block.
mod models;
/// Changes to the player.
mod player;
/// User interface
mod interfaces;
mod audio;
mod particles;
pub mod plugins;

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
    Time,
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
    Plugin,
    PluginData,
    ModelBone,
    // XXX: Always keep this at the bottom, occupies highest discriminant spot, so that when you
    // deserialize a MessageType, you can know that only values below 'MessageType::MAX as u8' are
    // valid.
    MAX,
}
