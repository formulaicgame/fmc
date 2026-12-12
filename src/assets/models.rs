use std::path::Path;

use bevy::{
    animation::{AnimatedBy, AnimationTargetId, animated_field},
    asset::RenderAssetUsages,
    camera::primitives::{Aabb, MeshAabb},
    gltf::{Gltf, GltfMesh, GltfNode},
    math::Vec3A,
    mesh::{VertexAttributeValues, skinning::SkinnedMesh},
    platform::collections::HashMap,
    prelude::*,
    render::render_resource::PrimitiveTopology,
};

use fmc_protocol::messages;
use serde::Deserialize;

use crate::{
    assets::{BlockTextures, Materials},
    game_state::GameState,
    networking::NetworkClient,
    rendering::materials::{ModelMaterial, ModelMaterialExtension},
    settings::Settings,
};

const MODEL_PATH: &str = "server_assets/active/textures/models/";
const BLOCK_TEXTURE_PATH: &str = "server_assets/active/textures/blocks/";

// Model asset ids are provided by the server on connection
pub type ModelAssetId = u32;

pub(super) struct ModelPlugin;
impl Plugin for ModelPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, on_gltf_load.run_if(resource_exists::<Models>))
            .add_systems(OnEnter(GameState::Launcher), cleanup);
    }
}

fn cleanup(mut commands: Commands) {
    commands.remove_resource::<Models>();
    commands.remove_resource::<LoadingModels>();
}

// TODO: Keeping all the models loaded will probably be too expensive. Need to be able to
// load them when needed, but still load them all fully once and validate so it can disconnect early.
//
/// A map from server's model ids to their configs
#[derive(Resource)]
pub struct Models {
    pub id2config: std::collections::HashMap<u32, ModelConfig>,
    filename2id: std::collections::HashMap<String, u32>,
}

impl Models {
    pub fn get_config(&self, id: &ModelAssetId) -> Option<&ModelConfig> {
        return self.id2config.get(&id);
    }

    pub fn get_id_by_filename(&self, filename: &str) -> Option<ModelAssetId> {
        return self.filename2id.get(filename).cloned();
    }

    pub fn iter(&self) -> std::collections::hash_map::Values<ModelAssetId, ModelConfig> {
        return self.id2config.values();
    }
}

pub struct ModelConfig {
    pub filename: String,
    pub gltf_handle: Handle<Gltf>,
    pub animation_graph: Option<Handle<AnimationGraph>>,
    pub animations: Vec<AnimationNodeIndex>,
    pub named_animations: HashMap<String, AnimationNodeIndex>,
    pub aabb: Aabb,
}

// TODO: move to model module
#[derive(Component)]
pub enum Model {
    Asset(ModelAssetId),
    Custom { aabb: Aabb },
}

#[derive(Resource)]
struct LoadingModels {
    models: HashMap<AssetId<Gltf>, ModelAssetId>,
}

pub(super) fn load_models(
    mut commands: Commands,
    net: Res<NetworkClient>,
    server_config: Res<messages::ServerConfig>,
    asset_server: Res<AssetServer>,
    block_textures: Res<BlockTextures>,
    model_materials: Res<Materials<ModelMaterial>>,
) {
    let directory = match std::fs::read_dir(Settings::data_dir().join(MODEL_PATH)) {
        Ok(dir) => dir,
        Err(e) => {
            net.disconnect(&format!(
                "Misconfigured assets: Failed to read from the model directory at '{}'\n Error: {}",
                MODEL_PATH, e
            ));
            return;
        }
    };

    // TODO: This has gotten too specific, let the json models include their own animations
    //
    // This is the generic animation applied to runtime generated models. Models loaded from gltf
    // files should supply their own animation.
    let click_animation = asset_server.add(JsonModel::click_animation());
    let equip_animation = asset_server.add(JsonModel::equip_animation());
    let dropped_animation = asset_server.add(JsonModel::dropped_animation());
    let (block_animation_graph, block_animation_indices) = AnimationGraph::from_clips([
        click_animation.clone(),
        equip_animation.clone(),
        dropped_animation.clone(),
    ]);
    let block_animation_graph = asset_server.add(block_animation_graph);

    let mut model_configs = Models {
        id2config: std::collections::HashMap::new(),
        filename2id: std::collections::HashMap::new(),
    };
    let mut loading_models = LoadingModels {
        models: HashMap::new(),
    };

    for dir_entry in directory {
        let path = match dir_entry {
            Ok(d) => d.path(),
            Err(e) => {
                net.disconnect(&format!(
                    "Misconfigured assets: Failed to read the file path of a model\n\
                    Error: {}",
                    e
                ));
                return;
            }
        };

        let model_name = path.file_stem().unwrap().to_string_lossy().into_owned();

        let Some(model_id) = server_config.model_ids.get(&model_name) else {
            net.disconnect(format!("Misconfigured assets: There's a model named '{}' in the assets: but the server didn't send an id for it.", &model_name));
            return;
        };

        let Some(extension) = path.extension() else {
            net.disconnect(&format!(
                "Invalid model file at '{}', the file is missing its extension. \
                    Should be one of 'json', 'gltf' or 'glb'.",
                path.display()
            ));
            return;
        };

        let model_config = if extension == "json" {
            let file = match std::fs::File::open(&path) {
                Ok(f) => f,
                Err(e) => {
                    net.disconnect(&format!(
                        "Failed to open file at '{}'\nError: {e}",
                        path.display()
                    ));
                    return;
                }
            };
            let json_model: JsonModel = match serde_json::from_reader(file) {
                Ok(m) => m,
                Err(e) => {
                    net.disconnect(&format!(
                        "Misconfigured assets: Could not parse model at '{}'\nError: {e}",
                        path.display()
                    ));
                    return;
                }
            };
            let mut gltf =
                match json_model.build_gltf(&asset_server, &block_textures, &model_materials) {
                    Ok(gltf) => gltf,
                    Err(e) => {
                        net.disconnect(&format!(
                            "Misconfigured assets: Failed to read json model at '{}'\nError: {}",
                            path.display(),
                            e
                        ));
                        return;
                    }
                };
            gltf.animations.push(click_animation.clone());
            gltf.named_animations
                .insert("left_click".into(), click_animation.clone());
            gltf.animations.push(equip_animation.clone());
            gltf.named_animations
                .insert("equip".into(), equip_animation.clone());
            gltf.animations.push(dropped_animation.clone());
            gltf.named_animations
                .insert("dropped".into(), dropped_animation.clone());
            let gltf_handle = asset_server.add(gltf);

            loading_models.models.insert(gltf_handle.id(), *model_id);

            ModelConfig {
                filename: model_name.clone(),
                gltf_handle,
                animation_graph: Some(block_animation_graph.clone()),
                animations: block_animation_indices.clone(),
                named_animations: HashMap::from([
                    ("left_click".to_owned(), block_animation_indices[0]),
                    ("equip".to_owned(), block_animation_indices[1]),
                    ("dropped".to_owned(), block_animation_indices[2]),
                ]),
                aabb: Aabb::from_min_max(Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)),
            }
        } else if extension == "glb" || extension == "gltf" {
            // The asset server only handles relative paths
            let gltf_handle =
                asset_server.load(Path::new(MODEL_PATH).join(path.file_name().unwrap()));

            loading_models.models.insert(gltf_handle.id(), *model_id);

            ModelConfig {
                filename: model_name.clone(),
                gltf_handle,
                animation_graph: None,
                animations: Vec::new(),
                named_animations: HashMap::new(),
                aabb: Aabb::default(),
            }
        } else {
            //net.disconnect(message);
            panic!();
            return;
        };

        model_configs.filename2id.insert(model_name, *model_id);
        model_configs.id2config.insert(*model_id, model_config);
    }

    for (name, id) in server_config.model_ids.iter() {
        if !model_configs.id2config.contains_key(id) {
            net.disconnect(&format!(
                "Misconfigured assets: Missing model, no model with the name '{}', make sure it is included in the assets",
                name
            ));
        }
    }

    commands.insert_resource(loading_models);
    commands.insert_resource(model_configs);
}

const BLOCK_MODEL_VERTICES: [[[f32; 3]; 6]; 6] = [
    // Top
    [
        [-0.5, 1.0, -0.5],
        [-0.5, 1.0, 0.5],
        [0.5, 1.0, -0.5],
        [0.5, 1.0, -0.5],
        [-0.5, 1.0, 0.5],
        [0.5, 1.0, 0.5],
    ],
    // Bottom
    [
        [-0.5, 0.0, 0.5],
        [-0.5, 0.0, -0.5],
        [0.5, 0.0, 0.5],
        [0.5, 0.0, 0.5],
        [-0.5, 0.0, -0.5],
        [0.5, 0.0, -0.5],
    ],
    // Left
    [
        [-0.5, 1.0, -0.5],
        [-0.5, 0.0, -0.5],
        [-0.5, 1.0, 0.5],
        [-0.5, 1.0, 0.5],
        [-0.5, 0.0, -0.5],
        [-0.5, 0.0, 0.5],
    ],
    // Right
    [
        [0.5, 1.0, 0.5],
        [0.5, 0.0, 0.5],
        [0.5, 1.0, -0.5],
        [0.5, 1.0, -0.5],
        [0.5, 0.0, 0.5],
        [0.5, 0.0, -0.5],
    ],
    // Front
    [
        [-0.5, 1.0, 0.5],
        [-0.5, 0.0, 0.5],
        [0.5, 1.0, 0.5],
        [0.5, 1.0, 0.5],
        [-0.5, 0.0, 0.5],
        [0.5, 0.0, 0.5],
    ],
    // Back
    [
        [0.5, 1.0, -0.5],
        [0.5, 0.0, -0.5],
        [-0.5, 1.0, -0.5],
        [-0.5, 1.0, -0.5],
        [0.5, 0.0, -0.5],
        [-0.5, 0.0, -0.5],
    ],
];

const BLOCK_MODEL_UVS: [[f32; 2]; 6] = [
    [0.0, 0.0],
    [0.0, 1.0],
    [1.0, 0.0],
    [1.0, 0.0],
    [0.0, 1.0],
    [1.0, 1.0],
];

// TODO: Most of the information in the Gltf is not necessary for things to function. Spawning one
// just transplants the entities from the Scene. Only the information I've needed has been added, maybe
// do the rest so it's proper?
//
// A substitute for creating proper models for items that just need simple models, e.g. blocks.
// Let's users specify only the necessary information needed to cobble together a gltf at runtime.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum JsonModel {
    Block {
        // image file names
        top: String,
        bottom: String,
        left: String,
        right: String,
        front: String,
        back: String,
        // Material name
        material: String,
    },
}

impl JsonModel {
    fn build_gltf(
        &self,
        asset_server: &AssetServer,
        block_textures: &BlockTextures,
        materials: &Materials<ModelMaterial>,
    ) -> Result<Gltf, String> {
        match self {
            Self::Block { .. } => self.build_block_gltf(asset_server, block_textures, materials),
        }
    }

    fn build_block_gltf(
        &self,
        asset_server: &AssetServer,
        block_textures: &BlockTextures,
        materials: &Materials<ModelMaterial>,
    ) -> Result<Gltf, String> {
        let Self::Block {
            top,
            bottom,
            left,
            right,
            front,
            back,
            material,
        } = self;
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );

        let texture_indices: Vec<u32> = [top, bottom, left, right, front, back]
            .iter()
            .map(|texture_name| {
                block_textures
                    .get(texture_name)
                    .cloned()
                    .ok_or(format!("Missing block texture: '{}'", texture_name))
            })
            .collect::<Result<Vec<u32>, String>>()?;

        let mut texture_indices_attribute = Vec::new();
        for i in 0..6 {
            for _ in 0..6 {
                texture_indices_attribute.push(texture_indices[i]);
            }
        }

        let Some(material_handle) = materials.get(material) else {
            return Err(format!("Missing material: '{}'", material));
        };

        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            BLOCK_MODEL_VERTICES
                .into_iter()
                .flatten()
                .collect::<Vec<[f32; 3]>>(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, BLOCK_MODEL_UVS.repeat(6));
        mesh.insert_attribute(
            ModelMaterialExtension::ATTRIBUTE_BLOCK_TEXTURE_INDEX,
            texture_indices_attribute,
        );

        mesh.compute_flat_normals();

        let mut world = World::new();
        let mut entity_commands = world.spawn_empty();
        let entity = entity_commands.id();
        let name = Name::new("block_model");
        entity_commands.insert((
            Transform::default(),
            Visibility::default(),
            AnimationPlayer::default(),
            AnimatedBy(entity),
            AnimationTargetId::from_name(&name),
            name,
            Mesh3d(asset_server.add(mesh)),
            MeshMaterial3d(material_handle.clone()),
        ));

        let scene_handle = asset_server.add(WorldAsset { world });

        // TODO: Fill out the gltf properly. I've just included the values I need since the gltf is
        // only used for reference, not spawning.
        Ok(Gltf {
            scenes: vec![scene_handle.clone()],
            named_scenes: HashMap::new(),
            meshes: Vec::new(),
            named_meshes: HashMap::new(),
            materials: Vec::new(),
            named_materials: HashMap::new(),
            nodes: Vec::new(),
            named_nodes: HashMap::new(),
            skins: Vec::new(),
            named_skins: HashMap::new(),
            default_scene: Some(scene_handle),
            animations: Vec::new(),
            named_animations: HashMap::new(),
            source: None,
        })
    }

    fn click_animation() -> AnimationClip {
        let mut animation = AnimationClip::default();
        let name = Name::new("block_model");
        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::translation),
                UnevenSampleAutoCurve::new(
                    [
                        0.0,
                        0.016666668,
                        0.033333335,
                        0.05,
                        0.06666667,
                        0.083333336,
                        0.1,
                        0.11666667,
                        0.13333334,
                        0.15,
                        0.16666667,
                        0.18333334,
                        0.2,
                        0.21666667,
                        0.23333333,
                        0.25,
                        0.26666668,
                        0.28333333,
                        0.3,
                        0.31666666,
                        0.33333334,
                        0.35,
                        0.36666667,
                        0.38333333,
                        0.4,
                        0.41666666,
                    ]
                    .into_iter()
                    .zip([
                        Vec3::new(0.09868969, -0.13410479, -0.15796852),
                        Vec3::new(0.088017404, -0.11809872, -0.15796852),
                        Vec3::new(0.077345125, -0.102092646, -0.15796852),
                        Vec3::new(0.07828039, -0.115857325, -0.15796852),
                        Vec3::new(0.07921262, -0.12232623, -0.15796852),
                        Vec3::new(0.080142125, -0.12715222, -0.15796852),
                        Vec3::new(0.08106909, -0.13109048, -0.15796852),
                        Vec3::new(0.08199374, -0.13443632, -0.15796852),
                        Vec3::new(0.0829163, -0.13734062, -0.15796852),
                        Vec3::new(0.083836935, -0.13989158, -0.15796852),
                        Vec3::new(0.08475587, -0.14214481, -0.15796852),
                        Vec3::new(0.08567327, -0.14413689, -0.15796852),
                        Vec3::new(0.086589344, -0.14589188, -0.15796852),
                        Vec3::new(0.08750428, -0.14742514, -0.15796852),
                        Vec3::new(0.08841829, -0.14874516, -0.15796852),
                        Vec3::new(0.08933163, -0.14985442, -0.15796852),
                        Vec3::new(0.090244554, -0.15074973, -0.15796852),
                        Vec3::new(0.09115741, -0.1514215, -0.15796852),
                        Vec3::new(0.092070565, -0.15185247, -0.15796852),
                        Vec3::new(0.092984594, -0.15201466, -0.15796852),
                        Vec3::new(0.09390022, -0.15186402, -0.15796852),
                        Vec3::new(0.09481858, -0.15132928, -0.15796852),
                        Vec3::new(0.09574152, -0.15028691, -0.15796852),
                        Vec3::new(0.09667271, -0.14849253, -0.15796852),
                        Vec3::new(0.09762158, -0.14531235, -0.15796852),
                        Vec3::new(0.09868969, -0.13410479, -0.15796852),
                    ]),
                )
                .unwrap(),
            ),
        );
        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::rotation),
                UnevenSampleAutoCurve::new(
                    [
                        0.0,
                        0.016666668,
                        0.033333335,
                        0.05,
                        0.06666667,
                        0.083333336,
                        0.1,
                        0.11666667,
                        0.13333334,
                        0.15,
                        0.16666667,
                        0.18333334,
                        0.2,
                        0.21666667,
                        0.23333333,
                        0.25,
                        0.26666668,
                        0.28333333,
                        0.3,
                        0.31666666,
                        0.33333334,
                        0.35,
                        0.36666667,
                        0.38333333,
                        0.4,
                        0.41666666,
                    ]
                    .into_iter()
                    .zip([
                        Quat::from_xyzw(0.013405943, 0.453133, 0.020592665, 0.8911042),
                        Quat::from_xyzw(-0.17750163, 0.46646753, 0.045032118, 0.86537474),
                        Quat::from_xyzw(-0.3616851, 0.4621311, 0.06776566, 0.8068622),
                        Quat::from_xyzw(-0.41987517, 0.45628104, 0.074790224, 0.780973),
                        Quat::from_xyzw(-0.47655845, 0.4485058, 0.081532456, 0.75172275),
                        Quat::from_xyzw(-0.5310297, 0.43890235, 0.087908566, 0.71947503),
                        Quat::from_xyzw(-0.50781095, 0.44310668, 0.085214496, 0.7338413),
                        Quat::from_xyzw(-0.48383856, 0.44702592, 0.08241224, 0.7478478),
                        Quat::from_xyzw(-0.45914543, 0.45063666, 0.079504825, 0.76144016),
                        Quat::from_xyzw(-0.433771, 0.45391682, 0.07649603, 0.7745648),
                        Quat::from_xyzw(-0.40776116, 0.45684594, 0.073390655, 0.78716993),
                        Quat::from_xyzw(-0.38116857, 0.45940566, 0.07019427, 0.79920566),
                        Quat::from_xyzw(-0.35405186, 0.46158037, 0.06691348, 0.8106253),
                        Quat::from_xyzw(-0.3264751, 0.4633568, 0.06355568, 0.8213861),
                        Quat::from_xyzw(-0.29850674, 0.4647244, 0.060128845, 0.8314502),
                        Quat::from_xyzw(-0.27021953, 0.4656767, 0.056641795, 0.8407844),
                        Quat::from_xyzw(-0.24168903, 0.46620968, 0.053103745, 0.8493615),
                        Quat::from_xyzw(-0.21299277, 0.46632293, 0.04952433, 0.8571607),
                        Quat::from_xyzw(-0.18420927, 0.4660198, 0.045913573, 0.8641669),
                        Quat::from_xyzw(-0.15541677, 0.46530646, 0.042281542, 0.87037224),
                        Quat::from_xyzw(-0.12669252, 0.46419263, 0.038638357, 0.8757747),
                        Quat::from_xyzw(-0.09811132, 0.46269032, 0.03499393, 0.880379),
                        Quat::from_xyzw(-0.06974517, 0.46081495, 0.03135805, 0.8841956),
                        Quat::from_xyzw(-0.041662138, 0.45858377, 0.027740052, 0.88724047),
                        Quat::from_xyzw(-0.013925652, 0.4560161, 0.02414881, 0.88953483),
                        Quat::from_xyzw(0.013405943, 0.453133, 0.020592665, 0.8911042),
                    ]),
                )
                .unwrap(),
            ),
        );
        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::scale),
                UnevenSampleAutoCurve::new([
                    (0.0, Vec3::new(0.07331951, 0.07331951, 0.073319525)),
                    (0.41666666, Vec3::new(0.07331951, 0.07331951, 0.073319525)),
                ])
                .unwrap(),
            ),
        );

        return animation;
    }

    fn equip_animation() -> AnimationClip {
        let mut mesh = Mesh::from(Cuboid {
            half_size: Vec3::splat(0.5),
        });
        mesh.scale_by(Vec3::new(0.07331951, 0.07331951, 0.07331951));
        mesh.rotate_by(Quat::from_xyzw(
            0.013405943,
            0.453133,
            0.020592665,
            0.8911042,
        ));
        let aabb = mesh.get_aabb().unwrap();
        let height = aabb.half_extents.y * 2.0;

        let mut animation = AnimationClip::default();
        let name = Name::new("block_model");
        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::translation),
                UnevenSampleAutoCurve::new([0.0, 0.15].into_iter().zip([
                    Vec3::new(0.09868969, -0.13410479, -0.15796852) - Vec3::new(0.0, height, 0.0),
                    Vec3::new(0.09868969, -0.13410479, -0.15796852),
                ]))
                .unwrap(),
            ),
        );
        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::rotation),
                UnevenSampleAutoCurve::new([0.0, 0.15].into_iter().zip([
                    Quat::from_xyzw(0.013405943, 0.453133, 0.020592665, 0.8911042),
                    Quat::from_xyzw(0.013405943, 0.453133, 0.020592665, 0.8911042),
                ]))
                .unwrap(),
            ),
        );
        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::scale),
                UnevenSampleAutoCurve::new([
                    (0.0, Vec3::new(0.07331951, 0.07331951, 0.07331951)),
                    (0.1, Vec3::new(0.07331951, 0.07331951, 0.07331951)),
                ])
                .unwrap(),
            ),
        );

        return animation;
    }

    fn dropped_animation() -> AnimationClip {
        // TODO: How are you meant to do this? The curve api is complex and there are no examples
        fn smoothstep(a: &Vec3, b: &Vec3, t: f32) -> Vec3 {
            let t = ((3.0 - 2.0 * t) * t) * t;
            a.lerp(*b, t)
        }

        let mut animation = AnimationClip::default();
        let name = Name::new("block_model");
        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::translation),
                UnevenSampleCurve::new(
                    [
                        (0.0, Vec3::ZERO),
                        (1.5, Vec3::new(0.0, 0.2, 0.0)),
                        (3.0, Vec3::ZERO),
                        (4.5, Vec3::new(0.0, 0.2, 0.0)),
                        (6.0, Vec3::ZERO),
                    ],
                    smoothstep,
                )
                .unwrap(),
            ),
        );

        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::rotation),
                UnevenSampleAutoCurve::new([
                    (0.0, Quat::from_xyzw(0.0, 0.0, 0.0, 1.0)),
                    (3.0, Quat::from_xyzw(0.0, 1.0, 0.0, 0.0)),
                    (6.0, Quat::from_xyzw(0.0, 0.0, 0.0, -1.0)),
                ])
                .unwrap(),
            ),
        );

        animation.add_curve_to_target(
            AnimationTargetId::from_name(&name),
            AnimatableCurve::new(
                animated_field!(Transform::scale),
                UnevenSampleAutoCurve::new([(0.0, Vec3::ONE), (6.0, Vec3::ONE)]).unwrap(),
            ),
        );

        return animation;
    }
}

// TODO: Because loading gltf assets is async this can get delayed until the game has started which would cause
// a panic. The models should preferably be loaded fully while loading the assets.
//
// Models that are loaded through the asset server need to have their animation graphs constructed
// after the gltf has been loaded, as well as to add any animations that should be generated.
fn on_gltf_load(
    mut models: ResMut<Models>,
    mut loading_models: ResMut<LoadingModels>,
    mut gltfs: ResMut<Assets<Gltf>>,
    //mut animation_clips: ResMut<Assets<AnimationClip>>,
    gltf_meshes: Res<Assets<GltfMesh>>,
    gltf_nodes: Res<Assets<GltfNode>>,
    meshes: Res<Assets<Mesh>>,
    mut world_assets: ResMut<Assets<WorldAsset>>,
    asset_server: Res<AssetServer>,
    mut asset_events: MessageReader<AssetEvent<Gltf>>,
) {
    for event in asset_events.read() {
        let AssetEvent::Added { id } = event else {
            continue;
        };

        let Some(model_id) = loading_models.models.remove(id) else {
            continue;
        };

        let gltf = gltfs.get_mut(*id).unwrap();
        let model = models.id2config.get_mut(&model_id).unwrap();
        // We have to pre-allocate because the order in named_animations does not correspond to the
        // one in 'animations'
        model.animations = vec![AnimationNodeIndex::default(); gltf.animations.len()];

        let mut animation_graph = AnimationGraph::new();
        let root = animation_graph.get_mut(animation_graph.root).unwrap();
        root.node_type = AnimationNodeType::Add;

        for (name, animation_clip) in gltf.named_animations.iter() {
            let index = gltf
                .animations
                .iter()
                .position(|a| a == animation_clip)
                .unwrap();
            let node_index =
                animation_graph.add_clip(animation_clip.clone(), 1.0, animation_graph.root);

            model.animations[index] = node_index;
            model.named_animations.insert(name.to_string(), node_index);
        }

        // TODO: This was removed because the animation implementation in bevy 0.15 no longer
        // allows inspecting animation clips... Might be useful in the future, but should not be
        // part of the client.
        //
        // if !model.named_animations.contains_key("equip") {
        //     // This will build an equip animation if there is a "left_click" animation available
        //     build_equip_animation(
        //         model,
        //         &mut gltfs,
        //         &gltf_meshes,
        //         &meshes,
        //         &mut animation_clips,
        //         &mut animation_graph,
        //     )
        // }

        model.animation_graph = Some(asset_server.add(animation_graph));

        let mut min = Vec3A::MAX;
        let mut max = Vec3A::MIN;
        for node in gltf.nodes.iter() {
            let node = gltf_nodes.get(node).unwrap();
            let Some(mesh_handle) = &node.mesh else {
                continue;
            };

            let translation = Vec3A::from(node.transform.translation);

            let gltf_mesh = gltf_meshes.get(mesh_handle).unwrap();
            for primitive in gltf_mesh.primitives.iter() {
                let mesh = meshes.get(&primitive.mesh).unwrap();
                if let Some(aabb) = mesh.get_aabb() {
                    min = min.min(translation + aabb.min());
                    max = max.max(translation + aabb.max());
                }
            }
        }

        model.aabb = Aabb::from_min_max(min.into(), max.into());

        for scene in gltf.scenes.iter() {
            if let Some(mut world_asset) = world_assets.get_mut(scene) {
                parent_primitives_to_bones(&mut world_asset.world, &meshes);
            }
        }
    }
}

// TODO: I don't think this is actually safe to do. I think there will be problems if a bone affects
// multiple primitives, but we have one bone => one mesh, so it's fine for now seeing as gltf is a
// stopgap.
//
// Since models are gltf all the mesh primitives are stored a children of the root entity. In order
// to be able to set the visibility of individual bones, they need to be the child of the bone they
// belong to.
fn parent_primitives_to_bones(world: &mut World, meshes: &Assets<Mesh>) {
    let mut query = world.query::<(Entity, &Mesh3d, &SkinnedMesh)>();
    let pairs: Vec<(Entity, Entity)> = query
        .iter(world)
        .filter_map(|(entity, mesh_handle, skinned_mesh)| {
            let mesh = meshes.get(&mesh_handle.0)?;
            let first_vertex = mesh.indices()?.iter().next()?;
            let Some(VertexAttributeValues::Uint16x4(joint_indices)) =
                mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX)
            else {
                return None;
            };
            let Some(VertexAttributeValues::Float32x4(joint_weights)) =
                mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT)
            else {
                return None;
            };
            let joints = joint_indices.get(first_vertex)?;
            let weights = joint_weights.get(first_vertex)?;
            let slot = (0..4).max_by(|a, b| weights[*a].total_cmp(&weights[*b]))?;
            let bone = *skinned_mesh.joints.get(joints[slot] as usize)?;
            Some((entity, bone))
        })
        .collect();

    for (primitive, bone) in pairs {
        world.entity_mut(bone).add_child(primitive);
    }
}

// TODO: Bobbing animation.
// #[inline]
// fn build_equip_animation(
//     model: &mut ModelConfig,
//     gltfs: &mut Assets<Gltf>,
//     gltf_meshes: &Assets<GltfMesh>,
//     meshes: &Assets<Mesh>,
//     animation_clips: &mut Assets<AnimationClip>,
//     animation_graph: &mut AnimationGraph,
// ) {
//     // The GltfMesh making up the model may consist of many different meshes. We need to know the
//     // combined size of them to decide the height of the model when equipped. The height decides how far
//     // we need to lower the model to make it go out of frame.
//     let mut combined_mesh = Mesh::new(
//         PrimitiveTopology::TriangleList,
//         RenderAssetUsages::default(),
//     );
//     combined_mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0, 0.0, 0.0]]);
//
//     let gltf = gltfs.get_mut(&model.gltf_handle).unwrap();
//     let gltf_mesh = gltf_meshes.get(&gltf.meshes[0]).unwrap();
//     for primitive in gltf_mesh.primitives.iter() {
//         let mesh = meshes.get(&primitive.mesh).unwrap();
//         // TODO: This can panic if the attributes of the meshes aren't compatible. I don't know if
//         // the gltf loader does any checks. We can do this manually, we only care about the default
//         // f32x3
//         combined_mesh.merge(mesh);
//     }
//
//     // The left click animation's first frame decides the default transform of the model when
//     // equipped, so this should be the end point of the equip animation.
//     let Some(left_click_animation) = gltf
//         .named_animations
//         .get("left_click")
//         .and_then(|handle| animation_clips.get(handle))
//     else {
//         return;
//     };
//
//     if left_click_animation.curves().is_empty() {
//         return;
//     }
//
//     let (target_id, curves) = left_click_animation.curves().iter().next().unwrap();
//
//     for curve in curves.iter() {
//         match &curve.keyframes {
//             Keyframes::Rotation(rotations) => {
//                 combined_mesh.rotate_by(rotations[0]);
//             }
//             Keyframes::Scale(scales) => {
//                 combined_mesh.scale_by(scales[0]);
//             }
//             _ => (),
//         }
//     }
//
//     let aabb = combined_mesh.compute_aabb().unwrap();
//     let height = aabb.half_extents.y * 2.0;
//
//     let mut equip_animation = AnimationClip::default();
//     curves.iter().for_each(|curve| {
//         equip_animation.add_curve_to_target(
//             *target_id,
//             VariableCurve {
//                 keyframe_timestamps: vec![0.0, 0.15],
//                 keyframes: match &curve.keyframes {
//                     Keyframes::Translation(translations) => Keyframes::Translation(vec![
//                         translations[0] - Vec3::new(0.0, height, 0.0),
//                         translations[0],
//                     ]),
//                     Keyframes::Rotation(rotations) => Keyframes::Rotation(vec![rotations[0]; 2]),
//                     Keyframes::Scale(scales) => Keyframes::Scale(vec![scales[0]; 2]),
//                     Keyframes::Weights(weights) => Keyframes::Weights(vec![weights[0]; 2]),
//                 },
//                 interpolation: curve.interpolation.clone(),
//             },
//         )
//     });
//
//     let equip_handle = animation_clips.add(equip_animation);
//     gltf.animations.push(equip_handle.clone());
//     gltf.named_animations
//         .insert("equip".into(), equip_handle.clone());
//
//     let node_index = animation_graph.add_clip(equip_handle, 1.0, animation_graph.root);
//     model.animations.push(node_index);
//     model
//         .named_animations
//         .insert("equip".to_owned(), node_index);
// }
