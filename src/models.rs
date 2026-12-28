use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use bevy::{
    animation::{ActiveAnimation, AnimatedBy, RepeatAnimation},
    asset::RenderAssetUsages,
    camera::primitives::{Aabb, MeshAabb},
    gltf::{Gltf, GltfNode},
    light::NotShadowCaster,
    math::DVec3,
    mesh::Indices,
    prelude::*,
    world_serialization::WorldInstanceReady,
};
use fmc_protocol::messages;

use crate::{
    assets::models::{Model, Models},
    game_state::GameState,
    networking::NetworkClient,
    rendering::materials::ModelMaterial,
    world::{MovesWithOrigin, Origin},
};

pub struct ModelPlugin;
impl Plugin for ModelPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(ModelEntities::default())
            .add_observer(on_model_spawn)
            .add_systems(
                PostUpdate,
                (advance_transitions, expire_completed_transitions),
            )
            .add_systems(
                Update,
                (
                    handle_normal_models,
                    handle_custom_models,
                    update_model_asset,
                    //render_aabb,
                    handle_model_transforms,
                    handle_model_bones,
                    handle_model_color,
                    interpolation,
                    //advance_transitions,
                    play_animations.after(handle_normal_models),
                )
                    .run_if(in_state(GameState::Playing)),
            )
            .add_systems(OnEnter(GameState::Launcher), cleanup);
    }
}

fn cleanup(mut commands: Commands, mut models: ResMut<ModelEntities>) {
    for entity in models.drain() {
        commands.entity(entity).despawn();
    }
}

#[derive(Component, Default, Deref, DerefMut, Debug)]
struct Bones(HashMap<usize, Entity>);

// Map of the bones + points all animation targets to one central AnimationPlayer at the root entity.
fn on_model_spawn(
    scene: On<WorldInstanceReady>,
    mut commands: Commands,
    models: Res<Models>,
    gltf_nodes: Res<Assets<GltfNode>>,
    gltfs: Res<Assets<Gltf>>,
    children: Query<&Children>,
    mut animation_targets: Query<(&Name, Option<&mut AnimatedBy>)>,
    model_query: Query<&Model, With<AnimationPlayer>>,
) {
    fn traverse_bones(
        root: Entity,
        child: Entity,
        bones: &mut Bones,
        gltf: &Gltf,
        gltf_nodes: &Assets<GltfNode>,
        children: &Query<&Children>,
        animation_targets: &mut Query<(&Name, Option<&mut AnimatedBy>)>,
    ) {
        if let Ok((name, mut maybe_animation_player)) = animation_targets.get_mut(child) {
            if let Some(animation_player) = &mut maybe_animation_player {
                animation_player.0 = root;
            }

            if let Some(node_handle) = gltf.named_nodes.get(name.as_str()) {
                let node = gltf_nodes.get(node_handle).unwrap();
                bones.insert(node.index, child);
            }
        }

        if let Ok(node_children) = children.get(child) {
            for node_child in node_children {
                traverse_bones(
                    root,
                    *node_child,
                    bones,
                    gltf,
                    gltf_nodes,
                    children,
                    animation_targets,
                );
            }
        }
    }

    let root_entity = scene.entity;
    let Ok(Model::Asset(id)) = model_query.get(root_entity) else {
        return;
    };

    let model_config = models.get_config(id).unwrap();

    let gltf = gltfs.get(&model_config.gltf_handle).unwrap();

    let mut bones = Bones::default();
    traverse_bones(
        root_entity,
        root_entity,
        &mut bones,
        &gltf,
        &gltf_nodes,
        &children,
        &mut animation_targets,
    );

    commands.entity(root_entity).try_insert(bones);
}

// Copy of bevy's AnimationTransitions. We use 'play' instead of 'start' so animations that are
// fading out continue if swapped back to instead of restart from the beginning.
#[derive(Component, Default, Reflect)]
#[reflect(Component, Default)]
pub struct AnimationTransitions {
    transitions: Vec<AnimationTransition>,
}

// This is needed since `#[derive(Clone)]` does not generate optimized `clone_from`.
impl Clone for AnimationTransitions {
    fn clone(&self) -> Self {
        Self {
            transitions: self.transitions.clone(),
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.transitions.clone_from(&source.transitions);
    }
}

/// An animation that is being faded out as part of a transition
#[derive(Debug, Clone, Copy, Reflect)]
pub struct AnimationTransition {
    /// The current weight. Starts at 1.0 and goes to 0.0 during the fade-out.
    current_weight: f32,
    /// How much to decrease `current_weight` per second
    weight_decline_per_sec: f32,
    /// The animation that is being faded out
    from: AnimationNodeIndex,
    to: AnimationNodeIndex,
}

impl AnimationTransitions {
    /// Creates a new [`AnimationTransitions`] component, ready to be added to
    /// an entity with an [`AnimationPlayer`].
    pub fn new() -> AnimationTransitions {
        AnimationTransitions::default()
    }

    pub fn play<'p>(
        &mut self,
        player: &'p mut AnimationPlayer,
        animation: AnimationNodeIndex,
    ) -> &'p mut ActiveAnimation {
        // If already transitioning away from this animation, cancel the transition.
        self.transitions
            .retain(|transition| transition.from != animation);

        player.play(animation)
    }

    pub fn transition<'p>(
        &mut self,
        player: &'p mut AnimationPlayer,
        from: AnimationNodeIndex,
        to: AnimationNodeIndex,
        duration: Duration,
    ) -> &'p mut ActiveAnimation {
        if from != to {
            self.transitions
                .retain(|transition| transition.from != from);

            for transition in self.transitions.iter_mut() {
                if transition.to == from {
                    transition.to = to;
                }
            }

            if let Some(old_animation) = player.animation(from) {
                self.transitions.push(AnimationTransition {
                    current_weight: old_animation.weight(),
                    weight_decline_per_sec: 1.0 / duration.as_secs_f32(),
                    from,
                    to,
                });
            }
        }

        self.play(player, to)
    }
}

/// A system that alters the weight of currently-playing transitions based on
/// the current time and decline amount.
pub fn advance_transitions(
    mut query: Query<(&mut AnimationTransitions, &mut AnimationPlayer)>,
    time: Res<Time>,
) {
    for (mut animation_transitions, mut player) in query.iter_mut() {
        for transition in animation_transitions.transitions.iter_mut() {
            // Decrease weight.
            transition.current_weight = (transition.current_weight
                - transition.weight_decline_per_sec * time.delta_secs())
            .max(0.0);
        }

        // Update weight.
        for (index, animation) in player.playing_animations_mut() {
            let mut weight = 1.0;
            for transition in animation_transitions.transitions.iter() {
                if transition.from == *index {
                    weight = transition.current_weight;
                    break;
                }
                if transition.to == *index {
                    weight -= transition.current_weight;
                }
            }
            animation.set_weight(weight.max(0.0));
        }
    }
}

/// A system that removed transitions that have completed from the
/// [`AnimationTransitions`] object.
pub fn expire_completed_transitions(
    mut query: Query<(&mut AnimationTransitions, &mut AnimationPlayer)>,
) {
    for (mut animation_transitions, mut player) in query.iter_mut() {
        animation_transitions.transitions.retain(|transition| {
            let expire = transition.current_weight <= 0.0;
            if expire {
                player.stop(transition.from);
            }
            !expire
        });
    }
}

/// Map from server model id to entity
#[derive(Resource, Default)]
pub struct ModelEntities {
    id2entity: HashMap<u32, Entity>,
    entity2id: HashMap<Entity, u32>,
}

impl ModelEntities {
    fn insert(&mut self, model_id: u32, entity: Entity) {
        self.id2entity.insert(model_id, entity);
        self.entity2id.insert(entity, model_id);
    }

    fn remove(&mut self, model_id: u32) -> Option<Entity> {
        let entity = self.id2entity.remove(&model_id)?;
        self.entity2id.remove(&entity);
        Some(entity)
    }

    pub fn get_entity(&self, model_id: &u32) -> Option<Entity> {
        self.id2entity.get(model_id).cloned()
    }

    pub fn get_model_id(&self, entity: &Entity) -> Option<u32> {
        self.entity2id.get(entity).cloned()
    }

    pub fn drain(&mut self) -> Vec<Entity> {
        self.id2entity.clear();
        self.entity2id.drain().map(|(k, _)| k).collect()
    }
}

// Stores child models until they can be spawned. This is necessary for two reasons:
// The reception order of parents and children is arbitrary because of how bevy works. The server
// can't iterate over models in insertion order, so the client has to wait for the parent to arrive
// sometimes.
// Even if they arrive in the correct order, if the child is to be placed relative to a parent
// bone, the parent needs time to load the gltf, spawn the scene, and then build the [Bones]. The
// child can only be inserted after all this is done.
#[derive(Deref, DerefMut)]
struct ChildModelCache<M>(HashMap<u32, (Timer, M)>);

impl<M> Default for ChildModelCache<M> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

fn handle_normal_models(
    mut commands: Commands,
    net: Res<NetworkClient>,
    time: Res<Time>,
    origin: Res<Origin>,
    models: Res<Models>,
    gltf_assets: Res<Assets<Gltf>>,
    bones_query: Query<&Bones>,
    mut model_entities: ResMut<ModelEntities>,
    mut model_messages: MessageReader<messages::Model>,
    mut child_cache: Local<ChildModelCache<messages::Model>>,
) {
    for message in model_messages.read() {
        match *message {
            messages::Model::Spawn {
                model_id,
                parent_id,
                position,
                rotation,
                scale,
                asset,
                ..
            } => {
                // Server may send same id with intent to replace, in which case we delete and add anew
                if let Some(old_entity) = model_entities.remove(model_id) {
                    commands.entity(old_entity).despawn();
                }

                if parent_id.is_some() {
                    child_cache.insert(
                        model_id,
                        (Timer::from_seconds(5.0, TimerMode::Once), message.clone()),
                    );
                    continue;
                }

                let Some(model_config) = models.get_config(&asset) else {
                    net.disconnect(format!(
                        "Server sent model asset id that doesn't exist, id: {}",
                        asset,
                    ));
                    return;
                };

                let Some(gltf) = gltf_assets.get(&model_config.gltf_handle) else {
                    continue;
                };

                let entity = commands
                    .spawn((
                        WorldAssetRoot(gltf.scenes[0].clone()),
                        Transform {
                            translation: origin.to_local(position),
                            rotation,
                            scale,
                        },
                        Model::Asset(asset),
                        AnimationGraphHandle(model_config.animation_graph.clone().unwrap()),
                        AnimationPlayer::default(),
                        AnimationTransitions::default(),
                        TransformInterpolator::default(),
                        MovesWithOrigin,
                    ))
                    .id();

                model_entities.insert(model_id, entity);
            }
            messages::Model::Delete { model_id } => {
                child_cache.remove(&model_id);

                if let Some(entity) = model_entities.remove(model_id) {
                    commands.entity(entity).despawn();
                }
            }
        }
    }

    child_cache.retain(|_key, (timer, child_model)| {
        if timer.tick(time.delta()).just_finished() {
            warn!("Failed to spawn child model");
            return false;
        }

        let messages::Model::Spawn {
            model_id,
            parent_id,
            parent_bone,
            position,
            rotation,
            scale,
            asset,
        } = *child_model
        else {
            unreachable!();
        };

        let parent_id = parent_id.unwrap();
        let Some(parent_entity) = model_entities.get_entity(&parent_id) else {
            return true;
        };

        let parent_entity = if let Some(bone_id) = parent_bone {
            let Ok(bones) = bones_query.get(parent_entity) else {
                return true;
            };
            let Some(bone_entity) = bones.get(&bone_id) else {
                warn!("Received invalid model bone");
                return false;
            };
            *bone_entity
        } else {
            parent_entity
        };

        let Some(model_config) = models.get_config(&asset) else {
            net.disconnect(format!(
                "Server sent model asset id that doesn't exist, id: {}",
                asset,
            ));
            return false;
        };

        let Some(gltf) = gltf_assets.get(&model_config.gltf_handle) else {
            warn!("Gltf hasn't been loaded yet");
            return false;
        };

        commands.entity(parent_entity).with_children(|parent| {
            let entity = parent
                .spawn((
                    WorldAssetRoot(gltf.scenes[0].clone()),
                    Transform {
                        translation: position.as_vec3(),
                        rotation,
                        scale,
                    },
                    Model::Asset(asset),
                    AnimationGraphHandle(model_config.animation_graph.clone().unwrap()),
                    AnimationPlayer::default(),
                    AnimationTransitions::default(),
                    TransformInterpolator::default(),
                ))
                .id();

            model_entities.insert(model_id, entity);
        });

        false
    });
}

// TODO: This should really be unnecessary, more robust way needed. Maybe just load all textures at
// startup idk.
//
// The asset server will unload unused assets so we keep them here after first load to minimize
// flickering from loading time.
#[derive(Default, Deref, DerefMut)]
struct TextureCache(HashSet<Handle<Image>>);

fn handle_custom_models(
    asset_server: Res<AssetServer>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut commands: Commands,
    time: Res<Time>,
    origin: Res<Origin>,
    bones_query: Query<&Bones>,
    mut model_entities: ResMut<ModelEntities>,
    mut new_models: MessageReader<messages::CustomModel>,
    mut model_messages: MessageReader<messages::Model>,
    mut child_cache: Local<ChildModelCache<messages::CustomModel>>,
    mut texture_cache: Local<TextureCache>,
) {
    for message in model_messages.read() {
        if let messages::Model::Delete { model_id } = message {
            child_cache.remove(model_id);
        }
    }

    for custom_model in new_models.read() {
        // Server may send same id with intent to replace, in which case we delete and add anew
        if let Some(old_entity) = model_entities.remove(custom_model.model_id) {
            commands.entity(old_entity).despawn();
        }

        if custom_model.parent_id.is_some() {
            child_cache.insert(
                custom_model.model_id,
                (
                    Timer::from_seconds(5.0, TimerMode::Once),
                    custom_model.clone(),
                ),
            );
            continue;
        }

        let (model, mesh, material) = build_custom_model(
            custom_model,
            &asset_server,
            &mut materials,
            &mut meshes,
            &mut texture_cache,
        );

        let entity = commands
            .spawn((
                model,
                mesh,
                material,
                Transform {
                    translation: origin.to_local(custom_model.position),
                    rotation: custom_model.rotation,
                    scale: custom_model.scale,
                },
                AnimationPlayer::default(),
                TransformInterpolator::default(),
                MovesWithOrigin,
            ))
            .id();

        model_entities.insert(custom_model.model_id, entity);
    }

    child_cache.retain(|_key, (timer, custom_model)| {
        if timer.tick(time.delta()).just_finished() {
            warn!("Failed to spawn child model");
            return false;
        }

        let parent_id = custom_model.parent_id.unwrap();
        let Some(parent_entity) = model_entities.get_entity(&parent_id) else {
            return true;
        };

        let parent_entity = if let Some(bone_id) = custom_model.parent_bone {
            let Ok(bones) = bones_query.get(parent_entity) else {
                return true;
            };
            let Some(bone_entity) = bones.get(&bone_id) else {
                warn!("Received invalid model bone");
                return false;
            };
            *bone_entity
        } else {
            parent_entity
        };

        let (model, mesh, material) = build_custom_model(
            custom_model,
            &asset_server,
            &mut materials,
            &mut meshes,
            &mut texture_cache,
        );

        commands.entity(parent_entity).with_children(|parent| {
            let entity = parent
                .spawn((
                    model,
                    mesh,
                    material,
                    Transform {
                        translation: custom_model.position.as_vec3(),
                        rotation: custom_model.rotation,
                        scale: custom_model.scale,
                    },
                    AnimationPlayer::default(),
                    TransformInterpolator::default(),
                ))
                .id();

            model_entities.insert(custom_model.model_id, entity);
        });

        false
    });
}

fn build_custom_model(
    custom_model: &messages::CustomModel,
    asset_server: &AssetServer,
    materials: &mut Assets<StandardMaterial>,
    meshes: &mut Assets<Mesh>,
    texture_cache: &mut TextureCache,
) -> (Model, Mesh3d, MeshMaterial3d<StandardMaterial>) {
    let mut mesh = Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );

    mesh.insert_indices(Indices::U32(custom_model.mesh_indices.clone()));
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, custom_model.mesh_vertices.clone());
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, custom_model.mesh_normals.clone());

    if let Some(texture_uvs) = &custom_model.mesh_uvs {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, texture_uvs.clone());
    }

    const TEXTURE_PATH: &str = "server_assets/active/textures/";

    let base_color_texture = custom_model.material_color_texture.as_ref().map(|path| {
        let handle = asset_server.load(TEXTURE_PATH.to_owned() + &path);
        texture_cache.insert(handle.clone());
        handle
    });

    let depth_map = custom_model.material_parallax_texture.as_ref().map(|path| {
        let handle = asset_server.load(TEXTURE_PATH.to_owned() + &path);
        texture_cache.insert(handle.clone());
        handle
    });

    let material = StandardMaterial {
        base_color_texture,
        depth_map,
        alpha_mode: match custom_model.material_alpha_mode {
            0 => AlphaMode::Opaque,
            1 => AlphaMode::Mask(custom_model.material_alpha_cutoff),
            2 => AlphaMode::Blend,
            // TODO: Disconnect
            _ => AlphaMode::Opaque,
        },
        double_sided: custom_model.material_double_sided,
        ..default()
    };

    (
        Model::Custom {
            aabb: mesh.get_aabb().expect("mesh to have ATTRIBUTE_POSITION"),
        },
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials.add(material)),
    )
}

fn update_model_asset(
    net: Res<NetworkClient>,
    model_entities: Res<ModelEntities>,
    models: Res<Models>,
    gltf_assets: Res<Assets<Gltf>>,
    mut model_query: Query<(&mut WorldAssetRoot, &mut AnimationGraphHandle, &mut Model)>,
    mut asset_updates: MessageReader<messages::ModelUpdateAsset>,
) {
    for asset_update in asset_updates.read() {
        if let Some(entity) = model_entities.get_entity(&asset_update.model_id) {
            let (mut scene, mut animation_graph, mut model) = model_query.get_mut(entity).unwrap();

            let Some(model_config) = models.get_config(&asset_update.asset) else {
                net.disconnect(format!(
                    "Server sent model asset id that doesn't exist, id: {}",
                    asset_update.model_id
                ));
                return;
            };

            *scene = WorldAssetRoot(
                gltf_assets.get(&model_config.gltf_handle).unwrap().scenes[0].clone(),
            );
            *model = Model::Asset(asset_update.asset);
            *animation_graph = AnimationGraphHandle(model_config.animation_graph.clone().unwrap());
        }
    }
}

struct Interpolation {
    progress: f32,
    translation: DVec3,
    rotation: Quat,
    scale: Vec3,
}

impl Default for Interpolation {
    fn default() -> Self {
        Self {
            progress: 1.0,
            translation: DVec3::default(),
            rotation: Quat::default(),
            scale: Vec3::default(),
        }
    }
}

#[derive(Component, Default)]
struct TransformInterpolator {
    // TODO: Convert to SmallVec to avoid the allocation, just linear search when inserting.
    entities: HashMap<Entity, Interpolation>,
}

fn handle_model_transforms(
    model_entities: Res<ModelEntities>,
    mut transform_updates: MessageReader<messages::ModelTransform>,
    mut model_query: Query<&mut TransformInterpolator, With<Model>>,
) {
    for transform_update in transform_updates.read() {
        let Some(model_entity) = model_entities.get_entity(&transform_update.model_id) else {
            continue;
        };

        let Ok(mut interpolator) = model_query.get_mut(model_entity) else {
            continue;
        };

        interpolator.entities.insert(
            model_entity,
            Interpolation {
                progress: 0.0,
                translation: transform_update.position,
                rotation: transform_update.rotation,
                scale: transform_update.scale,
            },
        );
    }
}

fn handle_model_bones(
    time: Res<Time>,
    model_entities: Res<ModelEntities>,
    mut model_messages: MessageReader<messages::Model>,
    mut bone_updates: MessageReader<messages::ModelBone>,
    mut model_query: Query<(&mut TransformInterpolator, &Bones), With<Model>>,
    mut visibility_query: Query<&mut Visibility>,
    mut pending: Local<Vec<(Timer, messages::ModelBone)>>,
) {
    for message in model_messages.read() {
        if let messages::Model::Delete { model_id } = message {
            pending.retain(|(_, update)| update.model_id != *model_id);
        }
    }

    pending.extend(
        bone_updates
            .read()
            .map(|update| (Timer::from_seconds(5.0, TimerMode::Once), update.clone())),
    );

    pending.retain_mut(|(timer, update)| {
        if timer.tick(time.delta()).just_finished() {
            warn!("Failed to apply bone update, the model never finished loading");
            return false;
        }

        let Some(model_entity) = model_entities.get_entity(&update.model_id) else {
            return true;
        };

        let Ok((mut interpolator, bones)) = model_query.get_mut(model_entity) else {
            return true;
        };

        let Some(bone_entity) = bones.get(&update.bone).copied() else {
            warn!("Server tried to update a bone that doesn't exist.");
            return false;
        };

        if let Ok(mut visibility) = visibility_query.get_mut(bone_entity) {
            *visibility = if update.visible {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }

        if let Some((position, rotation, scale)) = update.transform {
            interpolator.entities.insert(
                bone_entity,
                Interpolation {
                    progress: 0.0,
                    translation: position.as_dvec3(),
                    rotation,
                    scale,
                },
            );
        }

        false
    });
}

fn interpolation(
    origin: Res<Origin>,
    mut interpolator_query: Query<&mut TransformInterpolator>,
    mut model_query: Query<(&mut Transform, Has<Model>), Or<(With<Model>, With<Name>)>>,
) {
    for mut interpolator in interpolator_query.iter_mut() {
        for (bone_entity, interpolation) in interpolator.entities.iter_mut() {
            if interpolation.progress >= 1.0 {
                continue;
            }

            // TODO: This is frame dependant, can't have that
            interpolation.progress += 1.0 / 6.0;
            interpolation.progress = interpolation.progress.clamp(0.0, 1.0);

            let Ok((mut transform, is_model)) = model_query.get_mut(*bone_entity) else {
                warn!("Interpolation error: Missing model bone");
                continue;
            };

            let interpolation_transform = Transform {
                translation: if is_model {
                    origin.to_local(interpolation.translation)
                } else {
                    // If it's not a model, it's a bone. They always have local positions.
                    interpolation.translation.as_vec3()
                },
                rotation: interpolation.rotation,
                scale: interpolation.scale,
            };

            let new_transform = Animatable::interpolate(
                &*transform,
                &interpolation_transform,
                interpolation.progress,
            );

            transform.set_if_neq(new_transform);
        }
    }
}

fn play_animations(
    net: Res<NetworkClient>,
    models: Res<Models>,
    model_entities: Res<ModelEntities>,
    mut model_query: Query<
        (&mut Model, &mut AnimationPlayer, &mut AnimationTransitions),
        With<AnimationGraphHandle>,
    >,
    time: Res<Time>,
    mut model_messages: MessageReader<messages::Model>,
    mut animation_events: MessageReader<messages::ModelAnimation>,
    mut pending: Local<Vec<(Timer, messages::ModelAnimation)>>,
) {
    for message in model_messages.read() {
        let (messages::Model::Spawn { model_id, .. } | messages::Model::Delete { model_id }) =
            message;
        pending.retain(|(_, animation)| animation.model_id() != *model_id);
    }

    pending.extend(
        animation_events
            .read()
            .map(|animation| (Timer::from_seconds(5.0, TimerMode::Once), animation.clone())),
    );

    pending.retain_mut(|(timer, animation)| {
        if timer.tick(time.delta()).just_finished() {
            // net.disconnect(
            //     "The server tried to play an animation for an entity that doesn't exist.",
            // );
            warn!("Failed to play animation, the model never finished loading");
            return false;
        }

        let Some(model_entity) = model_entities.get_entity(&animation.model_id()) else {
            return true;
        };

        let (model, mut animation_player, mut transition) =
            model_query.get_mut(model_entity).unwrap();

        let Model::Asset(model_asset_id) = *model else {
            // TODO: Disconnect
            return false;
        };

        let model_config = models.get_config(&model_asset_id).unwrap();

        let Some(animation_index) = model_config.animations.get(animation.index() as usize) else {
            // TODO: Need to print the name of the model in the error message for debugging.
            // net.disconnect(format!(
            //     "The server sent an animation that doesn't exist. Animation index was '{}'",
            //     animation.animation_index
            // ));
            return false;
        };

        let messages::ModelAnimation::Start {
            restart,
            repeat,
            transition: transition_from,
            ..
        } = *animation
        else {
            animation_player.stop(*animation_index);
            return false;
        };

        let active_animation = if let Some((from_animation, duration)) = transition_from {
            let Some(from_animation_index) = model_config.animations.get(from_animation as usize)
            else {
                // TODO: Need to print the name of the model in the error message for debugging.
                // net.disconnect(format!(
                //     "The server sent an animation that doesn't exist. Animation index was '{}'",
                //     animation.animation_index
                // ));
                return false;
            };

            transition.transition(
                &mut animation_player,
                *from_animation_index,
                *animation_index,
                Duration::from_secs_f32(duration),
            )
        } else {
            transition.play(&mut animation_player, *animation_index)
        };

        if active_animation.is_finished() || restart {
            active_animation.replay();
        }

        if repeat {
            active_animation.repeat();
        } else {
            // TODO: It messes up the last frame
            // https://github.com/bevyengine/bevy/issues/10832
            let count = active_animation.completions() + 1;
            active_animation.set_repeat(RepeatAnimation::Count(count));
        }

        false
    });
}

#[derive(Component)]
struct OwnedMaterial;

fn handle_model_color(
    mut commands: Commands,
    net: Res<NetworkClient>,
    children_query: Query<&Children>,
    material_query: Query<(&MeshMaterial3d<ModelMaterial>, Has<OwnedMaterial>)>,
    model_entities: Res<ModelEntities>,
    mut materials: ResMut<Assets<ModelMaterial>>,
    mut color_updates: MessageReader<messages::ModelColor>,
) {
    fn change_color(
        commands: &mut Commands,
        color: Color,
        entity: Entity,
        material_query: &Query<(&MeshMaterial3d<ModelMaterial>, Has<OwnedMaterial>)>,
        children_query: &Query<&Children>,
        materials: &mut Assets<ModelMaterial>,
    ) {
        if let Ok((material_handle, owned)) = material_query.get(entity) {
            if owned {
                let mut material = materials.get_mut(material_handle).unwrap();
                material.base.base_color = color;
            } else {
                let mut material = materials.get(material_handle).unwrap().clone();
                material.base.base_color = color;
                commands
                    .entity(entity)
                    .insert((MeshMaterial3d(materials.add(material)), OwnedMaterial));
            }
        };

        if let Ok(children) = children_query.get(entity) {
            for child in children {
                change_color(
                    commands,
                    color,
                    *child,
                    material_query,
                    children_query,
                    materials,
                );
            }
        }
    }

    for message in color_updates.read() {
        let Some(model_entity) = model_entities.get_entity(&message.model_id) else {
            // TODO: Disconnect
            return;
        };

        change_color(
            &mut commands,
            LinearRgba::from_vec4(message.color).into(),
            model_entity,
            &material_query,
            &children_query,
            &mut materials,
        );
    }
}

fn render_aabb(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
    aabb_query: Query<(Entity, &Aabb, &Transform), (With<Model>, Added<Aabb>)>,
) {
    for (entity, aabb, transform) in aabb_query.iter() {
        let max = aabb.max();
        let min = aabb.min();
        /*
              (2)-----(3)               Y
               | \     | \              |
               |  (1)-----(0) MAX       o---X
               |   |   |   |             \
          MIN (6)--|--(7)  |              Z
                 \ |     \ |
                  (5)-----(4)
        */
        let vertices = vec![
            [max.x, max.y, max.z],
            [min.x, max.y, max.z],
            [min.x, max.y, min.z],
            [max.x, max.y, min.z],
            [max.x, min.y, max.z],
            [min.x, min.y, max.z],
            [min.x, min.y, min.z],
            [max.x, min.y, min.z],
        ];

        let indices = Indices::U32(vec![
            0, 1, 1, 2, 2, 3, 3, 0, // Top
            4, 5, 5, 6, 6, 7, 7, 4, // Bottom
            0, 4, 1, 5, 2, 6, 3, 7, // Verticals
        ]);

        let mut mesh = Mesh::new(
            bevy::render::render_resource::PrimitiveTopology::LineList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vertices.clone());
        mesh.insert_indices(indices);

        let child = commands
            .spawn((
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(materials.add(StandardMaterial {
                    base_color: Color::srgb(0.0, 1.0, 0.0),
                    unlit: true,
                    ..default()
                })),
                Transform {
                    scale: 1.0 / transform.scale,
                    translation: Vec3::new(0.0, 0.0, 0.0),
                    ..default()
                },
                NotShadowCaster,
            ))
            .id();
        commands.entity(entity).add_child(child);
    }
}
