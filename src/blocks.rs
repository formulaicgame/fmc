use std::{collections::HashMap, path::PathBuf, sync::Arc};

use bevy::{camera::primitives::Aabb, prelude::*};
use fmc_protocol::messages;
use serde::Deserialize;

use crate::{
    assets::{
        self,
        particles::{ParticleEffectAssetId, ParticleEffects, ParticleTextures},
    },
    networking::NetworkClient,
    rendering::materials::{self, BlockMaterial, ParticleMaterial},
    settings::Settings,
};

pub type BlockId = u16;

const MODEL_PATH: &str = "server_assets/active/textures/models/";
const BLOCK_CONFIG_PATH: &str = "server_assets/active/blocks/";

const FACE_VERTICES: [[[f32; 3]; 4]; 6] = [
    // Top
    [
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 1.0],
        [1.0, 1.0, 0.0],
        [1.0, 1.0, 1.0],
    ],
    // Back
    [
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0],
    ],
    // Left
    [
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 1.0],
        [0.0, 0.0, 1.0],
    ],
    // Right
    [
        [1.0, 1.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
    ],
    // Front
    [
        [0.0, 1.0, 1.0],
        [0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 0.0, 1.0],
    ],
    // Bottom
    [
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
    ],
];

const FACE_NORMALS: [[f32; 3]; 6] = [
    [0.0, 1.0, 0.0],  // Top
    [0.0, 0.0, -1.0], // Back
    [-1.0, 0.0, 0.0], // Left
    [1.0, 0.0, 0.0],  // Right
    [0.0, 0.0, 1.0],  // Front
    [0.0, -1.0, 0.0], // Bottom
];

const FACE_UVS: [[f32; 2]; 4] = [[0.0, 0.0], [0.0, 1.0], [1.0, 0.0], [1.0, 1.0]];

const CROSS_VERTICES: [[[f32; 3]; 4]; 2] = [
    [
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
    ],
    [
        [0.0, 0.0, 1.0],
        [0.0, 1.0, 1.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
    ],
];

const CROSS_NORMALS: [[f32; 3]; 2] = [[1.0, 0.0, -1.0], [-1.0, 0.0, -1.0]];

// TODO: Idk if it makes sense to have this here. Might makes sense to move the load_blocks
// function over to the assets, but keep the Blocks struct here, as it is where you would expect to
// find it.
pub fn load_blocks(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    net: Res<NetworkClient>,
    server_config: Res<messages::ServerConfig>,
    block_textures: Res<assets::BlockTextures>,
    material_handles: Res<assets::Materials<BlockMaterial>>,
    materials: Res<Assets<BlockMaterial>>,
    particle_effects: Res<ParticleEffects>,
    particle_textures: Res<ParticleTextures>,
    particle_materials: Res<Assets<ParticleMaterial>>,
    images: Res<Assets<Image>>,
) {
    if server_config.block_ids.len() > u16::MAX as usize {
        net.disconnect(&format!(
            "Misconfigured assets: too many blocks, {} is the limit, but {} were supplied.",
            BlockId::MAX,
            server_config.block_ids.len()
        ));
        return;
    }

    let mut block_ids = server_config.block_ids.clone();
    let mut maybe_blocks = Vec::new();
    maybe_blocks.resize_with(block_ids.len(), Option::default);

    // Recursively walk block configuration directory
    fn walk_dir<T: AsRef<std::path::Path>>(
        dir: T,
    ) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
        let mut files = Vec::new();

        let directory = std::fs::read_dir(dir)?;

        for entry in directory {
            let file_path = entry?.path();

            if file_path.is_dir() {
                let sub_files = walk_dir(&file_path)?;
                files.extend(sub_files);
            } else {
                files.push(file_path);
            }
        }

        Ok(files)
    }

    let files = match walk_dir(Settings::data_dir().join(BLOCK_CONFIG_PATH)) {
        Ok(f) => f,
        Err(e) => {
            net.disconnect(&format!(
                "Failed to read file paths from the block configuration directory.\nError: {}",
                e
            ));
            return;
        }
    };

    for file_path in files {
        let block_config_json = match BlockJson::read_as_json(&file_path) {
            Ok(c) => c,
            Err(e) => {
                net.disconnect(&format!(
                    "Misconfigured assets: Failed to read block config at {}\nError: {}",
                    file_path.display(),
                    e
                ));
                return;
            }
        };

        let block_config = if block_config_json.get("name").is_some() {
            match serde_json::from_value(block_config_json) {
                Ok(result) => result,
                Err(e) => {
                    net.disconnect(&format!(
                        "Misconfigured assets: Failed to read block config at {}\nError: {}",
                        file_path.display(),
                        e
                    ));
                    return;
                }
            }
        } else {
            // Blocks without names are parents and are therefore ignored
            continue;
        };

        let block = match block_config {
            BlockJson::Cube {
                name,
                faces,
                quads,
                friction,
                material,
                only_cull_self,
                interactable,
                light_attenuation,
                light,
                fog,
                placement,
                density,
                particle_emitters,
            } => {
                let particle_emitters = match particle_emitters
                    .into_iter()
                    .map(|emitter| {
                        emitter.resolve(
                            &name,
                            &particle_effects,
                            &particle_textures,
                            &particle_materials,
                            &images,
                            &asset_server,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
                {
                    Ok(emitters) => emitters,
                    Err(e) => {
                        net.disconnect(e);
                        return;
                    }
                };

                let material_handle = if let Some(m) = material_handles.get(&material) {
                    m.clone()
                } else {
                    net.disconnect(&format!(
                        "Misconfigured assets: tried to use material '{}' for block '{}', \
                        but the material does not exist.",
                        material, name
                    ));
                    return;
                };
                let material = materials.get(&material_handle).unwrap();

                let mut mesh_primitives = Vec::new();

                if let Some(faces) = faces {
                    for (i, face_name) in [
                        &faces.top,
                        &faces.back,
                        &faces.left,
                        &faces.right,
                        &faces.front,
                        &faces.bottom,
                    ]
                    .iter()
                    .enumerate()
                    {
                        let texture_array_id = match block_textures.get(face_name) {
                            Some(id) => *id,
                            None => {
                                net.disconnect(format!(
                                    "Misconfigured assets: Failed to read block at: {}, no block texture with the name {}",
                                    file_path.display(),
                                    face_name
                                ));
                                return;
                            }
                        };

                        let face = match i {
                            0 => BlockFace::Top,
                            1 => BlockFace::Back,
                            2 => BlockFace::Left,
                            3 => BlockFace::Right,
                            4 => BlockFace::Front,
                            5 => BlockFace::Bottom,
                            _ => unreachable!(),
                        };

                        let square = QuadPrimitive {
                            vertices: FACE_VERTICES[i],
                            normals: [FACE_NORMALS[i], FACE_NORMALS[i]],
                            uvs: FACE_UVS.clone(),
                            texture_array_id,
                            cull_face: Some(face),
                            light_face: Some(face),
                            rotate_texture: false,
                        };

                        mesh_primitives.push(square);
                    }
                }

                let cull_method = if only_cull_self {
                    CullMethod::OnlySelf
                } else {
                    match material.alpha_mode {
                        AlphaMode::Opaque => {
                            if quads.is_some() {
                                // TODO: This is because of things like stairs that have open
                                // sections. It should be possible to define which faces a block
                                // culls. It also uses this to determine transparency currently.
                                //
                                // Any block that is opaque but has custom quads does not cull
                                // anything.
                                CullMethod::None
                            } else {
                                CullMethod::All
                            }
                        }
                        AlphaMode::Mask(_) => CullMethod::None,
                        _ => CullMethod::TransparentOnly,
                    }
                };

                if let Some(quads) = quads {
                    for quad in quads.iter() {
                        let texture_array_id = match block_textures.get(&quad.texture) {
                            Some(id) => *id,
                            None => {
                                net.disconnect(format!(
                                    "Misconfigured assets: failed to read block at: {}, no block texture with the name {}",
                                    file_path.display(),
                                    &quad.texture
                                ));
                                return;
                            }
                        };

                        let normals = [
                            (Vec3::from_array(quad.vertices[1])
                                - Vec3::from_array(quad.vertices[0]))
                            .cross(
                                Vec3::from_array(quad.vertices[2])
                                    - Vec3::from_array(quad.vertices[1]),
                            )
                            .normalize()
                            .to_array(),
                            (Vec3::from_array(quad.vertices[3])
                                - Vec3::from_array(quad.vertices[1]))
                            .cross(
                                Vec3::from_array(quad.vertices[2])
                                    - Vec3::from_array(quad.vertices[1]),
                            )
                            .normalize()
                            .to_array(),
                        ];

                        let [top_left, bottom_left, top_right, _] = quad.vertices.map(Vec3::from);
                        let right = top_right - top_left;
                        let down = bottom_left - top_left;

                        let uvs = quad.vertices.map(|vertex| {
                            [right, down].map(|direction| {
                                let axis = direction.abs().max_position();
                                if direction[axis] > 0.0 {
                                    vertex[axis]
                                } else {
                                    1.0 - vertex[axis]
                                }
                            })
                        });

                        mesh_primitives.push(QuadPrimitive {
                            vertices: quad.vertices,
                            normals,
                            uvs,
                            texture_array_id,
                            cull_face: quad.cull_face,
                            light_face: quad.cull_face,
                            rotate_texture: quad.rotate_texture,
                        });
                    }
                }

                let fog_settings = if let Some(fog) = fog {
                    Some(DistanceFog {
                        color: fog.color,
                        falloff: FogFalloff::Linear {
                            start: fog.start,
                            end: fog.stop,
                        },
                        ..default()
                    })
                } else {
                    None
                };

                let aabb = Aabb::enclosing(
                    mesh_primitives
                        .iter()
                        .map(|p| p.vertices)
                        .flatten()
                        .map(|vertex| Vec3::from_slice(&vertex)),
                )
                .unwrap_or(Aabb::from_min_max(Vec3::ZERO, Vec3::ONE));

                Block {
                    name,
                    model: None,
                    material_handle,
                    quads: mesh_primitives,
                    solid: matches!(friction, FrictionJson::Surface { .. }),
                    interactable,
                    cull_method,
                    light: light.min(15),
                    light_attenuation: light_attenuation.map(|attenuation| attenuation.min(15)),
                    fog_settings,
                    placement,
                    aabb,
                    density,
                    particle_emitters,
                }
            }

            BlockJson::Model {
                name,
                model,
                friction,
                interactable,
                light,
                placement,
                density,
            } => {
                // TODO: model must cause a disconnect if not found
                let model = {
                    let path = MODEL_PATH.to_owned() + &model + ".glb#Scene0";
                    Some(asset_server.load(&path))
                };

                Block {
                    name,
                    model,
                    material_handle: Handle::default(),
                    quads: Vec::new(),
                    solid: matches!(friction, FrictionJson::Surface { .. }),
                    interactable,
                    cull_method: CullMethod::None,
                    light: light.min(15),
                    light_attenuation: Some(1),
                    fog_settings: None,
                    placement,
                    aabb: Aabb::from_min_max(Vec3::ZERO, Vec3::ONE),
                    density,
                    particle_emitters: Vec::new(),
                }
            }
        };

        if let Some(block_id) = block_ids.remove(block.name()) {
            maybe_blocks[block_id as usize] = Some(block);
        }
    }

    if block_ids.len() > 0 {
        net.disconnect(format!(
            "Misconfigured assets: missing blocks: {:?}",
            block_ids.keys().collect::<Vec<_>>()
        ));
    }

    commands.insert_resource(Blocks {
        inner: Arc::new(BlocksInner {
            blocks: maybe_blocks.into_iter().flatten().collect(),
            block_ids: server_config.block_ids.clone(),
        }),
    });
}

/// The configurations for all the blocks.
#[derive(Resource, Clone)]
pub struct Blocks {
    inner: Arc<BlocksInner>,
}

struct BlocksInner {
    blocks: Vec<Block>,
    // Map from block name to block id
    block_ids: HashMap<String, BlockId>,
}

impl Blocks {
    pub fn get_config(&self, id: BlockId) -> &Block {
        return &self.inner.blocks[id as usize];
    }

    pub fn get_id(&self, name: &str) -> Option<&BlockId> {
        return self.inner.block_ids.get(name);
    }

    pub fn contains(&self, block_id: BlockId) -> bool {
        return (block_id as usize) < self.inner.blocks.len();
    }
}

#[derive(Debug)]
pub struct Block {
    // Name of the block
    name: String,
    // The model used to render the block. This is unused, block models are spawned as regular
    // models on the server. If a block that uses a model is in a chunk, it will just be ignored.
    model: Option<Handle<WorldAsset>>,
    // Material used to render this block.
    pub material_handle: Handle<materials::BlockMaterial>,
    // List of squares meshes that make up the block.
    pub quads: Vec<QuadPrimitive>,
    // Whether the block is solid or not
    solid: bool,
    // If when the player uses their equipped item on this block it should count as an
    // interaction(true), or if it should count as trying to place its associated block(false).
    interactable: bool,
    // The alpha mode of the blocks associated material, used to determine face culling.
    cull_method: CullMethod,
    // Light emitted by the block
    light: u8,
    // How much the block attenuates light. '0' will make sunlight travel downwards unimpeded, but
    // otherwise as if '1'.
    light_attenuation: Option<u8>,
    // Fog rendered if the camera is inside the bounds of the cube.
    fog_settings: Option<DistanceFog>,
    // How the block can be placed
    placement: BlockPlacement,
    // The bounding box of the block
    aabb: Aabb,
    density: f32,
    particle_emitters: Vec<ParticleEmitterConfig>,
}

impl Block {
    pub fn is_block_model(&self) -> bool {
        self.model.is_some()
    }

    pub fn is_solid(&self) -> bool {
        self.solid
    }

    pub fn culls(&self, other: &Block) -> bool {
        match self.cull_method {
            CullMethod::All => true,
            CullMethod::None => false,
            CullMethod::TransparentOnly => other.cull_method == CullMethod::TransparentOnly,
            // TODO: This isn't correct on purpose, the blocks should be compared. Could be by id,
            // but I don't have that here. Comparing by name is expensive, don't want to.
            // Will fuck up if two different blocks are put together. Can use const* to
            // compare pointer?
            CullMethod::OnlySelf => other.cull_method == CullMethod::OnlySelf,
        }
    }

    pub fn light_attenuation(&self) -> Option<u8> {
        self.light_attenuation
    }

    pub fn light_level(&self) -> u8 {
        self.light
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn fog_settings(&self) -> Option<&DistanceFog> {
        self.fog_settings.as_ref()
    }

    pub fn aabb(&self) -> &Aabb {
        &self.aabb
    }

    pub fn density(&self) -> f32 {
        self.density
    }

    pub fn particle_emitters(&self) -> &[ParticleEmitterConfig] {
        &self.particle_emitters
    }
}

#[derive(Debug)]
pub struct ParticleEmitterConfig {
    pub effect: ParticleEffectAssetId,
    pub material: Handle<ParticleMaterial>,
    pub color: LinearRgba,
    pub interval: [f32; 2],
    pub offset: Vec3,
    pub rotation: Quat,
}

#[derive(Deserialize)]
struct ParticleEmitterJson {
    effect: String,
    texture: Option<String>,
    #[serde(default = "ParticleEmitterJson::default_color")]
    color: Srgba,
    interval: [f32; 2],
    #[serde(default = "ParticleEmitterJson::default_offset")]
    offset: Vec3,
    #[serde(default)]
    rotation: Quat,
}

impl ParticleEmitterJson {
    fn default_color() -> Srgba {
        Srgba::WHITE
    }

    fn default_offset() -> Vec3 {
        Vec3::splat(0.5)
    }

    fn resolve(
        self,
        block_name: &str,
        particle_effects: &ParticleEffects,
        particle_textures: &ParticleTextures,
        particle_materials: &Assets<ParticleMaterial>,
        images: &Assets<Image>,
        asset_server: &AssetServer,
    ) -> Result<ParticleEmitterConfig, String> {
        let Some(effect) = particle_effects.get_id_by_name(&self.effect) else {
            return Err(format!(
                "Misconfigured assets: the particle emitter of block '{}' uses the particle \
                effect '{}', but the effect does not exist.",
                block_name, self.effect
            ));
        };

        let mut material = particle_effects.get(effect).unwrap().material.clone();
        if let Some(name) = &self.texture {
            let Some(texture) = particle_textures.get(name) else {
                return Err(format!(
                    "Misconfigured assets: the particle emitter of block '{}' uses the texture \
                    '{}', but the texture does not exist.",
                    block_name, name
                ));
            };
            let Some(custom_material) = particle_materials
                .get(&material)
                .unwrap()
                .with_texture(texture, images)
            else {
                return Err(format!(
                    "Misconfigured assets: the particle emitter of block '{}' uses the texture \
                    '{}', but its layers can't be divided evenly between the texture count of \
                    the effect's material.",
                    block_name, name
                ));
            };
            material = asset_server.add(custom_material);
        }

        let [min, max] = self.interval;
        if !(min >= 0.001 && max >= min && std::time::Duration::try_from_secs_f32(max).is_ok()) {
            return Err(format!(
                "Misconfigured assets: the particle emitter of block '{}' has the interval \
                [{}, {}], it must be at least 0.001 seconds and ordered from min to max.",
                block_name, min, max
            ));
        }

        Ok(ParticleEmitterConfig {
            effect,
            material,
            color: self.color.into(),
            interval: self.interval,
            offset: self.offset,
            rotation: self.rotation.normalize(),
        })
    }
}

// bits:
//     0000 0000 0000 unused
//     0000
//       ^^-north/south/east/west
//      ^---centered, overrides previous rotation, 1 = centered
//     ^----upside down
#[derive(Debug, Clone, Copy)]
pub struct BlockState(pub u16);

impl Default for BlockState {
    fn default() -> Self {
        Self(0b100)
    }
}

impl BlockState {
    pub fn new(rotation: BlockRotation) -> Self {
        return Self(rotation as u16);
    }

    pub fn rotation(&self) -> BlockRotation {
        if self.0 & 0b100 == 0 {
            return unsafe { std::mem::transmute(self.0 & 0b11) };
        } else {
            return BlockRotation::None;
        }
    }

    pub fn uses_side_model(&self) -> bool {
        return self.0 & 0b100 == 0;
    }

    pub fn is_upside_down(&self) -> bool {
        return self.0 & 0b1000 != 0;
    }
}

// Clockwise rotation
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum BlockRotation {
    None = 0,
    Once,
    Twice,
    Thrice,
}

impl BlockRotation {
    // Bevy's coordinate system has +z out of the screen, +y up, +x right so if you do a
    // normal rotation it would look like it's moving clockwise when viewing it from above. Since
    // rotations are expected to be counter clockwise the rotation is inverted. Making the true
    // rotation clockwise, but when you view it from above it will look counter clockwise. This is
    // to make it easier to rotate mentally.
    pub fn rotate_vertex(&self, vertex: &mut [f32; 3]) {
        let cos = (*self as u16 as f32 * std::f32::consts::FRAC_PI_2).cos();
        let sin = (*self as u16 as f32 * std::f32::consts::FRAC_PI_2).sin();
        let new_x = 0.5 + cos * (vertex[0] - 0.5) + sin * (vertex[2] - 0.5);
        let new_z = 0.5 - sin * (vertex[0] - 0.5) + cos * (vertex[2] - 0.5);
        vertex[0] = new_x;
        vertex[2] = new_z;
    }

    pub fn rotate_normal(&self, normal: &mut [f32; 3]) {
        match self {
            Self::None => (),
            Self::Once => *normal = [normal[2], normal[1], -normal[0]],
            Self::Twice => *normal = [-normal[0], normal[1], -normal[2]],
            Self::Thrice => *normal = [-normal[2], normal[1], normal[0]],
        }
    }

    pub fn as_quat(self) -> Quat {
        match self {
            Self::None => Quat::from_rotation_y(0.0),
            Self::Once => Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Self::Twice => Quat::from_rotation_y(std::f32::consts::PI),
            Self::Thrice => Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
        }
    }
}

impl From<BlockState> for BlockRotation {
    #[track_caller]
    fn from(value: BlockState) -> Self {
        return unsafe { std::mem::transmute(value.0 & 0b11) };
    }
}

/// Block config that is stored on file.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum BlockJson {
    Cube {
        /// Name of the block, must be unique
        name: String,
        // TODO: Rename both field name and struct name.
        //
        /// Convenient way to define a block as opposed to having to define it through the quads.
        faces: Option<CubeMeshTextureNames>,
        /// List of quads that make up a mesh.
        quads: Option<Vec<QuadPrimitiveJson>>,
        /// The friction of the block's surfaces or the drag.
        #[serde(default)]
        friction: FrictionJson,
        /// Material that should be used to render the block.
        material: String,
        /// This block will only cull the faces of other blocks when they are of the same type.
        #[serde(default)]
        only_cull_self: bool,
        /// Marking a block as interactable makes it so clicking it
        #[serde(default)]
        interactable: bool,
        /// How many levels light should decrease when passing through this block.
        light_attenuation: Option<u8>,
        /// Light emitted by the block
        #[serde(default)]
        light: u8,
        /// If fog should be rendered when the player camera is inside the block.
        fog: Option<FogJson>,
        /// Block placement rules
        #[serde(default)]
        placement: BlockPlacement,
        #[serde(default)]
        density: f32,
        #[serde(default)]
        particle_emitters: Vec<ParticleEmitterJson>,
    },
    Model {
        /// Name of the block, must be unique
        name: String,
        /// Name of the model file
        model: String,
        /// The friction of the block's surfaces or the drag.
        #[serde(default)]
        friction: FrictionJson,
        /// If the block is interactable
        #[serde(default)]
        interactable: bool,
        /// Light emitted by the block
        #[serde(default)]
        light: u8,
        /// Block placement rules
        #[serde(default)]
        placement: BlockPlacement,
        #[serde(default)]
        density: f32,
    },
}

impl BlockJson {
    fn read_as_json(
        path: &std::path::Path,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let contents = std::fs::read_to_string(&path)?;

        let mut config: serde_json::Value = serde_json::from_str(&contents)?;

        // recursively read parent configs
        if let Some(parent) = config["parent"].as_str() {
            let parent_path = Settings::data_dir().join(BLOCK_CONFIG_PATH).join(parent);
            let mut parent: serde_json::Value = match Self::read_as_json(&parent_path) {
                Ok(c) => c,
                Err(e) => {
                    return Err(format!(
                        "Failed to read parent block config at {}: {}",
                        parent_path.display(),
                        e
                    )
                    .into());
                }
            };

            // Append to parent to replace the values it shares with the child.
            parent
                .as_object_mut()
                .unwrap()
                .append(&mut config.as_object_mut().unwrap());

            return Ok(parent);
        }

        return Ok(config);
    }
}

#[derive(Deserialize, Debug)]
struct BlockPlacement {
    // Set if the block can be placed by clicking the top face of the block below
    //floor: bool,
    // Set if the block can be placed by clicking the bottom face of the block above
    //ceiling: bool,
    // Set if the block can be placed by clicking the sides of adjacent blocks
    //sides: bool,
    // Set if the block should always be rotated when placed.
    #[serde(default)]
    rotatable: bool,
}

impl Default for BlockPlacement {
    fn default() -> Self {
        Self {
            // floor: true,
            // ceiling: true,
            // sides: true,
            rotatable: false,
        }
    }
}

// This is derived from the AlphaMode of the block's material as well as the BlockConfig::Cube
// attribute 'only_cull_self'.
// only_cull_self==true -> OnlySelf e.g. glass, this takes presedence over AlphaMode
// AlphaMode::Opaque -> All e.g. stone
// All blending AlphaMode's -> TransparentOnly e.g. water
// AlphaMode::Mask -> None e.g. leaves
#[derive(Debug, PartialEq)]
enum CullMethod {
    // Cull all faces that are adjacent to the block.
    All,
    // Cull only other transparent faces that are adjacent.
    TransparentOnly,
    // Do not cull.
    None,
    // Only cull adjacent faces when the block is of the same type.
    OnlySelf,
}

#[derive(Debug)]
pub struct QuadPrimitive {
    /// Vertices of the 4 corners of the square.
    pub vertices: [[f32; 3]; 4],
    /// Normals for both triangles.
    pub normals: [[f32; 3]; 2],
    /// Uv coordinates for all 4 corners
    pub uvs: [[f32; 2]; 4],
    /// Index id in the texture array.
    pub texture_array_id: u32,
    /// Which adjacent block face culls this quad from rendering.
    pub cull_face: Option<BlockFace>,
    /// Which blockface this quad will be lit as. If None it will use the block's own light value.
    pub light_face: Option<BlockFace>,
    pub rotate_texture: bool,
}

#[derive(Deserialize)]
struct QuadPrimitiveJson {
    // indexing
    // 0   2
    // | / |
    // 1   3
    vertices: [[f32; 3]; 4],
    texture: String,
    cull_face: Option<BlockFace>,
    #[serde(default)]
    rotate_texture: bool,
}

#[derive(Deserialize)]
struct FogJson {
    color: Color,
    start: f32,
    stop: f32,
}

#[derive(Deserialize)]
struct CubeMeshTextureNames {
    top: String,
    bottom: String,
    left: String,
    right: String,
    front: String,
    back: String,
}

// The different faces of a block
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockFace {
    // +X direction
    Right,
    Left,
    // +Z direction
    Front,
    Back,
    // +Y direction
    Top,
    Bottom,
}

impl BlockFace {
    pub fn to_rotation(&self) -> BlockRotation {
        match self {
            Self::Front => BlockRotation::None,
            Self::Right => BlockRotation::Once,
            Self::Back => BlockRotation::Twice,
            Self::Left => BlockRotation::Thrice,
            _ => unreachable!(),
        }
    }
    pub fn rotate(&self, rotation: BlockRotation) -> BlockFace {
        match self {
            BlockFace::Right => match rotation {
                BlockRotation::None => BlockFace::Right,
                BlockRotation::Once => BlockFace::Back,
                BlockRotation::Twice => BlockFace::Left,
                BlockRotation::Thrice => BlockFace::Front,
            },
            BlockFace::Front => match rotation {
                BlockRotation::None => BlockFace::Front,
                BlockRotation::Once => BlockFace::Right,
                BlockRotation::Twice => BlockFace::Back,
                BlockRotation::Thrice => BlockFace::Left,
            },
            BlockFace::Left => match rotation {
                BlockRotation::None => BlockFace::Left,
                BlockRotation::Once => BlockFace::Front,
                BlockRotation::Twice => BlockFace::Right,
                BlockRotation::Thrice => BlockFace::Back,
            },
            BlockFace::Back => match rotation {
                BlockRotation::None => BlockFace::Back,
                BlockRotation::Once => BlockFace::Left,
                BlockRotation::Twice => BlockFace::Front,
                BlockRotation::Thrice => BlockFace::Right,
            },
            BlockFace::Top => BlockFace::Top,
            BlockFace::Bottom => BlockFace::Bottom,
        }
    }

    pub fn reverse_rotate(&self, rotation: BlockRotation) -> BlockFace {
        return self.rotate(match rotation {
            BlockRotation::None => BlockRotation::None,
            BlockRotation::Once => BlockRotation::Thrice,
            BlockRotation::Twice => BlockRotation::Twice,
            BlockRotation::Thrice => BlockRotation::Once,
        });
    }

    pub fn opposite(&self) -> Self {
        match self {
            BlockFace::Right => BlockFace::Left,
            BlockFace::Left => BlockFace::Right,
            BlockFace::Front => BlockFace::Back,
            BlockFace::Back => BlockFace::Front,
            BlockFace::Top => BlockFace::Bottom,
            BlockFace::Bottom => BlockFace::Top,
        }
    }
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(untagged)]
enum FrictionJson {
    Surface {
        front: Option<f32>,
        back: Option<f32>,
        right: Option<f32>,
        left: Option<f32>,
        top: Option<f32>,
        bottom: Option<f32>,
    },
    Drag(f32),
}

impl Default for FrictionJson {
    fn default() -> Self {
        Self::Drag(f32::INFINITY)
    }
}
