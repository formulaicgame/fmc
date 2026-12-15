use glam::IVec3;

use crate::prelude::*;

use crate::BlockId;

/// Change individual blocks.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct BlockUpdates {
    /// The position of the chunk that is to be changed.
    pub chunk_position: IVec3,
    /// A list of blocks to update
    pub blocks: Vec<(usize, BlockId, Option<u16>)>,
}
