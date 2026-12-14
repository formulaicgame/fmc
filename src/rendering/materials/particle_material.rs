use bevy::{
    asset::Handle,
    image::Image,
    prelude::*,
    reflect::TypePath,
    render::{render_resource::*, storage::ShaderBuffer},
    shader::ShaderRef,
};

const PARTICLE_SHADER: &str = "embedded://fmc/rendering/shaders/particles.wesl";

pub struct ParticleMaterialPlugin;
impl Plugin for ParticleMaterialPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(MaterialPlugin::<ParticleMaterial>::default());
    }
}

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
#[uniform(0, ParticleMaterialUniform)]
pub struct ParticleMaterial {
    #[texture(1, dimension = "2d_array")]
    #[sampler(2)]
    pub texture: Handle<Image>,

    /// 3d texture holding the light level of every block.
    #[texture(3, dimension = "3d")]
    #[sampler(4)]
    pub light_texture: Handle<Image>,

    #[storage(5, read_only)]
    pub instances: Handle<ShaderBuffer>,

    /// The world's chunk origin
    pub origin: IVec3,
}

impl Material for ParticleMaterial {
    fn enable_shadows() -> bool {
        false
    }

    fn enable_prepass() -> bool {
        false
    }

    fn vertex_shader() -> ShaderRef {
        PARTICLE_SHADER.into()
    }

    fn fragment_shader() -> ShaderRef {
        PARTICLE_SHADER.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Mask(0.5)
    }
}

#[derive(Clone, Default, ShaderType)]
struct ParticleMaterialUniform {
    origin: IVec3,
}

impl From<&ParticleMaterial> for ParticleMaterialUniform {
    fn from(material: &ParticleMaterial) -> Self {
        Self {
            origin: material.origin,
        }
    }
}
