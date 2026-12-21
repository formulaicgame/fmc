use std::collections::{HashSet, VecDeque};

use bevy::{
    asset::RenderAssetUsages,
    mesh::Indices,
    prelude::*,
    render::render_resource::PrimitiveTopology,
    tasks::{AsyncComputeTaskPool, Task, futures_lite::future},
};
use fmc_protocol::messages;
use smallvec::SmallVec;

use crate::{
    blocks::{BlockFace, BlockState, Blocks, QuadPrimitive},
    game_state::GameState,
    rendering::materials::BlockMaterial,
    world::{
        BlockPosition, Chunk, ChunkFace, ChunkPosition, ExpandedChunk, NewChunkEvent, Origin,
        WorldMap,
    },
};

use super::RenderSet;

const TRIANGLES: [u32; 6] = [0, 1, 2, 2, 1, 3];

pub(super) struct ChunkMeshPlugin;

impl Plugin for ChunkMeshPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MeshQueue>();
        app.add_systems(
            Update,
            mesh_chunks
                .in_set(RenderSet::Mesh)
                .run_if(in_state(GameState::Playing)),
        );
        app.add_systems(OnEnter(GameState::Launcher), cleanup);
    }
}

fn cleanup(mut queue: ResMut<MeshQueue>) {
    *queue = MeshQueue::default();
}

#[derive(Resource, Default)]
struct MeshQueue {
    // The chunks that are within a chunk distance of the player
    near: HashSet<ChunkPosition>,
    // Chunks waiting to get meshed
    waiting: VecDeque<ChunkPosition>,
    is_waiting: HashSet<ChunkPosition>,
    // Chunks currently being meshed
    in_progress: Vec<MeshTask>,
}

struct MeshTask {
    position: ChunkPosition,
    task: Task<Vec<(Handle<BlockMaterial>, Mesh)>>,
}

impl MeshQueue {
    fn push(&mut self, position: ChunkPosition, origin: &Origin) {
        let is_near = (position - origin.0)
            .abs()
            .cmple(IVec3::splat(Chunk::SIZE as i32))
            .all();

        if is_near {
            self.near.insert(position);
        } else if self.is_waiting.insert(position) {
            self.waiting.push_back(position);
        }
    }

    fn pop(&mut self) -> Option<ChunkPosition> {
        let position = self.waiting.pop_front()?;
        self.is_waiting.remove(&position);
        Some(position)
    }
}

fn mesh_chunks(
    mut commands: Commands,
    origin: Res<Origin>,
    world_map: Res<WorldMap>,
    blocks: Res<Blocks>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut queue: ResMut<MeshQueue>,
    mut new_chunks: MessageReader<NewChunkEvent>,
    mut block_updates: MessageReader<messages::BlockUpdates>,
) {
    let queue = &mut *queue;

    for new_chunk in new_chunks.read() {
        queue.push(new_chunk.position, &origin);
        for face in [
            ChunkFace::Top,
            ChunkFace::Bottom,
            ChunkFace::Right,
            ChunkFace::Left,
            ChunkFace::Front,
            ChunkFace::Back,
        ] {
            queue.push(new_chunk.position.offset(face), &origin);
        }
    }

    for block_update in block_updates.read() {
        let chunk_position = ChunkPosition::from(block_update.chunk_position);
        queue.push(chunk_position, &origin);

        for (index, _, _) in block_update.blocks.iter() {
            const LAST: i32 = Chunk::SIZE as i32 - 1;
            let block_position = BlockPosition::from(*index);

            for (is_edge, face) in [
                (block_position.y == LAST, ChunkFace::Top),
                (block_position.y == 0, ChunkFace::Bottom),
                (block_position.x == LAST, ChunkFace::Right),
                (block_position.x == 0, ChunkFace::Left),
                (block_position.z == LAST, ChunkFace::Front),
                (block_position.z == 0, ChunkFace::Back),
            ] {
                if is_edge {
                    queue.push(chunk_position.offset(face), &origin);
                }
            }
        }
    }

    // Mesh near chunks (3x3x3) on the main thread so the player doesn't experience any stutter.
    for position in queue.near.drain() {
        let Some(chunk_entity) = world_map
            .get_chunk(&position)
            .and_then(|chunk| chunk.entity())
        else {
            continue;
        };

        queue
            .in_progress
            .retain(|mesh_task| mesh_task.position != position);

        let expanded_chunk = ExpandedChunk::new(&world_map, position);
        let chunk_meshes = future::block_on(build_mesh(blocks.clone(), expanded_chunk));

        commands
            .entity(chunk_entity)
            // Remove old meshes
            .despawn_related::<Children>()
            .with_children(|parent| {
                for (material_handle, mesh) in chunk_meshes.into_iter() {
                    parent.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(material_handle)));
                }
            });
    }

    // Drain the launched meshing tasks
    queue.in_progress.retain_mut(|mesh_task| {
        let Some(chunk_meshes) = future::block_on(future::poll_once(&mut mesh_task.task)) else {
            return true;
        };

        let Some(chunk_entity) = world_map
            .get_chunk(&mesh_task.position)
            .and_then(|chunk| chunk.entity())
        else {
            return false;
        };

        commands
            .entity(chunk_entity)
            .despawn_related::<Children>()
            .with_children(|parent| {
                for (material_handle, mesh) in chunk_meshes.into_iter() {
                    parent.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(material_handle)));
                }
            });

        false
    });

    let thread_pool = AsyncComputeTaskPool::get();

    // TODO: Own mesh infrastructure? Bevy patch?
    //
    // Bevy's allocate_and_free_meshes is extremely slow when there's more than one mesh attribute.
    // See: https://github.com/bevyengine/bevy/issues/17000
    // To avoid this, we limit the number of meshes that can be added per update so it at least fits
    // within 144hz.
    while queue.in_progress.len() < 10
        && let Some(position) = queue.pop()
    {
        if world_map
            .get_chunk(&position)
            .is_none_or(|chunk| chunk.entity().is_none())
        {
            continue;
        }

        let expanded_chunk = ExpandedChunk::new(&world_map, position);
        let mesh_task = MeshTask {
            position,
            task: thread_pool.spawn(build_mesh(blocks.clone(), expanded_chunk)),
        };

        match queue
            .in_progress
            .iter_mut()
            .find(|other| other.position == position)
        {
            Some(replaced) => *replaced = mesh_task,
            None => queue.in_progress.push(mesh_task),
        }
    }
}

/// Used to build a block mesh
#[derive(Default)]
struct MeshBuilder {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<u32>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub packed_bits: Vec<u32>,
    //pub texture_indices: Vec<i32>,
    pub face_count: u32,
}

impl MeshBuilder {
    fn to_mesh(self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.vertices);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_attribute(BlockMaterial::ATTRIBUTE_PACKED_BITS, self.packed_bits);

        mesh.insert_indices(Indices::U32(self.triangles));
        return mesh;
    }

    fn add_face(&mut self, position: [f32; 3], quad: &QuadPrimitive, block_state: BlockState) {
        let mut normals = quad.normals.clone();
        block_state.rotation().rotate_normal(&mut normals[0]);
        block_state.rotation().rotate_normal(&mut normals[1]);

        for (i, mut vertex) in quad.vertices.into_iter().enumerate() {
            // TODO: Upside down
            block_state.rotation().rotate_vertex(&mut vertex);

            vertex[0] += position[0];
            vertex[1] += position[1];
            vertex[2] += position[2];
            self.vertices.push(vertex);
            self.normals.push(normals[i / 2]);
            self.uvs.push(quad.uvs[i]);
            // Pack bits, from right to left:
            // 19 bits, texture index
            // 3 bits, uv, 1 bit for if it should be diagonal, 2 for coordinate index
            self.packed_bits.push(
                quad.texture_array_id
                    // uv
                    | (i as u32) << 19
                    // diagonal texture marker
                    | (quad.rotate_texture as u32) << 21,
            )
        }
        self.triangles
            .extend(TRIANGLES.iter().map(|x| x + 4 * self.face_count));
        self.face_count += 1;
    }
}

async fn build_mesh(blocks: Blocks, chunk: ExpandedChunk) -> Vec<(Handle<BlockMaterial>, Mesh)> {
    let mut mesh_builders: SmallVec<[(Handle<BlockMaterial>, MeshBuilder); 4]> = SmallVec::new();

    for x in 1..Chunk::SIZE + 1 {
        for z in 1..Chunk::SIZE + 1 {
            for y in 1..Chunk::SIZE + 1 {
                let block_id = chunk.get_block(x, y, z).unwrap();

                let block_config = blocks.get_config(block_id);

                // Block models are spawned separately by the server
                if block_config.is_block_model() {
                    continue;
                }

                let block_state = chunk.get_block_state(x, y, z).unwrap_or_default();

                let builder_index = mesh_builders
                    .iter()
                    .position(|(material, _)| *material == block_config.material_handle)
                    .unwrap_or_else(|| {
                        mesh_builders
                            .push((block_config.material_handle.clone(), MeshBuilder::default()));
                        mesh_builders.len() - 1
                    });
                let builder = &mut mesh_builders[builder_index].1;

                for quad in &block_config.quads {
                    if let Some(cull_face) = quad.cull_face {
                        let cull_face = cull_face.rotate(block_state.rotation());

                        let (x, y, z) = match cull_face {
                            BlockFace::Back => (x, y, z - 1),
                            BlockFace::Front => (x, y, z + 1),
                            BlockFace::Bottom => (x, y - 1, z),
                            BlockFace::Top => (x, y + 1, z),
                            BlockFace::Left => (x - 1, y, z),
                            BlockFace::Right => (x + 1, y, z),
                        };
                        let adjacent_block_id = match chunk.get_block(x, y, z) {
                            Some(b) => b,
                            None => continue,
                        };

                        let adjacent_block_config = blocks.get_config(adjacent_block_id);

                        if adjacent_block_config.culls(block_config) {
                            continue;
                        }
                    }

                    builder.add_face(
                        [x as f32 - 1.0, y as f32 - 1.0, z as f32 - 1.0],
                        quad,
                        block_state,
                    );
                }
            }
        }
    }

    let meshes = mesh_builders
        .into_iter()
        .filter_map(|(material, mesh_builder)| {
            if mesh_builder.face_count == 0 {
                None
            } else {
                Some((material, mesh_builder.to_mesh()))
            }
        })
        .collect();

    return meshes;
}
