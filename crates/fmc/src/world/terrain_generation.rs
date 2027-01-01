use std::ops::Index;

use crate::blocks::BlockId;

use super::chunk::{Chunk, ChunkPosition};

/// Trait to make a terrain generator that can be passed to the [WorldMap](super::WorldMap)
pub trait TerrainGenerator: Send + Sync {
    fn generate_chunk(&self, position: ChunkPosition) -> Chunk;
}

/// The surface height of a chunk, access with `surface[x * CHUNK::SIZE + z]` it will yield the
/// height and the block id of the surface block.
pub struct Surface {
    // (y_index, surface block) of each block column if there is one
    surface_blocks: Vec<Option<(usize, BlockId)>>,
}

impl Surface {
    // TODO: The topmost block in each block column will never be used as we don't know what's
    // above it, might be ignoreable.
    pub fn new(chunk: &Chunk, surface_blocks: &[BlockId], air: BlockId) -> Self {
        let mut surface = vec![None; Chunk::SIZE.pow(2)];
        for (column_index, block_column) in chunk.blocks.chunks(Chunk::SIZE).enumerate() {
            let mut air_encountered = false;
            for (y_index, block_id) in block_column.into_iter().enumerate().rev() {
                if air_encountered && surface_blocks.contains(block_id) {
                    surface[column_index] = Some((y_index, *block_id));
                    break;
                }

                if *block_id == air {
                    air_encountered = true;
                } else {
                    air_encountered = false;
                }
            }
        }

        Self {
            surface_blocks: surface,
        }
    }
}

impl Index<usize> for Surface {
    type Output = Option<(usize, BlockId)>;
    fn index(&self, index: usize) -> &Self::Output {
        &self.surface_blocks[index]
    }
}

impl Index<[usize; 2]> for Surface {
    type Output = Option<(usize, BlockId)>;
    fn index(&self, index: [usize; 2]) -> &Self::Output {
        &self.surface_blocks[index[0] << 4 | index[1]]
    }
}
