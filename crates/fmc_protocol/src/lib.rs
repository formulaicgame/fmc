mod network_message;

pub mod messages;
pub mod plugins;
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
    ModelUpdateTransform,
    ModelColor,
    SpawnCustomModel,
    LeftClick,
    RightClick,
    RenderDistance,
    PlayerPosition,
    PlayerRotation,
    GuiSetting,
    EnableClientAudio,
    Sound,
    ParticleEffect,
    Particle,
    DeleteParticle,
    ParticleEmitter,
    DeleteParticleEmitter,
    Plugin,
    PluginData,
    // XXX: Always keep this at the bottom, occupies highest discriminant spot, so that when you
    // deserialize a MessageType, you can know that only values below 'MessageType::MAX as u8' are
    // valid.
    MAX,
}
