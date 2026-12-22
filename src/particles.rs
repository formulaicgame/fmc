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
    assets::{
        Materials,
        particles::{
            ParticleEffect, ParticleEffectAssetId, ParticleEffects, ParticleTextures, Terrain,
        },
    },
    blocks::{BlockFace, BlockRotation, BlockState, Blocks, ParticleEmitterConfig},
    game_state::GameState,
    models::ModelEntities,
    player::camera::MainCamera,
    rendering::materials::{PARTICLE_INSTANCES, ParticleMaterial},
    settings::Settings,
    utils,
    world::{
        BlockPosition, Chunk, ChunkPosition, HeightMap, MovesWithOrigin, NewChunkEvent, Origin,
        WorldMap,
    },
};

const EMITTER_MAX_CHUNK_DISTANCE: i32 = 2;

pub struct ParticlePlugin;
impl Plugin for ParticlePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BlockParticleEmitters>()
            .init_resource::<ServerParticleEmitters>()
            .init_resource::<ServerParticles>()
            .init_resource::<ParticleRendering>()
            .init_resource::<ParticleSettings>()
            .add_observer(free_instance_slot)
            .add_systems(OnEnter(GameState::Launcher), cleanup)
            .add_systems(
                PostUpdate,
                upload_instances.run_if(resource_changed::<ParticleRendering>),
            )
            .add_systems(
                FixedUpdate,
                simulate_particles.run_if(in_state(GameState::Playing)),
            )
            .add_systems(
                Update,
                (
                    update_particle_wind,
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

#[derive(Resource, Default)]
struct ParticleSettings {
    wind: Vec3,
}

fn update_particle_wind(
    mut settings: ResMut<ParticleSettings>,
    mut particle_wind: MessageReader<messages::ParticleWind>,
) {
    for wind in particle_wind.read() {
        settings.wind = wind.velocity;
    }
}

impl ParticleSettings {
    fn gust(&self, _time: f32) -> Vec3 {
        // let strength = 2.0 * self.wind.length() * (_time * 0.8).sin().powi(28);
        // let angle = _time * 0.7;
        //
        // Vec3::new(
        //     self.wind.x.signum() * self.wind.x.hypot(strength * angle.cos()),
        //     self.wind.y,
        //     self.wind.z.signum() * self.wind.z.hypot(strength * angle.sin()),
        // ) - self.wind
        Vec3::ZERO
    }
}

#[derive(Component)]
struct Particle {
    slot: u32,
    lifetime: Option<Timer>,
    effect_id: Option<ParticleEffectAssetId>,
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
    overlay_color: Vec4,
    velocity: Vec3,
    spawn_time: f32,
    offset: Vec3,
    lifetime: f32,
}

#[derive(Resource)]
struct ParticleRendering {
    instances: Vec<ParticleInstance>,
    free_slots: Vec<u32>,
    mesh: Handle<Mesh>,
}

impl FromWorld for ParticleRendering {
    fn from_world(world: &mut World) -> Self {
        world
            .resource_mut::<Assets<ShaderBuffer>>()
            .insert(
                &PARTICLE_INSTANCES,
                ShaderBuffer::from(vec![ParticleInstance::default()]),
            )
            .unwrap();

        let asset_server = world.resource::<AssetServer>();
        Self {
            instances: Vec::new(),
            free_slots: Vec::new(),
            mesh: asset_server.add(Rectangle::from_length(1.0).mesh().build()),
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

    let Some(mut buffer) = buffers.get_mut(&PARTICLE_INSTANCES) else {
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
    materials: Res<'w, Assets<ParticleMaterial>>,
    textures: Res<'w, ParticleTextures>,
    height_map: Res<'w, HeightMap>,
    settings: Res<'w, ParticleSettings>,
    rendering: ResMut<'w, ParticleRendering>,
}

impl ParticleSpawner<'_, '_> {
    fn material(
        &self,
        material: &Handle<ParticleMaterial>,
        texture: Option<&str>,
    ) -> Handle<ParticleMaterial> {
        let Some(name) = texture else {
            return material.clone();
        };

        let Some(texture) = self.textures.get(name) else {
            warn!("Received invalid particle texture, no texture at: {}", name);
            return material.clone();
        };

        let custom_material = self
            .materials
            .get(material)
            .and_then(|material| material.with_texture(texture, &self.images));
        match custom_material {
            Some(custom_material) => self.asset_server.add(custom_material),
            None => {
                warn!(
                    "Received invalid particle texture, the layers of '{}' can't be divided evenly \
                    between the texture count of the material",
                    name
                );
                material.clone()
            }
        }
    }

    fn particle_components(
        &mut self,
        material: Handle<ParticleMaterial>,
        instance: ParticleInstance,
        lifetime: Option<f32>,
        effect_id: Option<ParticleEffectAssetId>,
    ) -> (Particle, Mesh3d, MeshMaterial3d<ParticleMaterial>, MeshTag) {
        let slot = self.rendering.insert(instance);
        (
            Particle {
                slot,
                lifetime: lifetime
                    .map(|lifetime| Timer::new(Duration::from_secs_f32(lifetime), TimerMode::Once)),
                effect_id,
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
        material: &Handle<ParticleMaterial>,
        color: LinearRgba,
        overlay_color: LinearRgba,
        position: Vec3,
        rotation: Quat,
        effect_scale: Vec3,
    ) {
        let spawn_time = self.time.elapsed_secs_wrapped();

        for _ in 0..effect.count {
            let local_position = effect.position(rng);
            let local_velocity = effect.velocity(rng, local_position);
            let translation = position + rotation * local_position;
            let mut velocity = rotation * local_velocity;

            let block_position =
                BlockPosition(self.origin.as_ivec3() + translation.floor().as_ivec3());
            if self.height_map.is_exposed(block_position) == Some(true) {
                velocity +=
                    (self.settings.wind + self.settings.gust(spawn_time)) * effect.velocity.wind();
            } else if effect.terrain == Some(Terrain::Above) {
                continue;
            }

            let (min, max) = (effect.size_range[0], effect.size_range[1]);
            let scale = Vec3::splat(min + (max - min) * rng.next_f32()) * effect_scale;

            let [min_lifetime, max_lifetime] = effect.lifetime;
            let lifetime = min_lifetime + (max_lifetime - min_lifetime) * rng.next_f32();

            let particle = self.particle_components(
                material.clone(),
                ParticleInstance {
                    color: color.to_vec4(),
                    overlay_color: overlay_color.to_vec4(),
                    velocity,
                    spawn_time,
                    offset: Vec3::ZERO,
                    lifetime,
                },
                Some(lifetime),
                Some(effect.id),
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
    mut new_effects: MessageReader<messages::ParticleEffect>,
    mut rng: Local<utils::Rng>,
) {
    for event in new_effects.read() {
        let Some(effect) = particle_effects.get(event.asset_id) else {
            warn!("Received invalid particle effect id: {}", event.asset_id);
            continue;
        };

        let material = spawner.material(&effect.material, event.texture.as_deref());
        let position = spawner.origin.to_local(event.position);
        spawner.spawn_effect(
            &mut rng,
            effect,
            &material,
            LinearRgba::from_vec4(event.color),
            LinearRgba::from_vec4(event.overlay_color),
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
    particle_materials: Res<Materials<ParticleMaterial>>,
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

        let Some(material) = particle_materials.get(&particle.material) else {
            warn!(
                "Received invalid particle material, no material named: {}",
                particle.material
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

        let material = spawner.material(material, particle.texture.as_deref());
        let spawn_time = spawner.time.elapsed_secs_wrapped();
        let components = spawner.particle_components(
            material,
            ParticleInstance {
                color: particle.color,
                overlay_color: Vec4::ONE,
                spawn_time,
                offset,
                ..default()
            },
            None,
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
    material: Handle<ParticleMaterial>,
    color: LinearRgba,
    interval: [f32; 2],
    timer: Timer,
}

impl ParticleEmitter {
    fn new_timer(interval: [f32; 2], rng: &mut utils::Rng) -> Timer {
        let mut timer = Timer::from_seconds(interval[1], TimerMode::Repeating);
        timer.set_elapsed(Duration::from_secs_f32(rng.next_f32() * interval[1]));
        timer
    }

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
            material: config.material.clone(),
            color: config.color,
            interval: config.interval,
            timer: Self::new_timer(config.interval, rng),
        }
    }
}

fn cleanup(
    mut commands: Commands,
    particles: Query<Entity, With<Particle>>,
    mut block_emitters: ResMut<BlockParticleEmitters>,
    mut server_emitters: ResMut<ServerParticleEmitters>,
    mut managed_particles: ResMut<ServerParticles>,
    mut settings: ResMut<ParticleSettings>,
) {
    for entity in particles.iter() {
        commands.entity(entity).try_despawn();
    }
    *settings = ParticleSettings::default();
    block_emitters.chunks.clear();
    server_emitters.clear();
    managed_particles.clear();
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
    let delta = spawner.time.delta();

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
        emitter.timer.tick(delta);
        if !emitter.timer.just_finished() {
            continue;
        }

        let [min, max] = emitter.interval;
        let next_tick = min + (max - min) * rng.next_f32();
        emitter
            .timer
            .set_duration(Duration::from_secs_f32(next_tick));

        let Some(effect) = particle_effects.get(emitter.effect) else {
            continue;
        };

        for _ in 0..emitter.timer.times_finished_this_tick() {
            spawner.spawn_effect(
                &mut rng,
                effect,
                &emitter.material,
                emitter.color,
                LinearRgba::WHITE,
                origin.to_local(emitter.position),
                emitter.rotation,
                Vec3::ONE,
            );
        }
    }
}

fn handle_server_emitters(
    spawner: ParticleSpawner,
    particle_effects: Res<ParticleEffects>,
    mut emitters: ResMut<ServerParticleEmitters>,
    mut deleted_emitters: MessageReader<messages::DeleteParticleEmitter>,
    mut new_emitters: MessageReader<messages::ParticleEmitter>,
    mut rng: Local<utils::Rng>,
) {
    for deleted_emitter in deleted_emitters.read() {
        emitters.remove(&deleted_emitter.id);
    }

    for new_emitter in new_emitters.read() {
        let Some(effect) = particle_effects.get(new_emitter.effect) else {
            warn!(
                "Received invalid particle effect id: {}",
                new_emitter.effect
            );
            continue;
        };

        let [min, max] = new_emitter.interval;
        if !(min >= 0.001 && max >= min && Duration::try_from_secs_f32(max).is_ok()) {
            warn!(
                "Received invalid particle emitter interval: [{}, {}]",
                min, max
            );
            continue;
        }

        emitters.insert(
            new_emitter.id,
            ParticleEmitter {
                effect: new_emitter.effect,
                position: new_emitter.position,
                rotation: new_emitter.rotation,
                material: spawner.material(&effect.material, new_emitter.texture.as_deref()),
                color: LinearRgba::from_vec4(new_emitter.color),
                interval: new_emitter.interval,
                timer: ParticleEmitter::new_timer(new_emitter.interval, &mut rng),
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
fn simulate_particles(
    mut spawner: ParticleSpawner,
    particle_effects: Res<ParticleEffects>,
    origin: Res<Origin>,
    world_map: Res<WorldMap>,
    time: Res<Time>,
    blocks: Res<Blocks>,
    height_map: Res<HeightMap>,
    settings: Res<ParticleSettings>,
    camera: Query<&GlobalTransform, With<MainCamera>>,
    mut rng: Local<utils::Rng>,
    mut entities: Query<(
        Entity,
        &Particle,
        &mut Transform,
        &mut Velocity,
        &ParticlePhysics,
    )>,
) {
    let Ok(camera) = camera.single() else {
        return;
    };
    let camera_position = camera.translation();

    for (entity, particle, mut transform, mut velocity, physics) in entities.iter_mut() {
        let effect = particle_effects.get(particle.effect_id.unwrap()).unwrap();
        if effect.is_too_far(transform.translation.distance_squared(camera_position)) {
            spawner.commands.entity(entity).despawn();
            continue;
        }

        let block_position =
            BlockPosition(origin.as_ivec3() + transform.translation.floor().as_ivec3());
        let air_velocity = match height_map.is_exposed(block_position) {
            Some(true) => settings.wind + settings.gust(time.elapsed_secs_wrapped()),
            _ => Vec3::ZERO,
        };

        let mass = 1.0;
        let decay = (-physics.friction / mass * time.delta_secs()).exp();
        velocity.0 = air_velocity + (velocity.0 - air_velocity) * decay;
        velocity.0 += physics.acceleration * time.delta_secs();

        spawner.rendering.instances[particle.slot as usize].velocity = velocity.0;

        let delta_time = Vec3A::splat(time.delta_secs());
        let new_position = Vec3A::from(transform.translation + velocity.0 * time.delta_secs());

        if !physics.collision && !effect.can_die() {
            transform.translation = new_position.into();
            continue;
        }

        let block_corner = new_position.floor();
        let block_position = BlockPosition(origin.as_ivec3() + Vec3::from(block_corner).as_ivec3());
        let Some(block_id) = world_map.get_block(&block_position) else {
            transform.translation = new_position.into();
            continue;
        };
        let block = blocks.get_config(block_id);

        let block_aabb = Aabb {
            center: block.aabb().center + block_corner,
            half_extents: block.aabb().half_extents,
        };
        let is_inside = Aabb::new_particle(new_position.into())
            .intersection(&block_aabb)
            .is_some();

        let is_fatal = is_inside && effect.is_fatal_collision(block);
        let is_colliding = is_inside && physics.collision && block.is_solid();
        if !is_fatal && !is_colliding {
            transform.translation = new_position.into();
            continue;
        }

        let mut contact = None;
        let mut move_back = Vec3A::ZERO;
        for directional_velocity in [
            Vec3A::new(0.0, velocity.y, 0.0),
            Vec3A::new(velocity.x, 0.0, velocity.z),
        ] {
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

                if !block_config.is_solid() && !effect.is_fatal_collision(block_config) {
                    continue;
                }

                let backwards_time = overlap / -directional_velocity;
                // Small epsilon to delta time because of precision.
                let valid_axes = backwards_time.cmplt(delta_time + delta_time / 100.0)
                    & backwards_time.cmpgt(Vec3A::ZERO);
                let resolution_axis =
                    Vec3A::select(valid_axes, backwards_time, Vec3A::MIN).max_element();

                let face = if resolution_axis == backwards_time.y {
                    move_back.y = overlap.y + overlap.y / 100.0;
                    velocity.y = 0.0;
                    if overlap.y > 0.0 {
                        BlockFace::Top
                    } else {
                        BlockFace::Bottom
                    }
                } else if resolution_axis == backwards_time.x {
                    move_back.x = overlap.x + overlap.x / 100.0;
                    velocity.x = 0.0;
                    if overlap.x > 0.0 {
                        BlockFace::Right
                    } else {
                        BlockFace::Left
                    }
                } else if resolution_axis == backwards_time.z {
                    move_back.z = overlap.z + overlap.z / 100.0;
                    velocity.z = 0.0;
                    if overlap.z > 0.0 {
                        BlockFace::Front
                    } else {
                        BlockFace::Back
                    }
                } else {
                    continue;
                };

                contact.get_or_insert((block_id, face));
            }
        }

        transform.translation = (new_position + move_back).into();

        if is_fatal {
            spawner.commands.entity(entity).despawn();

            let Some((block_id, face)) = contact else {
                continue;
            };
            let instance = spawner.rendering.instances[particle.slot as usize];

            for contact_effect in effect.contact_effects(block_id) {
                if contact_effect.face == face && rng.next_f32() < contact_effect.chance {
                    let new_effect = particle_effects.get(contact_effect.effect).unwrap();
                    spawner.spawn_effect(
                        &mut rng,
                        new_effect,
                        &new_effect.material,
                        LinearRgba::from_vec4(instance.color),
                        LinearRgba::from_vec4(instance.overlay_color),
                        transform.translation,
                        Quat::IDENTITY,
                        Vec3::ONE,
                    );
                }
            }
        }
    }
}
