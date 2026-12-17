use bevy::{
    mesh::MeshVertexBufferLayoutRef,
    pbr::{MaterialPipeline, MaterialPipelineKey},
    prelude::*,
    render::render_resource::*,
    shader::ShaderRef,
};

const SKY_SHADER: &str = "embedded://fmc/rendering/shaders/sky.wesl";

pub struct SkyMaterialPlugin;
impl Plugin for SkyMaterialPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(MaterialPlugin::<SkyMaterial>::default());
    }
}

#[derive(Asset, AsBindGroup, Debug, Clone, TypePath)]
pub struct SkyMaterial {
    #[texture(0)]
    #[sampler(1)]
    pub sky_texture: Handle<Image>,
}

impl Material for SkyMaterial {
    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // Flip to see the inside of the sphere
        descriptor.primitive.front_face = FrontFace::Cw;
        Ok(())
    }

    fn fragment_shader() -> ShaderRef {
        SKY_SHADER.into()
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }
}
