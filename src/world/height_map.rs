use bevy::prelude::*;
use fmc_protocol::messages;

use crate::{blocks::Blocks, game_state::GameState, settings::Settings};

use super::{
    BlockPosition, Chunk, ChunkFace, ChunkPosition, NewChunkEvent, Origin, WorldMap, chunk_manager,
};

pub struct HeightMapPlugin;
impl Plugin for HeightMapPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HeightMap>().add_systems(
            Update,
            update_height_map
                .after(chunk_manager::handle_block_updates)
                .run_if(in_state(GameState::Playing)),
        );
    }
}

#[derive(Resource)]
pub struct HeightMap {
    heights: Vec<i32>,
    origin: IVec3,
    max_height: i32,
    dirty: [[bool; HeightMap::COLUMNS as usize]; HeightMap::COLUMNS as usize],
}

impl Default for HeightMap {
    fn default() -> Self {
        Self {
            heights: vec![i32::MIN; (Self::SIZE * Self::SIZE) as usize],
            origin: IVec3::ZERO,
            max_height: 0,
            dirty: [[false; Self::COLUMNS as usize]; Self::COLUMNS as usize],
        }
    }
}

impl HeightMap {
    const COLUMNS: i32 = 5;
    const SIZE: i32 = Self::COLUMNS * Chunk::SIZE as i32;

    fn block_index(x: i32, z: i32) -> usize {
        (x.rem_euclid(Self::SIZE) * Self::SIZE + z.rem_euclid(Self::SIZE)) as usize
    }

    fn column_index(&self, chunk_position: ChunkPosition) -> Option<IVec2> {
        let local =
            (chunk_position.xz() - self.origin.xz()) / Chunk::SIZE as i32 + Self::COLUMNS / 2;
        let inside =
            local.cmpge(IVec2::ZERO).all() && local.cmplt(IVec2::splat(Self::COLUMNS)).all();
        inside.then_some(local)
    }

    fn shift(&mut self, new_origin: IVec3, render_distance: u32) {
        self.max_height = render_distance as i32 * Chunk::SIZE as i32;

        let delta = (new_origin - self.origin).xz() / Chunk::SIZE as i32;
        self.origin = new_origin;

        for x in 0..Self::COLUMNS {
            for z in 0..Self::COLUMNS {
                let local = IVec2::new(x, z);
                let previous = local + delta;
                let was_inside = previous.cmpge(IVec2::ZERO).all()
                    && previous.cmplt(IVec2::splat(Self::COLUMNS)).all();
                if !was_inside {
                    self.set_dirty(local);
                }
            }
        }
    }

    fn set_dirty(&mut self, local: IVec2) {
        self.dirty[local.x as usize][local.y as usize] = true;
    }

    fn update(&mut self, world_map: &WorldMap, blocks: &Blocks) {
        for x in 0..Self::COLUMNS as usize {
            for z in 0..Self::COLUMNS as usize {
                if self.dirty[x][z] {
                    self.dirty[x][z] = false;
                    self.build_column(IVec2::new(x as i32, z as i32), world_map, blocks);
                }
            }
        }
    }

    pub fn get(&self, x: i32, z: i32) -> Option<i32> {
        self.column_index(ChunkPosition::new(x, 0, z))
            .map(|_| self.heights[Self::block_index(x, z)])
    }

    pub fn is_exposed(&self, position: BlockPosition) -> Option<bool> {
        self.get(position.x, position.z)
            .map(|height| position.y > height)
    }

    fn build_column(&mut self, local: IVec2, world_map: &WorldMap, blocks: &Blocks) {
        let column = self.origin.xz() + (local - Self::COLUMNS / 2) * Chunk::SIZE as i32;

        for x in column.x..column.x + Chunk::SIZE as i32 {
            for z in column.y..column.y + Chunk::SIZE as i32 {
                self.heights[Self::block_index(x, z)] = i32::MIN;
            }
        }

        let mut remaining_positions = Chunk::SIZE.pow(2);
        let mut chunk_position =
            ChunkPosition::new(column.x, self.origin.y + self.max_height, column.y);

        let is_blocking = |block_id| {
            let block = blocks.get_config(block_id);
            block.is_solid() || block.density() > 0.0
        };

        while remaining_positions > 0 && chunk_position.y >= self.origin.y - self.max_height {
            if let Some(chunk) = world_map.get_chunk(&chunk_position)
                && !(chunk.is_uniform() && !is_blocking(chunk[0]))
            {
                for x in 0..Chunk::SIZE {
                    for z in 0..Chunk::SIZE {
                        let height = &mut self.heights
                            [Self::block_index(column.x + x as i32, column.y + z as i32)];
                        if *height != i32::MIN {
                            continue;
                        }

                        if let Some(y) = (0..Chunk::SIZE)
                            .rev()
                            .find(|&y| is_blocking(chunk[[x, y, z]]))
                        {
                            *height = chunk_position.y + y as i32;
                            remaining_positions -= 1;
                        }
                    }
                }
            }

            chunk_position = chunk_position.offset(ChunkFace::Bottom);
        }
    }
}

fn update_height_map(
    origin: Res<Origin>,
    settings: Res<Settings>,
    world_map: Res<WorldMap>,
    blocks: Res<Blocks>,
    mut height_map: ResMut<HeightMap>,
    mut new_chunks: MessageReader<NewChunkEvent>,
    mut block_updates: MessageReader<messages::BlockUpdates>,
) {
    height_map.shift(origin.as_ivec3(), settings.render_distance);

    let changed = new_chunks.read().map(|new_chunk| new_chunk.position).chain(
        block_updates
            .read()
            .map(|block_update| ChunkPosition::from(block_update.chunk_position)),
    );

    for chunk_position in changed {
        if let Some(local) = height_map.column_index(chunk_position) {
            height_map.set_dirty(local);
        }
    }

    height_map.update(&world_map, &blocks);
}
