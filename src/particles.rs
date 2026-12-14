use std::{collections::HashMap, time::Duration};

use bevy::{
    camera::primitives::Aabb,
    ecs::system::SystemParam,
    math::{DVec3, Vec3A},
    mesh::MeshTag,
    prelude::*,
    render::storage::ShaderBuffer,
};
use fmc_protocol::messages;
use smallvec::SmallVec;

use crate::{
    assets::particles::{ParticleEffect, ParticleEffectAssetId, ParticleEffects, ParticleTextures},
    blocks::{BlockRotation, BlockState, Blocks, ParticleEmitterConfig},
    game_state::GameState,
    models::ModelEntities,
    rendering::{light_texture::LIGHT_TEXTURE, materials::ParticleMaterial},
    settings::Settings,
    utils,
    world::{
        BlockPosition, Chunk, ChunkPosition, MovesWithOrigin, NewChunkEvent, Origin, WorldMap,
    },
};

const EMITTER_MAX_CHUNK_DISTANCE: i32 = 2;

const BILLBOARD_VERTICAL: u32 = 1;
const UNLIT: u32 = 4;

pub struct ParticlePlugin;
impl Plugin for ParticlePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BlockParticleEmitters>()
            .init_resource::<ServerParticleEmitters>()
            .init_resource::<ServerParticles>()
            .init_resource::<ParticleRendering>()
            .add_observer(free_instance_slot)
            .add_systems(OnEnter(GameState::Launcher), cleanup)
            .add_systems(
                PostUpdate,
                upload_instances.run_if(resource_changed::<ParticleRendering>),
            )
            .add_systems(
                FixedUpdate,
                simulate_particle_physics.run_if(in_state(GameState::Playing)),
            )
            .add_systems(
                Update,
                (
                    handle_effects_from_server,
                    handle_particles_from_server,
                    (
                        (load_block_emitters, unload_block_emitters).chain(),
                        (handle_server_emitters, unload_server_emitters).chain(),
                        spawn_from_emitters,
                    )
                        .chain(),
                    despawn_particles,
                )
                    .run_if(in_state(GameState::Playing)),
            );
    }
}

#[derive(Component)]
struct Particle {
    slot: u32,
    lifetime: Option<Timer>,
}

#[derive(Component)]
struct ParticlePhysics {
    acceleration: Vec3,
    collision: bool,
    friction: Vec3,
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct ParticleInstance {
    color: Vec4,
    velocity: Vec3,
    spawn_time: f32,
    offset: Vec3,
    lifetime: f32,
    uv_offset: Vec2,
    uv_scale: f32,
    animation_duration: f32,
    flags: u32,
    _pad: [u32; 3],
}

impl ParticleInstance {
    fn flags(vertical_billboard: bool, unlit: bool) -> u32 {
        let mut flags = 0;
        if vertical_billboard {
            flags |= BILLBOARD_VERTICAL;
        }
        if unlit {
            flags |= UNLIT;
        }
        flags
    }
}

#[derive(Resource)]
struct ParticleRendering {
    instances: Vec<ParticleInstance>,
    free_slots: Vec<u32>,
    buffer: Handle<ShaderBuffer>,
    mesh: Handle<Mesh>,
    materials: HashMap<AssetId<Image>, Handle<ParticleMaterial>>,
}

impl FromWorld for ParticleRendering {
    fn from_world(world: &mut World) -> Self {
        let asset_server = world.resource::<AssetServer>();
        Self {
            instances: Vec::new(),
            free_slots: Vec::new(),
            buffer: asset_server.add(ShaderBuffer::from(vec![ParticleInstance::default()])),
            mesh: asset_server.add(Rectangle::from_length(1.0).mesh().build()),
            materials: HashMap::new(),
        }
    }
}

impl ParticleRendering {
    fn insert(&mut self, instance: ParticleInstance) -> u32 {
        match self.free_slots.pop() {
            Some(slot) => {
                self.instances[slot as usize] = instance;
                slot
            }
            None => {
                self.instances.push(instance);
                self.instances.len() as u32 - 1
            }
        }
    }
}

fn free_instance_slot(
    remove: On<Remove<Particle>>,
    particles: Query<&Particle>,
    mut rendering: ResMut<ParticleRendering>,
) {
    if let Ok(particle) = particles.get(remove.entity) {
        rendering
            .bypass_change_detection()
            .free_slots
            .push(particle.slot);
    }
}

fn upload_instances(rendering: Res<ParticleRendering>, mut buffers: ResMut<Assets<ShaderBuffer>>) {
    if rendering.instances.is_empty() {
        return;
    }

    let Some(mut buffer) = buffers.get_mut(&rendering.buffer) else {
        return;
    };

    buffer.clear();
    buffer.extend_from_slice(&rendering.instances);
}

#[derive(SystemParam)]
struct ParticleSpawner<'w, 's> {
    commands: Commands<'w, 's>,
    time: Res<'w, Time>,
    origin: Res<'w, Origin>,
    asset_server: Res<'w, AssetServer>,
    images: Res<'w, Assets<Image>>,
    rendering: ResMut<'w, ParticleRendering>,
}

impl ParticleSpawner<'_, '_> {
    fn material(&mut self, texture: &Handle<Image>) -> Handle<ParticleMaterial> {
        if let Some(material) = self.rendering.materials.get(&texture.id()) {
            return material.clone();
        }

        let material = self.asset_server.add(ParticleMaterial {
            texture: texture.clone(),
            light_texture: LIGHT_TEXTURE,
            instances: self.rendering.buffer.clone(),
            origin: self.origin.as_ivec3(),
        });
        self.rendering
            .materials
            .insert(texture.id(), material.clone());
        material
    }

    fn particle_components(
        &mut self,
        material: Handle<ParticleMaterial>,
        instance: ParticleInstance,
        lifetime: Option<f32>,
    ) -> (Particle, Mesh3d, MeshMaterial3d<ParticleMaterial>, MeshTag) {
        let slot = self.rendering.insert(instance);
        (
            Particle {
                slot,
                lifetime: lifetime
                    .map(|lifetime| Timer::new(Duration::from_secs_f32(lifetime), TimerMode::Once)),
            },
            Mesh3d(self.rendering.mesh.clone()),
            MeshMaterial3d(material),
            MeshTag::new(slot),
        )
    }

    fn spawn_effect(
        &mut self,
        rng: &mut utils::Rng,
        effect: &ParticleEffect,
        texture: &Handle<Image>,
        color: Vec4,
        position: Vec3,
        rotation: Quat,
        effect_scale: Vec3,
    ) {
        let material = self.material(texture);
        let spawn_time = self.time.elapsed_secs_wrapped();
        let flags = ParticleInstance::flags(effect.vertical_billboard, effect.unlit);
        let texture_width = self
            .images
            .get(texture)
            .map(|image| image.width())
            .unwrap_or(1);

        for _ in 0..effect.count {
            let local_position = effect.position(rng);
            let local_velocity = effect.velocity(rng, local_position);
            let translation = position + rotation * local_position;
            let velocity = rotation * local_velocity;

            let (min, max) = (effect.size_range[0], effect.size_range[1]);
            let scale = Vec3::splat(min + (max - min) * rng.next_f32()) * effect_scale;

            let [min_lifetime, max_lifetime] = effect.lifetime;
            let lifetime = min_lifetime + (max_lifetime - min_lifetime) * rng.next_f32();

            let (uv_offset, uv_scale) = match effect.random_uv {
                Some(range) if range.y != 0 => {
                    let size_choices = range.y.saturating_sub(range.x) + 1;
                    let pixel_size = range.x + (rng.next_f32() * size_choices as f32) as u32;
                    let max_offset = texture_width.saturating_sub(pixel_size) as f32;
                    let offset = Vec2::new(
                        (rng.next_f32() * max_offset).floor(),
                        (rng.next_f32() * max_offset).floor(),
                    );
                    (
                        offset / texture_width as f32,
                        pixel_size as f32 / texture_width as f32,
                    )
                }
                _ => (Vec2::ZERO, 1.0),
            };

            let particle = self.particle_components(
                material.clone(),
                ParticleInstance {
                    color,
                    spawn_time,
                    lifetime,
                    uv_offset,
                    uv_scale,
                    animation_duration: effect.animation_duration.unwrap_or(0.0),
                    flags,
                    ..default()
                },
                Some(lifetime),
            );

            self.commands.spawn((
                particle,
                ParticlePhysics {
                    acceleration: effect.acceleration,
                    collision: effect.collision,
                    friction: effect.friction,
                },
                Velocity(velocity),
                Transform {
                    translation,
                    scale,
                    ..default()
                },
                MovesWithOrigin,
            ));
        }
    }
}

fn handle_effects_from_server(
    mut spawner: ParticleSpawner,
    particle_effects: Res<ParticleEffects>,
    particle_textures: Res<ParticleTextures>,
    mut new_effects: MessageReader<messages::ParticleEffect>,
    mut rng: Local<utils::Rng>,
) {
    for event in new_effects.read() {
        let Some(effect) = particle_effects.get(&event.asset_id) else {
            warn!("Received invalid particle effect id: {}", event.asset_id);
            continue;
        };

        let Some(texture) = particle_textures.get(&event.texture) else {
            warn!(
                "Received invalid particle texture, no texture at: {}",
                event.texture
            );
            continue;
        };

        let position = spawner.origin.to_local(event.position);
        spawner.spawn_effect(
            &mut rng,
            effect,
            texture,
            event.color,
            position,
            event.rotation,
            event.scale,
        );
    }
}

#[derive(Resource, Default, Deref, DerefMut)]
struct ServerParticles(HashMap<u32, Entity>);

fn handle_particles_from_server(
    mut spawner: ParticleSpawner,
    particle_textures: Res<ParticleTextures>,
    model_entities: Res<ModelEntities>,
    mut managed_particles: ResMut<ServerParticles>,
    mut deleted_particles: MessageReader<messages::DeleteParticle>,
    mut new_particles: MessageReader<messages::Particle>,
) {
    for deleted_particle in deleted_particles.read() {
        if let Some(entity) = managed_particles.remove(&deleted_particle.id) {
            spawner.commands.entity(entity).try_despawn();
        }
    }

    for particle in new_particles.read() {
        if let Some(entity) = managed_particles.remove(&particle.id) {
            spawner.commands.entity(entity).try_despawn();
        }

        let Some(texture) = particle_textures.get(&particle.texture) else {
            warn!(
                "Received invalid particle texture, no texture at: {}",
                particle.texture
            );
            continue;
        };

        let (translation, offset, parent) = match particle.parent_model_id {
            Some(parent_model_id) => match model_entities.get_entity(&parent_model_id) {
                Some(parent) => (Vec3::ZERO, particle.position.as_vec3(), Some(parent)),
                None => {
                    warn!(
                        "Received a particle for a parent model that doesn't exist, model id: {}",
                        parent_model_id
                    );
                    continue;
                }
            },
            None => (spawner.origin.to_local(particle.position), Vec3::ZERO, None),
        };

        let material = spawner.material(texture);
        let spawn_time = spawner.time.elapsed_secs_wrapped();
        let components = spawner.particle_components(
            material,
            ParticleInstance {
                color: particle.color,
                spawn_time,
                offset,
                uv_scale: 1.0,
                animation_duration: particle.animation_duration.unwrap_or(0.0),
                flags: ParticleInstance::flags(particle.vertical_billboard, particle.unlit),
                ..default()
            },
            None,
        );

        let mut entity_commands = spawner.commands.spawn((
            Transform {
                translation,
                scale: particle.scale,
                ..default()
            },
            components,
        ));

        match parent {
            Some(parent) => {
                entity_commands.insert(ChildOf(parent));
            }
            None => {
                entity_commands.insert(MovesWithOrigin);
            }
        }

        managed_particles.insert(particle.id, entity_commands.id());
    }
}

#[derive(Resource, Default)]
struct BlockParticleEmitters {
    chunks: HashMap<ChunkPosition, HashMap<usize, SmallVec<[ParticleEmitter; 2]>>>,
}

#[derive(Resource, Default, Deref, DerefMut)]
struct ServerParticleEmitters(HashMap<u32, ParticleEmitter>);

struct ParticleEmitter {
    effect: ParticleEffectAssetId,
    position: DVec3,
    rotation: Quat,
    texture: Handle<Image>,
    color: Vec4,
    interval: [f32; 2],
    timer: f32,
}

impl ParticleEmitter {
    fn from_block(
        block_position: BlockPosition,
        state: Option<BlockState>,
        config: &ParticleEmitterConfig,
        rng: &mut utils::Rng,
    ) -> Self {
        let rotation = state
            .map(|state| state.rotation().as_quat())
            .unwrap_or_default();
        let bottom_center = Vec3::new(0.5, 0.0, 0.5);
        let offset = bottom_center + rotation * (config.offset - bottom_center);

        Self {
            effect: config.effect,
            position: block_position.as_dvec3() + offset.as_dvec3(),
            rotation: rotation * config.rotation,
            texture: config.texture.clone(),
            color: config.color,
            interval: config.interval,
            timer: rng.next_f32() * config.interval[1],
        }
    }
}

fn cleanup(
    mut block_emitters: ResMut<BlockParticleEmitters>,
    mut server_emitters: ResMut<ServerParticleEmitters>,
    mut managed_particles: ResMut<ServerParticles>,
    mut rendering: ResMut<ParticleRendering>,
) {
    block_emitters.chunks.clear();
    server_emitters.clear();
    managed_particles.clear();
    rendering.materials.clear();
}

fn load_block_emitters(
    blocks: Res<Blocks>,
    world_map: Res<WorldMap>,
    mut emitters: ResMut<BlockParticleEmitters>,
    mut new_chunks: MessageReader<NewChunkEvent>,
    mut block_updates: MessageReader<messages::BlockUpdates>,
    mut rng: Local<utils::Rng>,
) {
    for event in new_chunks.read() {
        emitters.chunks.remove(&event.position);

        let Some(chunk) = world_map.get_chunk(&event.position) else {
            continue;
        };

        if chunk.is_uniform() {
            continue;
        }

        let mut chunk_emitters = HashMap::new();
        for (index, block_id) in chunk.iter_blocks() {
            let configs = blocks.get_config(*block_id).particle_emitters();
            if configs.is_empty() {
                continue;
            }

            let position = BlockPosition::from(index);
            let state = chunk.get_block_state(
                position.x as usize,
                position.y as usize,
                position.z as usize,
            );
            let block_position = BlockPosition::from(event.position) + position;
            chunk_emitters.insert(
                index,
                configs
                    .iter()
                    .map(|config| {
                        ParticleEmitter::from_block(block_position, state, config, &mut rng)
                    })
                    .collect(),
            );
        }

        if !chunk_emitters.is_empty() {
            emitters.chunks.insert(event.position, chunk_emitters);
        }
    }

    for event in block_updates.read() {
        let chunk_position = ChunkPosition::from(event.chunk_position);
        if !world_map.contains_chunk(&chunk_position) {
            continue;
        }

        for (index, block_id, state) in event.blocks.iter() {
            if let Some(chunk_emitters) = emitters.chunks.get_mut(&chunk_position) {
                chunk_emitters.remove(index);
                if chunk_emitters.is_empty() {
                    emitters.chunks.remove(&chunk_position);
                }
            }

            if !blocks.contains(*block_id) {
                continue;
            }

            let configs = blocks.get_config(*block_id).particle_emitters();
            if configs.is_empty() {
                continue;
            }

            let block_position = BlockPosition::from(chunk_position) + BlockPosition::from(*index);
            emitters.chunks.entry(chunk_position).or_default().insert(
                *index,
                configs
                    .iter()
                    .map(|config| {
                        ParticleEmitter::from_block(
                            block_position,
                            state.map(BlockState),
                            config,
                            &mut rng,
                        )
                    })
                    .collect(),
            );
        }
    }
}

fn unload_block_emitters(world_map: Res<WorldMap>, mut emitters: ResMut<BlockParticleEmitters>) {
    if emitters.chunks.is_empty() {
        return;
    }

    emitters
        .chunks
        .retain(|position, _| world_map.contains_chunk(position));
}

fn spawn_from_emitters(
    mut spawner: ParticleSpawner,
    particle_effects: Res<ParticleEffects>,
    mut block_emitters: ResMut<BlockParticleEmitters>,
    mut server_emitters: ResMut<ServerParticleEmitters>,
    mut rng: Local<utils::Rng>,
) {
    let origin = *spawner.origin;
    let delta_secs = spawner.time.delta_secs();

    let in_range = |chunk_position: ChunkPosition| {
        let distance = (chunk_position - origin.0).abs() / IVec3::splat(Chunk::SIZE as i32);
        distance.max_element() <= EMITTER_MAX_CHUNK_DISTANCE
    };

    let block_emitters = block_emitters
        .chunks
        .iter_mut()
        .filter(|(chunk_position, _)| in_range(**chunk_position))
        .flat_map(|(_, chunk_emitters)| chunk_emitters.values_mut().flatten());

    let server_emitters = server_emitters
        .values_mut()
        .filter(|emitter| in_range(ChunkPosition::from(emitter.position)));

    for emitter in block_emitters.chain(server_emitters) {
        emitter.timer -= delta_secs;
        if emitter.timer > 0.0 {
            continue;
        }

        let [min, max] = emitter.interval;
        emitter.timer = min + (max - min) * rng.next_f32();

        let Some(effect) = particle_effects.get(&emitter.effect) else {
            continue;
        };

        spawner.spawn_effect(
            &mut rng,
            effect,
            &emitter.texture,
            emitter.color,
            origin.to_local(emitter.position),
            emitter.rotation,
            Vec3::ONE,
        );
    }
}

fn handle_server_emitters(
    particle_effects: Res<ParticleEffects>,
    particle_textures: Res<ParticleTextures>,
    mut emitters: ResMut<ServerParticleEmitters>,
    mut deleted_emitters: MessageReader<messages::DeleteParticleEmitter>,
    mut new_emitters: MessageReader<messages::ParticleEmitter>,
    mut rng: Local<utils::Rng>,
) {
    for deleted_emitter in deleted_emitters.read() {
        emitters.remove(&deleted_emitter.id);
    }

    for new_emitter in new_emitters.read() {
        if particle_effects.get(&new_emitter.effect).is_none() {
            warn!(
                "Received invalid particle effect id: {}",
                new_emitter.effect
            );
            continue;
        }

        let Some(texture) = particle_textures.get(&new_emitter.texture).cloned() else {
            warn!(
                "Received invalid particle texture, no texture at: {}",
                new_emitter.texture
            );
            continue;
        };

        emitters.insert(
            new_emitter.id,
            ParticleEmitter {
                effect: new_emitter.effect,
                position: new_emitter.position,
                rotation: new_emitter.rotation,
                texture,
                color: new_emitter.color,
                interval: new_emitter.interval,
                timer: rng.next_f32() * new_emitter.interval[1],
            },
        );
    }
}

fn unload_server_emitters(
    origin: Res<Origin>,
    settings: Res<Settings>,
    mut emitters: ResMut<ServerParticleEmitters>,
) {
    if !origin.is_changed() && !settings.is_changed() {
        return;
    }

    emitters.retain(|_, emitter| {
        let chunk_offset = ChunkPosition::from(emitter.position) - origin.0;
        let distance = chunk_offset.abs() / IVec3::splat(Chunk::SIZE as i32);
        distance.max_element() <= settings.render_distance as i32
    });
}

fn despawn_particles(
    mut commands: Commands,
    time: Res<Time>,
    mut to_despawn: Query<(Entity, &mut Particle)>,
) {
    for (entity, mut particle) in to_despawn.iter_mut() {
        let Some(lifetime) = particle.lifetime.as_mut() else {
            continue;
        };

        lifetime.tick(time.delta());
        if lifetime.is_finished() {
            commands.entity(entity).despawn();
        }
    }
}

#[derive(Component, Default, Deref, DerefMut)]
struct Velocity(pub Vec3);

trait AabbExt {
    fn new_particle(position: Vec3) -> Aabb;

    fn intersection(&self, other: &Aabb) -> Option<Vec3A>;

    fn transform(&mut self, transform: &Transform);

    fn iter_block_positions(&self) -> impl IntoIterator<Item = IVec3>;
}

impl AabbExt for Aabb {
    fn new_particle(position: Vec3) -> Self {
        Self {
            center: Vec3A::from(position),
            half_extents: Vec3A::ZERO,
        }
    }

    fn intersection(&self, other: &Aabb) -> Option<Vec3A> {
        let distance = self.center - other.center;
        let overlap = self.half_extents + other.half_extents - distance.abs();

        if overlap.cmpgt(Vec3A::ZERO).all() {
            Some(overlap.copysign(distance))
        } else {
            None
        }
    }

    fn transform(&mut self, transform: &Transform) {
        let rot_mat = Mat3A::from_quat(transform.rotation);

        *self = Self {
            center: self.center + Vec3A::from(transform.translation),
            half_extents: rot_mat.abs() * self.half_extents * Vec3A::from(transform.scale),
        }
    }

    /// Iterator over the block positions inside the collider
    fn iter_block_positions(&self) -> impl IntoIterator<Item = IVec3> {
        let min = self.min().floor().as_ivec3();
        let max = self.max().floor().as_ivec3();
        (min.x..=max.x).flat_map(move |x| {
            (min.z..=max.z).flat_map(move |z| (min.y..=max.y).map(move |y| IVec3::new(x, y, z)))
        })
    }
}

// BUG: Wanted to use Vec3A end to end, but the Vec3A::max_element function considers NaN to be
// greater than any number, where Vec3::max_element is opposite.
fn simulate_particle_physics(
    origin: Res<Origin>,
    world_map: Res<WorldMap>,
    time: Res<Time>,
    blocks: Res<Blocks>,
    mut entities: Query<(&mut Transform, &mut Velocity, &ParticlePhysics)>,
) {
    for (mut transform, mut velocity, physics) in entities.iter_mut() {
        velocity.0 += physics.acceleration * time.delta_secs();

        let delta_time = Vec3A::splat(time.delta_secs());
        let new_position = Vec3A::from(transform.translation + velocity.0 * time.delta_secs());

        let mut move_back = Vec3A::ZERO;
        for directional_velocity in [
            Vec3A::new(0.0, velocity.y, 0.0),
            Vec3A::new(velocity.x, 0.0, velocity.z),
        ] {
            if !physics.collision {
                continue;
            }

            let mut particle_aabb = Aabb::new_particle(transform.translation);
            particle_aabb.center += directional_velocity * time.delta_secs();

            for block_position in particle_aabb.iter_block_positions() {
                let world_block_position = BlockPosition(origin.as_ivec3() + block_position);

                let block_id = match world_map.get_block(&world_block_position) {
                    Some(id) => id,
                    None => continue,
                };
                let block_config = blocks.get_config(block_id);

                let rotation = world_map
                    .get_block_state(&world_block_position)
                    .map(BlockRotation::from)
                    .map(BlockRotation::as_quat)
                    .unwrap_or_default();

                let mut block_aabb = block_config.aabb().clone();
                block_aabb.transform(&Transform {
                    translation: block_position.as_vec3(),
                    rotation,
                    ..default()
                });

                let Some(overlap) = particle_aabb.intersection(&block_aabb) else {
                    continue;
                };

                if !block_config.is_solid() {
                    continue;
                }

                let backwards_time = overlap / -directional_velocity;
                // Small epsilon to delta time because of precision.
                let valid_axes = backwards_time.cmplt(delta_time + delta_time / 100.0)
                    & backwards_time.cmpgt(Vec3A::ZERO);
                let resolution_axis =
                    Vec3A::select(valid_axes, backwards_time, Vec3A::MIN).max_element();

                if resolution_axis == backwards_time.y {
                    move_back.y = overlap.y + overlap.y / 100.0;
                    velocity.y = 0.0;
                } else if resolution_axis == backwards_time.x {
                    move_back.x = overlap.x + overlap.x / 100.0;
                    velocity.x = 0.0;
                } else if resolution_axis == backwards_time.z {
                    move_back.z = overlap.z + overlap.z / 100.0;
                    velocity.z = 0.0;
                }
            }
        }

        transform.translation = (new_position + move_back).into();

        let mass = 1.0;
        velocity.0 *= Vec3::from((-physics.friction / mass * time.delta_secs()).exp());
    }
}
