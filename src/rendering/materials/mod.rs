use bevy::prelude::*;
use fmc_protocol::messages;

mod block_material;
mod model_material;
mod particle_material;
mod sky_material;

pub use block_material::BlockMaterial;
pub use model_material::{ModelMaterial, ModelMaterialExtension};
pub use particle_material::{PARTICLE_INSTANCES, ParticleMaterial};
pub use sky_material::SkyMaterial;

use crate::{assets::Materials, world::Origin};

pub struct MaterialsPlugin;
impl Plugin for MaterialsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(block_material::BlockMaterialPlugin)
            .add_plugins(sky_material::SkyMaterialPlugin)
            .add_plugins(particle_material::ParticleMaterialPlugin)
            .add_plugins(model_material::ModelMaterialPlugin);
        app.add_systems(
            PostUpdate,
            update_material_origin
                .after(crate::world::update_origin)
                .run_if(resource_changed::<Origin>),
        );
        app.add_systems(
            Update,
            update_materials.run_if(resource_exists::<Materials<BlockMaterial>>),
        );
    }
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

fn update_material_origin(
    origin: Res<Origin>,
    mut block_materials: ResMut<Assets<BlockMaterial>>,
    mut model_materials: ResMut<Assets<ModelMaterial>>,
    mut particle_materials: ResMut<Assets<ParticleMaterial>>,
) {
    for (_, material) in block_materials.iter_mut() {
        material.origin = origin.as_ivec3();
    }

    for (_, material) in model_materials.iter_mut() {
        material.extension.origin = origin.as_ivec3();
    }

    for (_, material) in particle_materials.iter_mut() {
        material.origin = origin.as_ivec3();
    }
}
