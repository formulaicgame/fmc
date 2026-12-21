use std::{collections::HashMap, io::prelude::*};

use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageSampler, ImageType},
    prelude::*,
    render::render_resource::{TextureViewDescriptor, TextureViewDimension},
};

use fmc_protocol::messages;
use smallvec::SmallVec;

use crate::{
    assets::Materials,
    blocks::{Block, BlockFace, BlockId},
    game_state::GameState,
    networking::NetworkClient,
    rendering::materials::ParticleMaterial,
    settings::Settings,
    utils,
};

const PARTICLE_EFFECT_PATH: &str = "server_assets/active/particle_effects/";

// Particle effect asset ids are provided by the server on connection
pub type ParticleEffectAssetId = u32;

pub(super) struct ParticleEffectPlugin;
impl Plugin for ParticleEffectPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(OnEnter(GameState::Launcher), cleanup);
    }
}

fn cleanup(mut commands: Commands) {
    commands.remove_resource::<ParticleEffects>();
    commands.remove_resource::<ParticleTextures>();
}

#[derive(Resource, Deref)]
pub struct ParticleTextures(HashMap<String, Handle<Image>>);

impl ParticleTextures {
    pub fn get(&self, name: &str) -> Option<&Handle<Image>> {
        self.0.get(name)
    }
}

#[derive(Resource)]
pub struct ParticleEffects {
    effects: Vec<ParticleEffect>,
    name2id: HashMap<String, ParticleEffectAssetId>,
}

impl ParticleEffects {
    pub fn get(&self, id: ParticleEffectAssetId) -> Option<&ParticleEffect> {
        self.effects.get(id as usize)
    }

    pub fn get_id_by_name(&self, name: &str) -> Option<ParticleEffectAssetId> {
        self.name2id.get(name).cloned()
    }
}

#[derive(serde::Deserialize)]
pub struct ParticleEffect {
    #[serde(skip)]
    pub id: ParticleEffectAssetId,
    #[serde(skip)]
    pub material: Handle<ParticleMaterial>,
    position: Position,
    pub velocity: Velocity,
    pub count: u32,
    pub lifetime: [f32; 2],
    pub acceleration: Vec3,
    pub friction: Vec3,
    pub collision: bool,
    pub size_range: [f32; 2],
    #[serde(skip)]
    death: Option<Death>,
    pub terrain: Option<Terrain>,
}

#[derive(Copy, Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u32)]
pub enum Billboard {
    #[default]
    // Forwards towards the camera
    Camera = 0,
    // Only around the y-axis
    Vertical = 1,
    // Follows the velocity
    Velocity = 2,
    // Flat, facing up
    Horizontal = 3,
}

#[derive(serde::Deserialize)]
struct ParticleEffectJson {
    material: String,
    death: Option<DeathJson>,
    #[serde(flatten)]
    effect: ParticleEffect,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct DeathJson {
    collision: bool,
    min_density: Option<f32>,
    max_density: Option<f32>,
    distance: Option<f32>,
    contact_effects: Vec<ContactEffectsJson>,
}

#[derive(serde::Deserialize)]
struct ContactEffectsJson {
    #[serde(default)]
    blocks: Vec<String>,
    effects: Vec<ContactEffectJson>,
}

#[derive(serde::Deserialize)]
struct ContactEffectJson {
    effect: String,
    face: BlockFace,
    #[serde(default = "ContactEffectJson::default_chance")]
    chance: f32,
}

impl ContactEffectJson {
    fn default_chance() -> f32 {
        1.0
    }
}

impl DeathJson {
    fn resolve(
        self,
        effect_name: &str,
        server_config: &messages::ServerConfig,
    ) -> Result<Death, String> {
        let mut contact_effects = Vec::with_capacity(self.contact_effects.len());

        for contact in self.contact_effects {
            let mut blocks = SmallVec::new();
            for block_name in &contact.blocks {
                let Some(block_id) = server_config.block_ids.get(block_name) else {
                    return Err(format!(
                        "Misconfigured assets: the particle effect '{}' has contact effects for \
                        the block '{}', but the block does not exist.",
                        effect_name, block_name
                    ));
                };
                blocks.push(*block_id);
            }

            let mut effects = Vec::with_capacity(contact.effects.len());
            for contact_effect in contact.effects {
                let Some(effect) = server_config
                    .particle_effect_ids
                    .get(&contact_effect.effect)
                else {
                    return Err(format!(
                        "Misconfigured assets: the particle effect '{}' has the contact effect \
                        '{}', but the effect does not exist.",
                        effect_name, contact_effect.effect
                    ));
                };

                effects.push(ContactEffect {
                    effect: *effect,
                    face: contact_effect.face,
                    chance: contact_effect.chance,
                });
            }

            contact_effects.push(ContactEffects { blocks, effects });
        }

        Ok(Death {
            collision: self.collision,
            min_density: self.min_density,
            max_density: self.max_density,
            distance: self.distance.map(|distance| distance * distance),
            contact_effects,
        })
    }
}

struct Death {
    collision: bool,
    min_density: Option<f32>,
    max_density: Option<f32>,
    distance: Option<f32>,
    contact_effects: Vec<ContactEffects>,
}

struct ContactEffects {
    blocks: SmallVec<[BlockId; 4]>,
    effects: Vec<ContactEffect>,
}

pub struct ContactEffect {
    pub effect: ParticleEffectAssetId,
    pub face: BlockFace,
    pub chance: f32,
}

#[derive(Copy, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Terrain {
    Above,
}

impl ParticleEffect {
    pub fn can_die(&self) -> bool {
        self.death.is_some()
    }

    pub fn is_too_far(&self, distance_squared: f32) -> bool {
        let Some(death) = &self.death else {
            return false;
        };
        death.distance.is_some_and(|max| distance_squared > max)
    }

    pub fn is_fatal_collision(&self, block: &Block) -> bool {
        let Some(death) = &self.death else {
            return false;
        };

        if block.is_solid() {
            return death.collision;
        }

        let has_density_limit = death.min_density.is_some() || death.max_density.is_some();

        has_density_limit
            && death.min_density.is_none_or(|min| block.density() >= min)
            && death.max_density.is_none_or(|max| block.density() <= max)
    }

    pub fn contact_effects(&self, block_id: BlockId) -> &[ContactEffect] {
        let Some(death) = &self.death else {
            return &[];
        };
        death
            .contact_effects
            .iter()
            .find(|contact| contact.blocks.is_empty() || contact.blocks.contains(&block_id))
            .map(|contact| contact.effects.as_slice())
            .unwrap_or_default()
    }

    pub fn position(&self, rng: &mut utils::Rng) -> Vec3 {
        match self.position {
            Position::Circle {
                center,
                radius: [min, max],
                axis,
            } => {
                let angle = rng.next_f32() * std::f32::consts::TAU;
                let r = (min * min + (max * max - min * min) * rng.next_f32()).sqrt();
                let (a, b) = axis.normalize().any_orthonormal_pair();
                center + r * (angle.cos() * a + angle.sin() * b)
            }
            Position::Sphere {
                center,
                radius,
                sampling,
            } => {
                // https://stackoverflow.com/questions/54544971/how-to-generate-uniform-random-points-inside-d-dimension-ball-sphere
                let r = match sampling {
                    Sampling::Surface => radius,
                    Sampling::Volume => radius * rng.next_f32().cbrt(),
                };
                // Spawn randomly along the sphere surface using Archimedes's theorem
                let theta = rng.next_f32() * std::f32::consts::TAU;
                let z = rng.next_f32() * 2.0 - 1.0;
                let phi = z.acos();
                let sin_phi = phi.sin();
                let direction = Vec3::new(sin_phi * theta.cos(), sin_phi * theta.sin(), z);
                center + direction * r
            }
        }
    }

    pub fn velocity(&self, rng: &mut utils::Rng, position: Vec3) -> Vec3 {
        let (direction, speed) = match self.velocity {
            Velocity::Circle {
                center,
                axis,
                speed,
                ..
            } => {
                let axis = axis.normalize();
                let offset = position - center;
                let direction = (offset - axis * offset.dot(axis)).normalize();
                (direction, speed)
            }
            Velocity::Sphere { center, speed, .. } => ((position - center).normalize(), speed),
        };
        direction * (speed[0] + (speed[1] - speed[0]) * rng.next_f32())
    }
}

#[derive(serde::Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase")]
enum Position {
    Circle {
        center: Vec3,
        radius: [f32; 2],
        axis: Vec3,
    },
    Sphere {
        center: Vec3,
        radius: f32,
        sampling: Sampling,
    },
}

#[derive(Copy, Clone, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sampling {
    Surface,
    Volume,
}

#[derive(serde::Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase")]
pub enum Velocity {
    Circle {
        center: Vec3,
        axis: Vec3,
        speed: [f32; 2],
        #[serde(default)]
        wind: f32,
    },
    Sphere {
        center: Vec3,
        speed: [f32; 2],
        #[serde(default)]
        wind: f32,
    },
}

impl Velocity {
    pub fn wind(&self) -> f32 {
        match self {
            Self::Circle { wind, .. } | Self::Sphere { wind, .. } => *wind,
        }
    }
}

pub(super) fn load_particle_textures(
    mut commands: Commands,
    net: Res<NetworkClient>,
    mut images: ResMut<Assets<Image>>,
) {
    // TODO: https://github.com/bevyengine/bevy/pull/21628 will be available in 0.18 making all this
    // redundant.
    //
    // size of 16*16 png 8 bit indexed png
    let mut image_buffer = Vec::with_capacity(256);

    let path = Settings::data_dir().join("server_assets/active/textures/particles");
    let particle_directory = match std::fs::read_dir(&path) {
        Ok(dir) => dir,
        Err(e) => {
            net.disconnect(format!(
                "Misconfigured assets: Failed to read from the particle texture directory at '{}'\n\
                Error: {}",
                path.display(),
                e
            ));
            return;
        }
    };

    let path = Settings::data_dir().join("server_assets/active/textures/blocks");
    let block_directory = match std::fs::read_dir(&path) {
        Ok(dir) => dir,
        Err(e) => {
            net.disconnect(format!(
                "Misconfigured assets: Failed to read from the block texture directory at '{}'\n\
                Error: {}",
                path.display(),
                e
            ));
            return;
        }
    };

    let mut textures = HashMap::new();

    for dir_entry in particle_directory.chain(block_directory) {
        let path = match dir_entry {
            Ok(d) => d.path(),
            Err(e) => {
                net.disconnect(format!("Failed to read directory entry\nError: {}", e));
                return;
            }
        };

        let mut file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                net.disconnect(format!(
                    "Failed to open texture at {}\nError: {}",
                    path.display(),
                    e,
                ));
                return;
            }
        };

        image_buffer.clear();
        file.read_to_end(&mut image_buffer).ok();

        let mut image = Image::from_buffer(
            &image_buffer,
            ImageType::MimeType("image/png"),
            CompressedImageFormats::NONE,
            true,
            ImageSampler::Default,
            RenderAssetUsages::default(),
        )
        .unwrap();

        let rows = image.height() / image.width();
        if rows > 1 {
            // This errors on rows == 1, but it seems to work fine to pass them as array textures
            // anyways
            image.reinterpret_stacked_2d_as_array(rows).unwrap();
        }

        // NOTE: Bevy automatically infers this based on the dimensions, so if they image is square
        // it will infer TextureViewDimension::D2, which crashes because the shader expects an
        // array.
        image.texture_view_descriptor = Some(TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        });

        let name = path.file_name().unwrap().to_string_lossy();
        let parent = path
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        textures.insert(parent.to_owned() + "/" + &name, images.add(image));
    }

    commands.insert_resource(ParticleTextures(textures));
}

pub(super) fn load_particle_effects(
    mut commands: Commands,
    net: Res<NetworkClient>,
    server_config: Res<messages::ServerConfig>,
    materials: Res<Materials<ParticleMaterial>>,
) {
    let directory = match std::fs::read_dir(Settings::data_dir().join(PARTICLE_EFFECT_PATH)) {
        Ok(dir) => dir,
        Err(e) => {
            net.disconnect(&format!(
                "Misconfigured assets: Failed to read from the particle effect directory at '{}'\n Error: {}",
                PARTICLE_EFFECT_PATH, e
            ));
            return;
        }
    };

    let mut maybe_effects = Vec::new();
    maybe_effects.resize_with(server_config.particle_effect_ids.len(), || None);

    for dir_entry in directory {
        let path = match dir_entry {
            Ok(d) => d.path(),
            Err(e) => {
                net.disconnect(&format!(
                    "Misconfigured assets: Failed to read the file path of a particle effect\n\
                    Error: {}",
                    e
                ));
                return;
            }
        };

        let name = path.file_stem().unwrap().to_string_lossy().into_owned();

        let Some(id) = server_config.particle_effect_ids.get(&name) else {
            net.disconnect(format!(
                "Misconfigured assets: There's a particle effect named '{}' in the assets, but the server didn't send an id for it.",
                &name
            ));
            return;
        };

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

        let ParticleEffectJson {
            material,
            death,
            mut effect,
        } = match serde_json::from_reader(file) {
            Ok(e) => e,
            Err(e) => {
                net.disconnect(&format!(
                    "Misconfigured assets: Could not parse particle effect at '{}'\nError: {e}",
                    path.display()
                ));
                return;
            }
        };

        effect.id = *id;

        effect.material = match materials.get(&material) {
            Some(material) => material.clone(),
            None => {
                net.disconnect(format!(
                    "Misconfigured assets: The particle effect '{}' uses the particle material \
                    '{}', but the material does not exist.",
                    name, material
                ));
                return;
            }
        };

        effect.death = match death
            .map(|death| death.resolve(&name, &server_config))
            .transpose()
        {
            Ok(death) => death,
            Err(e) => {
                net.disconnect(e);
                return;
            }
        };

        let Some(maybe_effect) = maybe_effects.get_mut(*id as usize) else {
            net.disconnect(format!(
                "Misconfigured assets: The server sent the id '{}' for the particle effect '{}', but it is higher than the number of effects.",
                id, name
            ));
            return;
        };
        *maybe_effect = Some(effect);
    }

    for (name, id) in server_config.particle_effect_ids.iter() {
        if !matches!(maybe_effects.get(*id as usize), Some(Some(_))) {
            net.disconnect(&format!(
                "Misconfigured assets: Missing particle effect, no particle effect with the name '{}', make sure it is included in the assets",
                name
            ));
            return;
        }
    }

    commands.insert_resource(ParticleEffects {
        effects: maybe_effects.into_iter().flatten().collect(),
        name2id: server_config.particle_effect_ids.clone(),
    });
}
