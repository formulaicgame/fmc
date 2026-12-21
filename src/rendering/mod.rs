use bevy::{asset::embedded_asset, prelude::*, shader::load_shader_library};

mod world;

mod clouds;
pub mod light_texture;
mod lighting;
pub mod materials;
mod sky;

pub struct RenderingPlugin;
impl Plugin for RenderingPlugin {
    fn build(&self, app: &mut App) {
        load_shader_library!(app, "shaders/lighting.wesl");
        embedded_asset!(app, "shaders/blocks.wesl");
        embedded_asset!(app, "shaders/models.wesl");
        embedded_asset!(app, "shaders/particles.wesl");
        embedded_asset!(app, "shaders/sky.wesl");

        app.add_plugins(materials::MaterialsPlugin)
            .add_plugins(world::ChunkMeshPlugin)
            .add_plugins(lighting::LightingPlugin)
            .add_plugins(light_texture::LightTexturePlugin)
            .add_plugins(clouds::CloudPlugin)
            .add_plugins(sky::SkyPlugin);
        app.configure_sets(
            Update,
            (RenderSet::UpdateBlocks, RenderSet::Light, RenderSet::Mesh).chain(),
        );
    }
}

// The update blocks -> relight -> mesh sequence needs to happen in the same frame for visual
// responsiveness.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum RenderSet {
    UpdateBlocks,
    Light,
    Mesh,
}
