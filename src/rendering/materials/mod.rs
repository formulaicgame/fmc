use bevy::{
    asset::{AssetEventSystems, uuid_handle},
    prelude::*,
    render::storage::ShaderBuffer,
};
use fmc_protocol::messages;

mod block_material;
mod model_material;
mod particle_material;
mod sky_material;

pub use block_material::BlockMaterial;
pub use model_material::{ModelMaterial, ModelMaterialExtension};
pub use particle_material::{PARTICLE_INSTANCES, ParticleMaterial};
pub use sky_material::SkyMaterial;

use crate::{
    assets::Materials,
    rendering::light_texture::LightTexture,
    world::{Chunk, Origin},
};

pub const LIGHT_ORIGIN_BUFFER: Handle<ShaderBuffer> =
    uuid_handle!("6d0c1f0e-52c7-4b1b-9a53-3f7e8c2d9b14");

pub struct MaterialsPlugin;
impl Plugin for MaterialsPlugin {
    fn build(&self, app: &mut App) {
        app.world_mut()
            .resource_mut::<Assets<ShaderBuffer>>()
            .insert(&LIGHT_ORIGIN_BUFFER, ShaderBuffer::from(vec![0i32; 4]))
            .unwrap();

        app.add_plugins(block_material::BlockMaterialPlugin)
            .add_plugins(sky_material::SkyMaterialPlugin)
            .add_plugins(particle_material::ParticleMaterialPlugin)
            .add_plugins(model_material::ModelMaterialPlugin);
        app.add_systems(
            PostUpdate,
            update_light_origin_buffer
                .after(crate::world::update_origin)
                .before(AssetEventSystems)
                .run_if(
                    resource_changed::<Origin>.or_else(resource_exists_and_changed::<LightTexture>),
                ),
        );
        app.add_systems(
            Update,
            update_materials.run_if(resource_exists::<Materials<BlockMaterial>>),
        );
    }
}

fn update_light_origin_buffer(
    origin: Res<Origin>,
    light_texture: Res<LightTexture>,
    mut buffers: ResMut<Assets<ShaderBuffer>>,
) {
    // The light texture is smol. We have to do some toroidal indexing and wrap around.
    // Done here to avoid having to do modulo on the gpu for every fragment.
    let texture_size = IVec3::splat((light_texture.size * Chunk::SIZE as u32) as i32);
    let light_origin = origin.as_ivec3().rem_euclid(texture_size);

    let mut buffer = buffers.get_mut(&LIGHT_ORIGIN_BUFFER).unwrap();
    buffer.clear();
    // Wgpu accepts 3 bytes, but some backends might not so we go 4
    buffer.extend_from_slice(&light_origin.extend(0).to_array());
}

fn update_materials(
    materials: Res<Materials<BlockMaterial>>,
    mut block_materials: ResMut<Assets<BlockMaterial>>,
    mut material_updates: MessageReader<messages::BlockMaterialUpdate>,
) {
    for material_update in material_updates.read() {
        let name = material_update.name();
        let Some(mut material) = materials
            .get(name)
            .and_then(|handle| block_materials.get_mut(handle))
        else {
            warn!("Received an update for an unknown block material '{name}'");
            continue;
        };

        match material_update {
            messages::BlockMaterialUpdate::BaseColor { color, .. } => {
                material.base_color = LinearRgba::from_vec4(*color);
            }
            messages::BlockMaterialUpdate::OverlayColor { color, .. } => {
                material.overlay_color = LinearRgba::from_vec4(*color);
            }
        }
    }
}
