use std::{any::TypeId, collections::HashMap, marker::PhantomData};

use crate::{
    bevy::{
        ecs::{
            message::Messages,
            query::QueryBuilder,
            system::{ParamBuilder, QueryParamBuilder, SystemParamBuilder},
            world::FilteredEntityMut,
        },
        math::DVec3,
    },
    blocks::{BlockId, BlockPosition, BlockRegistry, BlockRotation},
    physics::{Collider, shapes::Aabb},
    players::Player,
    prelude::*,
    world::WorldMap,
};

/// Tracks contact between entities and the blocks in the world.
///
/// Usage:
/// ```
/// struct Water;
/// fn setup(
///    blocks: Res<Blocks>,
///    mut contact_registry: ResMut<BlockContactRegistry>
/// ) {
///     let block_id = blocks.get("water");
///     contact_registry.regster::<Water>(block_id);
/// }
/// fn handle(mut contact_events: MessageReader<BlockContact<Water>>) {
///     for event in contact_events.read() {
///         match event.kind {
///             ...
///         }
///     }
/// }
/// ```
pub struct ContactPlugin;
impl Plugin for ContactPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BlockContactRegistry>()
            .add_observer(add_contact)
            .add_systems(Update, update.in_set(ContactSystems));
    }

    fn finish(&self, app: &mut App) {
        let ContactWriters { writers, access } = app
            .world_mut()
            .remove_resource::<ContactWriters>()
            .unwrap_or_default();

        let router = (
            ParamBuilder::resource::<BlockContactRegistry>(),
            ParamBuilder::query::<(Entity, &'static mut Contact)>(),
            ParamBuilder::of::<Local<Vec<(usize, BlockPosition, BlockId)>>>(),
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
                move |registry: Res<BlockContactRegistry>,
                      mut contact_query: Query<(Entity, &mut Contact)>,
                      mut current_contacts: Local<Vec<(usize, BlockPosition, BlockId)>>,
                      mut resources: Query<FilteredEntityMut>| {
                    for (entity, mut contact) in contact_query.iter_mut() {
                        current_contacts.clear();
                        for &(block_position, block_id) in &contact.touching {
                            for &contact_type_index in registry.get(block_id) {
                                if !current_contacts
                                    .iter()
                                    .any(|(current, ..)| *current == contact_type_index)
                                {
                                    current_contacts.push((
                                        contact_type_index,
                                        block_position,
                                        block_id,
                                    ));
                                }
                            }
                        }

                        let velocity = contact.velocity;
                        let mut send = |index: usize,
                                        kind: ContactKind,
                                        block_position: BlockPosition,
                                        block_id: BlockId| {
                            let writer = &writers[index];
                            let resource = resources.get_mut(writer.resource).unwrap();
                            (writer.write)(
                                resource,
                                ContactData {
                                    entity,
                                    kind,
                                    block_position,
                                    block_id,
                                    velocity,
                                },
                            );
                        };

                        for &(index, block_position, block_id) in &contact.previous_contacts {
                            if !current_contacts
                                .iter()
                                .any(|(current, ..)| *current == index)
                            {
                                send(index, ContactKind::Exit, block_position, block_id);
                            }
                        }

                        for &(index, block_position, block_id) in current_contacts.iter() {
                            if !contact
                                .previous_contacts
                                .iter()
                                .any(|(previous, ..)| *previous == index)
                            {
                                send(index, ContactKind::Enter, block_position, block_id);
                            }
                            send(index, ContactKind::Inside, block_position, block_id);
                        }

                        std::mem::swap(&mut contact.previous_contacts, &mut *current_contacts);
                    }
                },
            );

        app.add_systems(Update, router.in_set(ContactSystems).after(update));
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, SystemSet)]
pub struct ContactSystems;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactKind {
    Enter,
    Exit,
    Inside,
}

#[derive(Message)]
pub struct BlockContact<T> {
    pub entity: Entity,
    pub kind: ContactKind,
    pub block_position: BlockPosition,
    pub block_id: BlockId,
    pub velocity: DVec3,
    _marker: PhantomData<fn() -> T>,
}

#[derive(Clone, Copy)]
struct ContactData {
    entity: Entity,
    kind: ContactKind,
    block_position: BlockPosition,
    block_id: BlockId,
    velocity: DVec3,
}

fn write_contact<T: 'static>(resource: FilteredEntityMut, data: ContactData) {
    resource
        .into_mut::<Messages<BlockContact<T>>>()
        .unwrap()
        .write(BlockContact {
            entity: data.entity,
            kind: data.kind,
            block_position: data.block_position,
            block_id: data.block_id,
            velocity: data.velocity,
            _marker: PhantomData,
        });
}

struct ContactWriter {
    write: fn(FilteredEntityMut, ContactData),
    resource: Entity,
}

#[derive(Resource, Default)]
struct ContactWriters {
    writers: Vec<ContactWriter>,
    access: Vec<fn(&mut QueryBuilder)>,
}

#[derive(Resource, Default)]
pub struct BlockContactRegistry {
    indices: HashMap<TypeId, usize>,
    blocks: Vec<Vec<usize>>,
}

impl BlockContactRegistry {
    #[track_caller]
    pub fn register<T: 'static>(&mut self, block_id: BlockId) {
        let Some(&index) = self.indices.get(&TypeId::of::<T>()) else {
            panic!(
                "The block contact type: '{}' must be added with add_block_contact before blocks can be registered to it",
                std::any::type_name::<T>()
            );
        };

        let block_id = block_id as usize;
        if self.blocks.len() <= block_id {
            self.blocks.resize_with(block_id + 1, Vec::new);
        }

        if !self.blocks[block_id].contains(&index) {
            self.blocks[block_id].push(index);
        }
    }

    fn get(&self, block_id: BlockId) -> &[usize] {
        self.blocks
            .get(block_id as usize)
            .map_or(&[], Vec::as_slice)
    }
}

pub trait AddBlockContact {
    fn add_block_contact<T: 'static>(&mut self) -> &mut Self;
}

impl AddBlockContact for App {
    fn add_block_contact<T: 'static>(&mut self) -> &mut Self {
        self.add_message::<BlockContact<T>>();
        let resource = self
            .world()
            .resource_entity::<Messages<BlockContact<T>>>()
            .unwrap();

        let index = {
            let mut writers = self.world_mut().get_resource_or_init::<ContactWriters>();
            let index = writers.writers.len();
            writers.writers.push(ContactWriter {
                write: write_contact::<T>,
                resource,
            });
            writers.access.push(|builder| {
                builder.data::<&mut Messages<BlockContact<T>>>();
            });
            index
        };

        let mut registry = self
            .world_mut()
            .get_resource_or_init::<BlockContactRegistry>();
        let previous = registry.indices.insert(TypeId::of::<T>(), index);
        assert!(
            previous.is_none(),
            "Block contact registered twice: {}",
            std::any::type_name::<T>()
        );

        self
    }
}

#[derive(Component, Default)]
pub struct Contact {
    touching: Vec<(BlockPosition, BlockId)>,
    velocity: DVec3,
    last_position: Option<DVec3>,
    elapsed: f64,
    previous_contacts: Vec<(usize, BlockPosition, BlockId)>,
}

impl Contact {
    pub fn velocity(&self) -> DVec3 {
        self.velocity
    }
}

fn add_contact(add: On<Add<Player>>, mut commands: Commands) {
    commands.entity(add.entity).insert(Contact::default());
}

fn update(
    time: Res<Time>,
    world_map: Res<WorldMap>,
    mut contacts: Query<(Ref<Transform>, &Collider, &mut Contact)>,
) {
    let delta_time = time.delta_secs_f64();
    let blocks = BlockRegistry::get();

    for (transform, collider, mut contact) in contacts.iter_mut() {
        let position = transform.translation;
        contact.elapsed += delta_time;
        if transform.is_changed() {
            if let Some(last_position) = contact.last_position {
                contact.velocity = (position - last_position) / contact.elapsed;
            }
            contact.last_position = Some(position);
            contact.elapsed = 0.0;
        }

        // Physics will always put you outside of any solid block so to know whether there is
        // contact the aabb must grow a little.
        fn grow(aabb: Aabb) -> Aabb {
            Aabb {
                center: aabb.center,
                half_extents: aabb.half_extents + 0.01,
            }
        }

        let grown = match collider {
            Collider::Single(aabb) => Collider::Single(grow(*aabb)),
            Collider::Multi(aabbs) => Collider::Multi(aabbs.iter().copied().map(grow).collect()),
        };

        contact.touching.clear();

        for block_position in grown.iter_block_positions(&transform) {
            let Some(block_id) = world_map.get_block(block_position) else {
                continue;
            };

            let block_config = blocks.get_config(&block_id);

            let rotation = world_map
                .get_block_state(block_position)
                .map(BlockRotation::from)
                .map(BlockRotation::as_quat)
                .unwrap_or_default();

            let block_transform = Transform {
                translation: block_position.as_dvec3() + DVec3::splat(0.5),
                rotation,
                ..default()
            };

            if grown
                .intersection(&transform, &block_transform, &block_config.collider)
                .is_none()
            {
                continue;
            }

            contact.touching.push((block_position, block_id));
        }
    }
}
