use std::ops::{Index, IndexMut};

use bevy::{platform::collections::HashMap, prelude::*};

use crate::blocks::{BlockId, BlockState};

use super::{BlockPosition, ChunkPosition, WorldMap};

#[derive(Component)]
pub struct ChunkMarker;

#[derive(Clone)]
pub struct Chunk {
    // The chunk only has an entity if it is rendered. Most chunks are "air" so do not need to take
    // up resources.
    entity: Option<Entity>,
    // NOTE: Notice that the coordinates align with the rendering world, the z axis extends
    // out of the screen. 0,0,0 is the bottom left FAR corner. Not bottom left NEAR.
    // A Chunk::SIZE^3 array containing all the blocks in the chunk.
    // Indexed by x * Chunk::SIZE^2 + z * CHUNK_SIZE + y
    blocks: Vec<BlockId>,
    // Optional block state
    block_state: HashMap<usize, BlockState>,
}

impl Chunk {
    pub const SIZE: usize = 16;

    /// Build a normal chunk
    pub fn new(
        entity: Option<Entity>,
        blocks: Vec<BlockId>,
        block_state: HashMap<usize, BlockState>,
    ) -> Self {
        return Self {
            entity,
            blocks,
            block_state,
        };
    }

    pub fn convert_uniform_to_full(&mut self, entity: Entity) {
        if !self.is_uniform() {
            // Guards against hanging the chunk entity too
            panic!("Tried to convert a non uniform chunk");
        }
        let block = self.blocks[0];
        self.blocks = vec![block; Chunk::SIZE.pow(3)];
        self.entity = Some(entity);
    }

    pub fn entity(&self) -> Option<Entity> {
        self.entity
    }

    pub fn is_uniform(&self) -> bool {
        return self.blocks.len() == 1;
    }

    pub fn set_block_state(&mut self, block_index: usize, state: BlockState) {
        self.block_state.insert(block_index, state);
    }

    pub fn remove_block_state(&mut self, block_index: &usize) {
        self.block_state.remove(block_index);
    }

    pub fn get_block_state(&self, x: usize, y: usize, z: usize) -> Option<BlockState> {
        let index = x << 8 | z << 4 | y;
        return self.block_state.get(&index).copied();
    }

    pub fn iter_blocks(&self) -> std::iter::Enumerate<std::slice::Iter<'_, BlockId>> {
        self.blocks.iter().enumerate()
    }
}

/// Larger chunk containing both the chunk and the immediate blocks around it.
pub struct ExpandedChunk {
    blocks: Vec<Option<BlockId>>,
    block_state: HashMap<usize, BlockState>,
}

impl ExpandedChunk {
    const SIZE: usize = Chunk::SIZE + 2;

    // TODO: Copying the adjacent chunks wholesale instead of extracting the shell is about 3x
    // faster but performs 30% worse in the mesher. I don't know which is worse.
    pub fn new(world_map: &WorldMap, position: ChunkPosition) -> Self {
        const LAST: usize = Chunk::SIZE - 1;
        const END: usize = Chunk::SIZE + 1;

        let center = world_map.get_chunk(&position).unwrap();
        let mut blocks = vec![None; Self::SIZE.pow(3)];

        for x in 0..Chunk::SIZE {
            for z in 0..Chunk::SIZE {
                for y in 0..Chunk::SIZE {
                    blocks[Self::index([x + 1, y + 1, z + 1])] = Some(center[[x, y, z]]);
                }
            }
        }

        for face in [
            ChunkFace::Top,
            ChunkFace::Bottom,
            ChunkFace::Right,
            ChunkFace::Left,
            ChunkFace::Front,
            ChunkFace::Back,
        ] {
            let Some(chunk) = world_map.get_chunk(&position.offset(face)) else {
                continue;
            };

            for a in 0..Chunk::SIZE {
                for b in 0..Chunk::SIZE {
                    let (to, from) = match face {
                        ChunkFace::Top => ([a + 1, END, b + 1], [a, 0, b]),
                        ChunkFace::Bottom => ([a + 1, 0, b + 1], [a, LAST, b]),
                        ChunkFace::Right => ([END, a + 1, b + 1], [0, a, b]),
                        ChunkFace::Left => ([0, a + 1, b + 1], [LAST, a, b]),
                        ChunkFace::Front => ([a + 1, b + 1, END], [a, b, 0]),
                        ChunkFace::Back => ([a + 1, b + 1, 0], [a, b, LAST]),
                        ChunkFace::None => unreachable!(),
                    };
                    blocks[Self::index(to)] = Some(chunk[from]);
                }
            }
        }

        Self {
            blocks,
            block_state: center.block_state.clone(),
        }
    }

    fn index([x, y, z]: [usize; 3]) -> usize {
        (x * Self::SIZE + z) * Self::SIZE + y
    }

    pub fn get_block(&self, x: usize, y: usize, z: usize) -> Option<BlockId> {
        self.blocks[Self::index([x, y, z])]
    }

    pub fn get_block_state(&self, x: usize, y: usize, z: usize) -> Option<BlockState> {
        let index = (x - 1) << 8 | (z - 1) << 4 | (y - 1);
        self.block_state.get(&index).copied()
    }
}

impl Index<usize> for Chunk {
    type Output = BlockId;

    fn index(&self, idx: usize) -> &Self::Output {
        if self.is_uniform() {
            return &self.blocks[0];
        } else {
            return &self.blocks[idx];
        }
    }
}

impl IndexMut<usize> for Chunk {
    fn index_mut(&mut self, idx: usize) -> &mut Self::Output {
        if self.is_uniform() {
            return &mut self.blocks[0];
        } else {
            return &mut self.blocks[idx];
        }
    }
}

impl Index<[usize; 3]> for Chunk {
    type Output = BlockId;

    fn index(&self, idx: [usize; 3]) -> &Self::Output {
        if self.is_uniform() {
            return &self.blocks[0];
        } else {
            return &self.blocks[idx[0] * Chunk::SIZE.pow(2) + idx[2] * Chunk::SIZE + idx[1]];
        }
    }
}

impl IndexMut<[usize; 3]> for Chunk {
    fn index_mut(&mut self, idx: [usize; 3]) -> &mut Self::Output {
        if self.is_uniform() {
            return &mut self.blocks[0];
        } else {
            return &mut self.blocks[idx[0] * Chunk::SIZE.pow(2) + idx[2] * Chunk::SIZE + idx[1]];
        }
    }
}

impl Index<BlockPosition> for Chunk {
    type Output = BlockId;

    fn index(&self, idx: BlockPosition) -> &Self::Output {
        if self.is_uniform() {
            return &self.blocks[0];
        } else {
            return &self.blocks[idx.as_chunk_index()];
        }
    }
}

impl IndexMut<BlockPosition> for Chunk {
    fn index_mut(&mut self, idx: BlockPosition) -> &mut Self::Output {
        if self.is_uniform() {
            return &mut self.blocks[0];
        } else {
            return &mut self.blocks[idx.as_chunk_index()];
        }
    }
}

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy)]
pub enum ChunkFace {
    // Forward is +z direction
    Top,
    Bottom,
    Right,
    Left,
    Front,
    Back,
    None,
}

impl ChunkFace {
    pub fn opposite(&self) -> Self {
        match self {
            &ChunkFace::Front => ChunkFace::Back,
            &ChunkFace::Back => ChunkFace::Front,
            &ChunkFace::Right => ChunkFace::Left,
            &ChunkFace::Left => ChunkFace::Right,
            &ChunkFace::Top => ChunkFace::Bottom,
            &ChunkFace::Bottom => ChunkFace::Top,
            &ChunkFace::None => panic!("Can't get opposite of ChunkFace::None"),
        }
    }
}
