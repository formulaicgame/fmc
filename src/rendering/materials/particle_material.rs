use bevy::{
    asset::Handle, image::Image, prelude::*, reflect::TypePath, render::render_resource::*,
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
    pub base_color: Srgba,
    // Min and max lifetime of the particle. The exact lifetime is sampled in the shader using the
    // mesh tag as seed, ensuring it's the same as the entity lifetime.
    pub lifetime: Vec2,
    pub animation_duration: f32,
    pub vertical_billboard: u32,
    pub unlit: u32,
    // Samples a smaller section of the texture for each particle.
    pub random_uv: UVec2,
    pub spawn_time: f32,

    /// 3d texture holding the light level of every block.
    #[texture(3, dimension = "3d")]
    #[sampler(4)]
    pub light_texture: Handle<Image>,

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
    base_color: Vec4,
    lifetime: Vec2,
    animation_duration: f32,
    vertical_billboard: u32,
    unlit: u32,
    random_uv: UVec2,
    spawn_time: f32,
    origin: IVec3,
}

impl From<&ParticleMaterial> for ParticleMaterialUniform {
    fn from(material: &ParticleMaterial) -> Self {
        Self {
            base_color: material.base_color.to_vec4(),
            lifetime: material.lifetime,
            animation_duration: material.animation_duration,
            vertical_billboard: material.vertical_billboard,
            unlit: material.unlit,
            random_uv: material.random_uv,
            spawn_time: material.spawn_time,
            origin: material.origin,
        }
    }
}
