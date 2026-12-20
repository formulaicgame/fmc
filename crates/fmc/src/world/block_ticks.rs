use std::{
    any::TypeId, cmp::Ordering, collections::BinaryHeap, marker::PhantomData, time::Duration,
};

use indexmap::IndexSet;

use crate::{
    bevy::{
        ecs::{
            message::Messages,
            query::QueryBuilder,
            system::{ParamBuilder, QueryParamBuilder, SystemParamBuilder},
            world::FilteredEntityMut,
        },
        platform::collections::HashMap,
    },
    blocks::{BlockId, BlockPosition},
    prelude::*,
    random::Rng,
    world::{
        ChangedBlockEvent, ChunkUnloadEvent, WorldMap,
        chunk::{Chunk, ChunkPosition},
    },
};

pub(super) struct BlockTicksPlugin;
impl Plugin for BlockTicksPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BlockTicks>();
    }

    fn finish(&self, app: &mut App) {
        let TickAccess(access) = app
            .world_mut()
            .remove_resource::<TickAccess>()
            .unwrap_or_default();

        let router = (
            ParamBuilder::resource::<Time>(),
            ParamBuilder::resource::<WorldMap>(),
            ParamBuilder::resource_mut::<BlockTicks>(),
            QueryParamBuilder::new(move |builder| {
                builder.optional(|builder| {
                    for add_access in &access {
                        add_access(builder);
                    }
                });
            }),
        )
            .build_state(app.world_mut())
            .build_system(
                |time: Res<Time>,
                 world_map: Res<WorldMap>,
                 mut block_ticks: ResMut<BlockTicks>,
                 mut resources: Query<FilteredEntityMut>| {
                    block_ticks.now = time.elapsed();

                    for _ in 0..block_ticks.max_ticks_per_update {
                        let Some(tick) = block_ticks.pop_due() else {
                            break;
                        };

                        if world_map.get_block(tick.position) != Some(tick.block_id) {
                            continue;
                        }

                        block_ticks.schedule_repeat(tick.position, tick.block_id);

                        let writer = block_ticks.blocks[&tick.block_id].writer;
                        let resource = resources.get_mut(writer.messages_entity).unwrap();
                        (writer.write)(resource, tick.position, tick.block_id);
                    }

                    let BlockTicks {
                        random_chunks,
                        blocks,
                        rng,
                        ..
                    } = &mut *block_ticks;

                    // Just named so you can see what it is, if changed the column iteration
                    // must also change.
                    const PER_CHUNK: usize = Chunk::SIZE;
                    const MAX_CHUNKS: usize = 4096;
                    let visits = random_chunks.len().div_ceil(PER_CHUNK).min(MAX_CHUNKS);

                    for _ in 0..visits {
                        let chunk_position = random_chunks[rng.next_usize() % random_chunks.len()];
                        let Some(chunk) = world_map.get_chunk(&chunk_position) else {
                            continue;
                        };

                        // Instead of ticking randomly spread blocks we just tick all in a column.
                        // Yields almost the same result and avoids any "burst" of ticks happening
                        // at the same time that is visibly discernible.
                        let column = rng.next_usize() % Chunk::SIZE.pow(2);
                        for y in 0..Chunk::SIZE {
                            let index = column << 4 | y;
                            let block_id = chunk[index];

                            let Some(block) = blocks.get(&block_id) else {
                                continue;
                            };
                            if block.mode != TickMode::Random {
                                continue;
                            }

                            let position =
                                BlockPosition::from(chunk_position) + BlockPosition::from(index);
                            let resource = resources.get_mut(block.writer.messages_entity).unwrap();
                            (block.writer.write)(resource, position, block_id);
                        }
                    }
                },
            );

        app.add_systems(PreUpdate, (track_world_changes, router).chain());
    }
}

fn track_world_changes(
    mut block_ticks: ResMut<BlockTicks>,
    mut changed_blocks: MessageReader<ChangedBlockEvent>,
    mut unloaded_chunks: MessageReader<ChunkUnloadEvent>,
) {
    for event in changed_blocks.read() {
        if event.from.0 != event.to.0 {
            block_ticks.schedule_on_spawn(event.position, event.to.0);
        }
    }

    // They are added to random_chunks in schedule_on_spawn
    for event in unloaded_chunks.read() {
        block_ticks.random_chunks.swap_remove(&event.position);
    }
}

#[derive(Message)]
pub struct BlockTick<T> {
    pub position: BlockPosition,
    pub block_id: BlockId,
    _marker: PhantomData<fn() -> T>,
}

fn write_tick<T: 'static>(resource: FilteredEntityMut, position: BlockPosition, block_id: BlockId) {
    resource
        .into_mut::<Messages<BlockTick<T>>>()
        .unwrap()
        .write(BlockTick {
            position,
            block_id,
            _marker: PhantomData,
        });
}

#[derive(Clone, Copy)]
struct TickWriter {
    write: fn(FilteredEntityMut, BlockPosition, BlockId),
    messages_entity: Entity,
}

#[derive(Resource, Default)]
struct TickAccess(Vec<fn(&mut QueryBuilder)>);

pub trait AddBlockTick {
    fn add_block_tick<T: 'static>(&mut self) -> &mut Self;
}

impl AddBlockTick for App {
    fn add_block_tick<T: 'static>(&mut self) -> &mut Self {
        self.add_message::<BlockTick<T>>();
        let messages_entity = self
            .world()
            .resource_entity::<Messages<BlockTick<T>>>()
            .unwrap();

        self.world_mut()
            .get_resource_or_init::<TickAccess>()
            .0
            .push(|builder| {
                builder.data::<&mut Messages<BlockTick<T>>>();
            });

        let previous = self
            .world_mut()
            .get_resource_or_init::<BlockTicks>()
            .writers
            .insert(
                TypeId::of::<T>(),
                TickWriter {
                    write: write_tick::<T>,
                    messages_entity,
                },
            );
        assert!(
            previous.is_none(),
            "Block added twice: {}",
            std::any::type_name::<T>()
        );

        self
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum TickMode {
    OnSpawn,
    Repeat { min_seconds: f32, max_seconds: f32 },
    Random,
}

struct RegisteredBlock {
    mode: TickMode,
    writer: TickWriter,
}

#[derive(PartialEq, Eq)]
struct ScheduledTick {
    position: BlockPosition,
    block_id: BlockId,
    due: Duration,
}

impl Ord for ScheduledTick {
    fn cmp(&self, other: &Self) -> Ordering {
        other.due.cmp(&self.due)
    }
}

impl PartialOrd for ScheduledTick {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Resource)]
pub struct BlockTicks {
    pub max_ticks_per_update: usize,
    writers: HashMap<TypeId, TickWriter>,
    blocks: HashMap<BlockId, RegisteredBlock>,
    queue: BinaryHeap<ScheduledTick>,
    due_times: HashMap<BlockPosition, Duration>,
    random_chunks: IndexSet<ChunkPosition>,
    now: Duration,
    rng: Rng,
}

impl Default for BlockTicks {
    fn default() -> Self {
        Self {
            max_ticks_per_update: 1024,
            writers: HashMap::default(),
            blocks: HashMap::default(),
            queue: BinaryHeap::default(),
            due_times: HashMap::default(),
            random_chunks: IndexSet::default(),
            now: Duration::ZERO,
            rng: Rng::default(),
        }
    }
}

impl BlockTicks {
    #[track_caller]
    pub fn register<T: 'static>(&mut self, block_id: BlockId, mode: TickMode) {
        let Some(&writer) = self.writers.get(&TypeId::of::<T>()) else {
            panic!(
                "The block tick type '{}' must be added with add_block_tick before blocks can be registered to it",
                std::any::type_name::<T>()
            );
        };

        if let TickMode::Repeat {
            min_seconds,
            max_seconds,
        } = mode
        {
            assert!(
                min_seconds > 0.0 && min_seconds <= max_seconds,
                "Invalid tick interval: {} to {} seconds",
                min_seconds,
                max_seconds
            );
        }

        let previous = self
            .blocks
            .insert(block_id, RegisteredBlock { mode, writer });
        assert!(
            previous.is_none(),
            "Block id '{}' is already registered to tick",
            block_id
        );
    }

    /// Manually schedule a block to tick after the delay
    #[track_caller]
    pub fn schedule(&mut self, position: BlockPosition, block_id: BlockId, delay: Duration) {
        assert!(
            self.blocks.contains_key(&block_id),
            "Block {} must be registered before it can be scheduled",
            block_id
        );

        let due = self.now + delay;

        self.due_times.insert(position, due);
        self.queue.push(ScheduledTick {
            position,
            block_id,
            due,
        });
    }

    pub(super) fn schedule_on_spawn(&mut self, position: BlockPosition, block_id: BlockId) {
        self.due_times.remove(&position);

        match self.blocks.get(&block_id).map(|block| block.mode) {
            Some(TickMode::OnSpawn) => self.schedule(position, block_id, Duration::ZERO),
            Some(TickMode::Repeat { .. }) => self.schedule_repeat(position, block_id),
            Some(TickMode::Random) => {
                self.random_chunks.insert(ChunkPosition::from(position));
            }
            None => (),
        }
    }

    fn schedule_repeat(&mut self, position: BlockPosition, block_id: BlockId) {
        let Some(TickMode::Repeat {
            min_seconds,
            max_seconds,
        }) = self.blocks.get(&block_id).map(|block| block.mode)
        else {
            return;
        };

        let delay = min_seconds + self.rng.next_f32() * (max_seconds - min_seconds);
        self.schedule(position, block_id, Duration::from_secs_f32(delay));
    }

    fn pop_due(&mut self) -> Option<ScheduledTick> {
        while self.queue.peek().is_some_and(|tick| tick.due <= self.now) {
            let tick = self.queue.pop()?;

            if self.due_times.get(&tick.position) == Some(&tick.due) {
                self.due_times.remove(&tick.position);
                return Some(tick);
            }
        }

        None
    }
}
