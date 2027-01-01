use bevy::{
    asset::{Handle, uuid_handle},
    image::Image,
    mesh::MeshVertexBufferLayoutRef,
    pbr::{MaterialPipeline, MaterialPipelineKey},
    prelude::*,
    reflect::TypePath,
    render::{render_resource::*, storage::ShaderBuffer},
    shader::ShaderRef,
};

use crate::assets::particles::Billboard;

pub const PARTICLE_INSTANCES: Handle<ShaderBuffer> =
    uuid_handle!("0f73ae6c-990d-44e6-851e-c6d0177bf674");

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
    pub texture: Option<Handle<Image>>,

    /// 3d texture holding the light level of every block.
    #[texture(3, dimension = "3d")]
    #[sampler(4)]
    pub light_texture: Handle<Image>,

    #[storage(5, read_only)]
    pub instances: Handle<ShaderBuffer>,

    /// The world's chunk origin modulo the size of the light texture
    #[storage(6, read_only)]
    pub light_origin: Handle<ShaderBuffer>,

    /// How many textures the layers of the texture are split between, each particle picks one
    pub texture_count: u32,

    /// For each particle spawned, render it with a smaller section of the texture. Measured in
    /// 1/16 units, first element is minimum amount, last is max
    pub random_uv: Option<UVec2>,

    /// How the particle is rotated to face the camera
    pub billboard: Billboard,

    /// Don't adjust the color brightness based on light level
    pub unlit: bool,

    /// Maximum rotation speed in radians per second, in either direction
    pub spin: f32,

    /// Duration the texture's frames are spread over, the particle's lifetime if not set
    pub animation_duration: Option<f32>,

    /// Distances from the camera where the particle starts fading and where it is invisible
    pub fade_distance: Option<Vec2>,
}

impl ParticleMaterial {
    /// Copy of the material that uses another texture. Returns None if the layers of the texture
    /// can't be split evenly between the material's texture count.
    pub fn with_texture(&self, texture: &Handle<Image>, images: &Assets<Image>) -> Option<Self> {
        let size = images.get(texture)?.texture_descriptor.size;
        if size.depth_or_array_layers % self.texture_count != 0 {
            return None;
        }

        Some(Self {
            texture: Some(texture.clone()),
            ..self.clone()
        })
    }
}

impl Material for ParticleMaterial {
    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.buffers = vec![layout.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(1),
        ])?];

        let is_prepass = descriptor
            .vertex
            .shader_defs
            .contains(&"PREPASS_PIPELINE".into());

        // TODO: For some reason some particles fail the depth test when billboarded with
        // Billboard::Camera on Metal. Doesn't seems to be math optimizations. I tried to mark the
        // position as @invariant. A corner of a quad here and there just gets the wrong depth.
        // Could also fix this in shader by just applying the same depth to all corners.
        if !is_prepass && let Some(depth_stencil) = descriptor.depth_stencil.as_mut() {
            depth_stencil.bias.constant = 16;
        }

        Ok(())
    }

    fn enable_shadows() -> bool {
        false
    }

    fn vertex_shader() -> ShaderRef {
        PARTICLE_SHADER.into()
    }

    fn fragment_shader() -> ShaderRef {
        PARTICLE_SHADER.into()
    }

    fn prepass_vertex_shader() -> ShaderRef {
        PARTICLE_SHADER.into()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        PARTICLE_SHADER.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Mask(0.5)
    }
}

#[derive(Clone, Default, ShaderType)]
struct ParticleMaterialUniform {
    texture_count: u32,
    random_uv: UVec2,
    billboard: u32,
    unlit: u32,
    spin: f32,
    animation_duration: f32,
    fade_distance: Vec2,
}

impl From<&ParticleMaterial> for ParticleMaterialUniform {
    fn from(material: &ParticleMaterial) -> Self {
        Self {
            texture_count: material.texture_count,
            random_uv: material.random_uv.unwrap_or(UVec2::ZERO),
            billboard: material.billboard as u32,
            unlit: material.unlit as u32,
            spin: material.spin,
            animation_duration: material.animation_duration.unwrap_or(0.0),
            fade_distance: material.fade_distance.unwrap_or(Vec2::ZERO),
        }
    }
}
