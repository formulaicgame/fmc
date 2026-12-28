use std::collections::{HashMap, HashSet};

use crate::bevy::{math::DVec3, prelude::*};
use fmc_protocol::messages;

use crate::{
    assets::AssetSet,
    database::Database,
    networking::Server,
    physics::Collider,
    transform::{GlobalTransform, Transform, TransformSystems},
    visibility::{EntityMap, Observers, Visibility, VisibilitySystems},
    world::{ChunkSubscriptionEvent, ChunkSubscriptions, chunk::ChunkPosition},
};

pub const MODEL_PATH: &str = "./assets/client/textures/models/";

// Unique identifier for each model instance. Derived from the model's entity
pub type ModelId = u32;
// Shared identifier for each unique model. Each model in MODEL_PATH gets a unique id.
pub type ModelAssetId = u32;

pub struct ModelPlugin;
impl Plugin for ModelPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreStartup, load_models.in_set(AssetSet::Models))
            .add_systems(
                PostUpdate,
                (
                    //update_model_assets,
                    send_animations,
                    send_color,
                    remove_models.after(send_model_transform),
                    send_model_transform.after(TransformSystems::Propagate),
                    (send_models, send_models_on_chunk_subscription)
                        .before(send_animations)
                        .after(TransformSystems::Propagate),
                    send_bones
                        .after(send_models)
                        .after(send_models_on_chunk_subscription),
                )
                    .in_set(ModelSystems)
                    .after(VisibilitySystems),
            );
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, SystemSet)]
pub struct ModelSystems;

pub(crate) fn load_models(mut commands: Commands, database: Res<Database>) {
    let directory = std::fs::read_dir(MODEL_PATH).expect(&format!(
        "Could not read files from model directory, make sure it is present at '{}'.",
        &MODEL_PATH
    ));

    // Instead of going 'load models from db -> read the files we need from directory' we go 'read
    // all files to configurations -> match to db models'. This is because only the file stem
    // is stored .e.g. model_name.gltf -> model_name, which makes it hard to reconstruct as a path
    // since the extension can be any of gltf/glb/json.
    // As a side effect, this allows changing the file type after the model has been registered as
    // part of a world.
    let mut model_configs = HashMap::with_capacity(directory.size_hint().0);

    for dir_entry in directory {
        let path = match dir_entry {
            Ok(d) => d.path(),
            Err(e) => panic!("Failed to read the filename of a model, Error: {}", e),
        };

        let Some(extension) = path.extension() else {
            panic!(
                "Invalid model file at '{}', the file is missing a file extension.",
                path.display()
            )
        };

        let mut config = ModelConfig {
            // XXX: We change the id to the correct one when moving the configs into Models.
            id: 0,
            animations: HashMap::new(),
            collider: Collider::default(),
            meshes: Vec::new(),
            bones: HashMap::new(),
        };

        if extension == "json" {
            // Block models can be defined through json files.
            config.collider =
                Collider::from_min_max(DVec3::new(-0.5, 0.0, -0.5), DVec3::new(0.5, 1.0, 0.5));

            // TODO: Remove and define in the json file. Let them have parents so you don't have to
            // copy the animations all over. There is probably even some reason to have a custom
            // format for models beyond gltf.
            config.animations.insert("left_click".to_owned(), 0);
            config.animations.insert("equip".to_owned(), 1);
            config.animations.insert("dropped".to_owned(), 2);
        } else if extension == "glb" || extension == "gltf" {
            let (gltf, buffers, _) = match gltf::import(&path) {
                Ok(m) => m,
                Err(e) => panic!(
                    "Failed to open gltf model at: {}\nError: {}",
                    path.display(),
                    e
                ),
            };

            let mut min = Vec3::MAX;
            let mut max = Vec3::MIN;

            for node in gltf.nodes() {
                if let Some(name) = node.name() {
                    config.bones.insert(name.to_owned(), node.index());
                }

                let Some(mesh) = node.mesh() else { continue };

                let translation = Vec3::from_array(node.transform().decomposed().0);

                let mut model_mesh = ModelMesh::default();
                for primitive in mesh.primitives() {
                    let reader = primitive.reader(|buffer| Some(&buffers[buffer.index()]));
                    if let Some(iter) = reader.read_positions() {
                        for vertex in iter {
                            let vertex = Vec3::from_array(vertex) + translation;
                            model_mesh.vertices.push(vertex.to_array());
                        }
                    }

                    if let Some(indices) = reader.read_indices() {
                        match indices {
                            gltf::mesh::util::ReadIndices::U8(indices) => {
                                model_mesh.indices.extend(indices.map(|index| index as u32))
                            }
                            gltf::mesh::util::ReadIndices::U16(indices) => {
                                model_mesh.indices.extend(indices.map(|index| index as u32))
                            }
                            gltf::mesh::util::ReadIndices::U32(indices) => {
                                model_mesh.indices.extend(indices)
                            }
                        }
                    }

                    if let Some(normals) = reader.read_normals() {
                        model_mesh.normals.extend(normals);
                    }

                    if let Some(uvs) = reader.read_tex_coords(0) {
                        match uvs {
                            gltf::mesh::util::ReadTexCoords::F32(iter) => {
                                model_mesh.uvs.extend(iter)
                            }
                            // TODO: Idk what to do with the others
                            _ => (),
                        }
                    }

                    let bounds = primitive.bounding_box();
                    min = min.min(Vec3::from_array(bounds.min) + translation);
                    max = max.max(Vec3::from_array(bounds.max) + translation);
                }

                config.meshes.push(model_mesh);
            }

            config.collider = Collider::from_min_max(min.as_dvec3(), max.as_dvec3());

            for animation in gltf.animations() {
                if let Some(name) = animation.name() {
                    config
                        .animations
                        .insert(name.to_owned(), animation.index() as u32);
                }
            }
        } else {
            panic!("Invalid model");
        }

        // TODO: These unwraps can probably fail
        let name = path.file_stem().unwrap().to_str().unwrap().to_lowercase();

        model_configs.insert(name, config);
    }

    let model_asset_ids = database.load_model_asset_ids();

    let mut models = Models {
        configs: Vec::with_capacity(model_asset_ids.len()),
        ids: HashMap::with_capacity(model_asset_ids.len()),
    };

    for (model_asset_id, model_name) in model_asset_ids.into_iter().enumerate() {
        let Some(mut config) = model_configs.remove(&model_name) else {
            panic!(
                "Missing model '{}', make sure it exists at '{}' as a gltf/glb/json file",
                model_name, MODEL_PATH
            );
        };

        let id = model_asset_id as ModelAssetId;
        config.id = id;
        models.configs.push(config);

        models.ids.insert(model_name, id);
    }

    commands.insert_resource(models);
}

// TODO: Setting the default move animation is almost always something you want to do, but only on
// initial spawn. Maybe introduce a transient component in this bundle that can be removed when
// added.
// TODO: With "custom" this is almost 200 bytes per model
#[derive(Component)]
#[require(
    Visibility,
    AnimationPlayer,
    Transform,
    ChunkPosition,
    Observers,
    ModelColor,
    ModelBones
)]
pub enum Model {
    Asset(ModelAssetId),
    Custom {
        /// Mesh Indices
        mesh_indices: Vec<u32>,
        /// Mesh vertices
        mesh_vertices: Vec<[f32; 3]>,
        /// Mesh normals
        mesh_normals: Vec<[f32; 3]>,
        /// Texture uvs
        mesh_uvs: Option<Vec<[f32; 2]>>,
        /// Color texture of the mesh
        material_color_texture: Option<String>,
        /// Texture used for parallax mapping
        material_parallax_texture: Option<String>,
        /// Alpha blend mode, 0 = Opaque, 1 = mask, 2 = blend
        material_alpha_mode: u8,
        /// Alpha channel cutoff if the blend mode is Mask
        material_alpha_cutoff: f32,
        /// Render mesh from both sides
        material_double_sided: bool,
    },
}

/// Attach the model to a bone of the parent's model.
#[derive(Component, Clone, Copy)]
pub struct BoneAttachment {
    pub bone_id: usize,
}

#[derive(Component)]
pub struct ModelColor {
    layers: HashMap<&'static str, Vec4>,
    sent: Vec4,
}

impl ModelColor {
    pub fn get(&self, layer: &'static str) -> Option<Vec4> {
        self.layers.get(layer).copied()
    }

    pub fn set(&mut self, layer: &'static str, color: Vec4) {
        self.layers.insert(layer, color);
    }

    pub fn remove(&mut self, layer: &'static str) {
        self.layers.remove(layer);
    }

    fn combined(&self) -> Vec4 {
        self.layers
            .values()
            .fold(Vec4::ONE, |combined, color| combined * *color)
    }
}

impl Default for ModelColor {
    fn default() -> Self {
        Self {
            layers: HashMap::new(),
            sent: Vec4::ONE,
        }
    }
}

/// Visibility and transform overrides for the bones of a model. Bones are identified by their
/// index, see [ModelConfig::bones].
#[derive(Component, Default)]
pub struct ModelBones {
    bones: HashMap<usize, Bone>,
    changed: HashSet<usize>,
}

impl ModelBones {
    pub fn visibility(&self, bone: usize) -> bool {
        self.bones.get(&bone).is_none_or(|bone| bone.visible)
    }

    pub fn set_visibility(&mut self, bone: usize, visible: bool) {
        self.get_or_insert(bone).visible = visible;
        self.changed.insert(bone);
    }

    pub fn transform(&self, bone: usize) -> Option<&Transform> {
        self.bones.get(&bone)?.transform.as_ref()
    }

    pub fn set_transform(&mut self, bone: usize, transform: Transform) {
        self.get_or_insert(bone).transform = Some(transform);
        self.changed.insert(bone);
    }

    fn get_or_insert(&mut self, bone: usize) -> &mut Bone {
        self.bones.entry(bone).or_insert_with(|| Bone {
            index: bone,
            visible: true,
            transform: None,
        })
    }

    fn clear(&mut self) {
        self.bones.clear();
        self.changed.clear();
    }

    fn has_changes(&self) -> bool {
        !self.changed.is_empty()
    }
}

struct Bone {
    index: usize,
    visible: bool,
    transform: Option<Transform>,
}

impl Bone {
    fn to_message(&self, model_id: u32) -> messages::ModelBone {
        messages::ModelBone {
            model_id,
            bone: self.index,
            visible: self.visible,
            transform: self.transform.as_ref().map(|transform| {
                (
                    transform.translation.as_vec3(),
                    transform.rotation.as_quat(),
                    transform.scale.as_vec3(),
                )
            }),
        }
    }
}

pub enum Animation {
    Play {
        animation_index: u32,
        restart: bool,
        repeat: bool,
        transition: Option<(u32, f32)>,
    },
    Stop {
        animation_index: u32,
    },
}

impl Animation {
    fn index(&self) -> u32 {
        match self {
            Self::Play {
                animation_index, ..
            }
            | Self::Stop { animation_index } => *animation_index,
        }
    }

    #[track_caller]
    pub fn repeat(&mut self) -> &mut Self {
        let Self::Play { repeat, .. } = self else {
            panic!("'repeat' can only be used when playing an animation");
        };
        *repeat = true;
        self
    }

    #[track_caller]
    pub fn restart(&mut self) -> &mut Self {
        let Self::Play { restart, .. } = self else {
            panic!("'restart' can only be used when playing an animation");
        };
        *restart = true;
        self
    }

    #[track_caller]
    pub fn transition(&mut self, from: u32, duration: f32) -> &mut Self {
        let Self::Play { transition, .. } = self else {
            panic!("'transition' can only be used when playing an animation");
        };
        *transition = Some((from, duration));
        self
    }
}

#[derive(Component, Default)]
pub struct AnimationPlayer {
    // The entity of the model being animated, if None, defaults to the entity the animation player
    // is part of.
    target: Option<Entity>,
    // New animations
    animation_queue: Vec<Animation>,
    // Animations that are playing
    playing: Vec<Animation>,
}

impl AnimationPlayer {
    pub fn play(&mut self, animation_index: u32) -> &mut Animation {
        self.animation_queue.push(Animation::Play {
            animation_index,
            restart: false,
            repeat: false,
            transition: None,
        });
        self.animation_queue.last_mut().unwrap()
    }

    pub fn finish(&mut self, animation_index: u32) {
        self.play(animation_index);
    }

    /// Stops the animation immediately.
    pub fn stop(&mut self, animation_index: u32) {
        self.animation_queue
            .push(Animation::Stop { animation_index });
    }

    pub fn set_target(&mut self, target: Entity) {
        self.target = Some(target);
    }
}

#[derive(Default)]
pub struct ModelMesh {
    pub vertices: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

// TODO: Needs reference to name so it can be printed in error messages
pub struct ModelConfig {
    pub id: ModelAssetId,
    // Map from animation name (as stored in the gltf file) to its index
    pub animations: HashMap<String, u32>,
    pub collider: Collider,
    pub meshes: Vec<ModelMesh>,
    pub bones: HashMap<String, usize>,
}

// The models are stored as an IndexMap where the index corresponds to the model's asset id.
#[derive(Resource)]
pub struct Models {
    configs: Vec<ModelConfig>,
    ids: HashMap<String, ModelAssetId>,
}

impl Models {
    #[track_caller]
    pub fn get_config_by_name(&self, name: &str) -> Option<&ModelConfig> {
        let id = self.ids.get(name)?;
        return self.configs.get(*id as usize);
    }

    pub fn get_config(&self, id: &ModelAssetId) -> &ModelConfig {
        &self.configs[*id as usize]
    }

    pub fn get_id(&self, name: &str) -> Option<ModelAssetId> {
        return self.ids.get(name).cloned();
    }

    pub fn ids(&self) -> &HashMap<String, ModelAssetId> {
        return &self.ids;
    }

    pub fn configs(&self) -> &Vec<ModelConfig> {
        return &self.configs;
    }
}

fn remove_models(
    net: Res<Server>,
    entity_map: Res<EntityMap>,
    chunk_subscriptions: Res<ChunkSubscriptions>,
    mut deleted_models: RemovedComponents<Model>,
) {
    for entity in deleted_models.read() {
        let Some(chunk_position) = entity_map.chunk_position(&entity) else {
            // TODO: This if condition can be removed, I just want to test for a while that I didn't
            // mess up.
            error!("Despawned model was not entered in the entity map, this should never happen.");
            continue;
        };

        if let Some(subs) = chunk_subscriptions.get_subscribers(&chunk_position) {
            net.send_many(
                subs,
                messages::Model::Delete {
                    model_id: entity.index_u32(),
                },
            );
        }
    }
}

// TODO: Split position, rotation and scale into packets?
fn send_model_transform(
    net: Res<Server>,
    chunk_subscriptions: Res<ChunkSubscriptions>,
    model_query: Query<
        (
            Entity,
            &Transform,
            &GlobalTransform,
            &Visibility,
            Ref<Model>,
        ),
        Changed<Transform>,
    >,
) {
    for (entity, transform, global_transform, visibility, change_tracker) in model_query.iter() {
        let chunk_position = ChunkPosition::from(global_transform.translation());

        if !visibility.is_visible() || change_tracker.is_added() {
            continue;
        }

        let subs = match chunk_subscriptions.get_subscribers(&chunk_position) {
            Some(subs) => subs,
            None => continue,
        };

        net.send_many(
            subs,
            messages::ModelTransform {
                model_id: entity.index_u32(),
                position: transform.translation,
                rotation: transform.rotation.as_quat(),
                scale: transform.scale.as_vec3(),
            },
        );
    }
}

// TODO: I'm not entirely sure what the purpose of this was. Why not just replace the model?
fn update_model_assets(
    net: Res<Server>,
    chunk_subscriptions: Res<ChunkSubscriptions>,
    model_query: Query<(Entity, Ref<Model>, &Observers, &Transform, &Visibility), Changed<Model>>,
) {
    for (entity, model, observers, transform, visibility) in model_query.iter() {
        if !visibility.is_visible() || model.is_added() {
            continue;
        }

        let Model::Asset(model_id) = *model else {
            continue;
        };

        let chunk_pos = ChunkPosition::from(transform.translation);

        let subs = match chunk_subscriptions.get_subscribers(&chunk_pos) {
            Some(subs) => subs,
            None => continue,
        };

        net.send_many(
            observers.filter(subs),
            messages::ModelUpdateAsset {
                model_id: entity.index_u32(),
                asset: model_id,
            },
        );
    }
}

// TODO: Animations must be sent
fn send_models(
    net: Res<Server>,
    chunk_subscriptions: Res<ChunkSubscriptions>,
    model_query: Query<
        (
            Entity,
            Option<&ChildOf>,
            &Model,
            &Visibility,
            &Observers,
            &ModelColor,
            &ModelBones,
            Option<&BoneAttachment>,
            &Transform,
            &GlobalTransform,
        ),
        Or<(Changed<Visibility>, Changed<Model>)>,
    >,
) {
    for (
        entity,
        maybe_parent,
        model,
        visibility,
        observers,
        color,
        bones,
        maybe_bone,
        transform,
        global_transform,
    ) in model_query.iter()
    {
        let chunk_pos = ChunkPosition::from(global_transform.translation());
        let subs = match chunk_subscriptions.get_subscribers(&chunk_pos) {
            Some(subs) => subs,
            None => continue,
        };

        if visibility.is_visible() {
            match model {
                Model::Asset(model_id) => {
                    net.send_many(
                        observers.filter(subs),
                        messages::Model::Spawn {
                            model_id: entity.index_u32(),
                            parent_id: maybe_parent.map(|p| p.parent().index_u32()),
                            parent_bone: maybe_bone.map(|b| b.bone_id),
                            position: transform.translation,
                            rotation: transform.rotation.as_quat(),
                            scale: transform.scale.as_vec3(),
                            asset: *model_id,
                        },
                    );
                }
                Model::Custom {
                    mesh_indices,
                    mesh_vertices,
                    mesh_normals,
                    material_color_texture,
                    mesh_uvs,
                    material_parallax_texture,
                    material_alpha_mode,
                    material_alpha_cutoff,
                    material_double_sided,
                } => net.send_many(
                    observers.filter(subs),
                    messages::CustomModel {
                        model_id: entity.index_u32(),
                        parent_id: maybe_parent.map(|p| p.parent().index_u32()),
                        parent_bone: maybe_bone.map(|b| b.bone_id),
                        position: transform.translation,
                        rotation: transform.rotation.as_quat(),
                        scale: transform.scale.as_vec3(),
                        mesh_indices: mesh_indices.clone(),
                        mesh_vertices: mesh_vertices.clone(),
                        mesh_normals: mesh_normals.clone(),
                        mesh_uvs: mesh_uvs.clone(),
                        material_color_texture: material_color_texture.clone(),
                        material_parallax_texture: material_parallax_texture.clone(),
                        material_alpha_mode: *material_alpha_mode,
                        material_alpha_cutoff: *material_alpha_cutoff,
                        material_double_sided: *material_double_sided,
                    },
                ),
            }

            if color.combined() != Vec4::ONE {
                net.send_many(
                    observers.filter(subs),
                    messages::ModelColor {
                        model_id: entity.index_u32(),
                        color: color.combined(),
                    },
                );
            }

            for bone in bones.bones.values() {
                net.send_many(observers.filter(subs), bone.to_message(entity.index_u32()));
            }
        } else {
            net.send_many(
                observers.filter(subs),
                messages::Model::Delete {
                    model_id: entity.index_u32(),
                },
            );
        }
    }
}

fn send_models_on_chunk_subscription(
    net: Res<Server>,
    entity_map: Res<EntityMap>,
    model_query: Query<(
        Option<&ChildOf>,
        &Model,
        &Observers,
        &AnimationPlayer,
        &ModelBones,
        &Transform,
        &Visibility,
        Option<&BoneAttachment>,
    )>,
    mut chunk_sub_events: MessageReader<ChunkSubscriptionEvent>,
) {
    for chunk_sub in chunk_sub_events.read() {
        for entity in entity_map.iter_entities(&chunk_sub.chunk_position) {
            let Ok((
                maybe_parent,
                model,
                observers,
                animation_player,
                bones,
                transform,
                visibility,
                maybe_bone,
            )) = model_query.get(entity)
            else {
                continue;
            };

            if !visibility.is_visible() || !observers.is_included(chunk_sub.player_entity) {
                continue;
            }

            match model {
                Model::Asset(model_id) => {
                    net.send_one(
                        chunk_sub.player_entity,
                        messages::Model::Spawn {
                            parent_id: maybe_parent.map(|p| p.parent().index_u32()),
                            parent_bone: maybe_bone.map(|b| b.bone_id),
                            model_id: entity.index_u32(),
                            asset: *model_id,
                            position: transform.translation,
                            rotation: transform.rotation.as_quat(),
                            scale: transform.scale.as_vec3(),
                        },
                    );
                }
                Model::Custom {
                    mesh_indices,
                    mesh_vertices,
                    mesh_normals,
                    material_color_texture,
                    mesh_uvs,
                    material_parallax_texture,
                    material_alpha_mode,
                    material_alpha_cutoff,
                    material_double_sided,
                } => net.send_one(
                    chunk_sub.player_entity,
                    messages::CustomModel {
                        model_id: entity.index_u32(),
                        parent_id: maybe_parent.map(|p| p.parent().index_u32()),
                        parent_bone: maybe_bone.map(|b| b.bone_id),
                        position: transform.translation,
                        rotation: transform.rotation.as_quat(),
                        scale: transform.scale.as_vec3(),
                        mesh_indices: mesh_indices.clone(),
                        mesh_vertices: mesh_vertices.clone(),
                        mesh_normals: mesh_normals.clone(),
                        mesh_uvs: mesh_uvs.clone(),
                        material_color_texture: material_color_texture.clone(),
                        material_parallax_texture: material_parallax_texture.clone(),
                        material_alpha_mode: *material_alpha_mode,
                        material_alpha_cutoff: *material_alpha_cutoff,
                        material_double_sided: *material_double_sided,
                    },
                ),
            }

            for animation in animation_player.playing.iter() {
                let Animation::Play {
                    animation_index,
                    restart,
                    repeat,
                    transition,
                } = *animation
                else {
                    unreachable!();
                };

                net.send_one(
                    chunk_sub.player_entity,
                    messages::ModelAnimation::Start {
                        model_id: animation_player.target.unwrap_or(entity).index_u32(),
                        animation_index,
                        restart,
                        repeat,
                        transition,
                    },
                );
            }

            for bone in bones.bones.values() {
                net.send_one(chunk_sub.player_entity, bone.to_message(entity.index_u32()));
            }
        }
    }
}

fn send_bones(
    net: Res<Server>,
    chunk_subscriptions: Res<ChunkSubscriptions>,
    mut model_query: Query<
        (
            Entity,
            &Model,
            &mut ModelBones,
            &Visibility,
            &Observers,
            &GlobalTransform,
        ),
        Changed<ModelBones>,
    >,
) {
    for (entity, model, bones, visibility, observers, global_transform) in model_query.iter_mut() {
        if !bones.has_changes() || !visibility.is_visible() {
            continue;
        }

        let bones = bones.into_inner();

        if matches!(model, Model::Custom { .. }) {
            warn!("Tried to set the bones of a custom model, custom models don't have bones.");
            bones.clear();
            continue;
        }

        let chunk_position = ChunkPosition::from(global_transform.translation());
        let Some(subs) = chunk_subscriptions.get_subscribers(&chunk_position) else {
            bones.changed.clear();
            continue;
        };

        let model_id = entity.index_u32();

        for bone_index in bones.changed.drain() {
            let Some(bone) = bones.bones.get(&bone_index) else {
                continue;
            };
            net.send_many(observers.filter(subs), bone.to_message(model_id));
        }
    }
}

fn send_animations(
    net: Res<Server>,
    chunk_subscriptions: Res<ChunkSubscriptions>,
    mut animation_query: Query<
        (Entity, &mut AnimationPlayer, &Observers, &GlobalTransform),
        Changed<AnimationPlayer>,
    >,
) {
    for (entity, animation_player, observers, global_transform) in animation_query.iter_mut() {
        let chunk_position = ChunkPosition::from(global_transform.translation());
        let subs = chunk_subscriptions.get_subscribers(&chunk_position);

        // split borrow
        let animation_player = animation_player.into_inner();

        for animation in animation_player.animation_queue.drain(..) {
            let model_id = animation_player.target.unwrap_or(entity).index_u32();
            let message = match animation {
                Animation::Play {
                    animation_index,
                    restart,
                    repeat,
                    transition,
                } => messages::ModelAnimation::Start {
                    model_id,
                    animation_index,
                    restart,
                    repeat,
                    transition,
                },
                Animation::Stop { animation_index } => messages::ModelAnimation::Stop {
                    model_id,
                    animation_index,
                },
            };

            if let Some(subs) = subs {
                net.send_many(observers.filter(subs), message);
            }

            let from = match animation {
                Animation::Play { transition, .. } => transition.map(|(from, _)| from),
                Animation::Stop { .. } => None,
            };

            // TODO: It makes sense for the animation player to take care of this internally as the
            // animations are queued, but we return an Animation from ::play, which you further chain
            // .repeat() an so on. Animation doesn't have &mut self on AnimationPlayer anymore by then.
            // The Animation enum itself isn't optimal. repeat etc has to guard against calling it
            // on Animation::Stop because a consumer can construct it on their own.
            animation_player.playing.retain(|playing| {
                playing.index() != animation.index() && Some(playing.index()) != from
            });

            if let Animation::Play { .. } = animation {
                animation_player.playing.push(animation);
            }
        }
    }
}

fn send_color(
    net: Res<Server>,
    chunk_subscriptions: Res<ChunkSubscriptions>,
    mut color_query: Query<(Entity, &mut ModelColor, &GlobalTransform), Changed<ModelColor>>,
) {
    for (entity, mut color, transform) in color_query.iter_mut() {
        let combined = color.combined();
        if combined == color.sent {
            continue;
        }
        color.sent = combined;

        let chunk_position = ChunkPosition::from(transform.translation());

        let Some(subs) = chunk_subscriptions.get_subscribers(&chunk_position) else {
            continue;
        };

        net.send_many(
            subs,
            messages::ModelColor {
                model_id: entity.index_u32(),
                color: combined,
            },
        )
    }
}
