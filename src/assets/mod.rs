use bevy::prelude::*;

use crate::game_state::GameState;

mod block_textures;
mod materials;
pub mod models;
pub mod particles;
mod plugins;

pub use block_textures::BlockTextures;
pub use materials::Materials;
pub use plugins::PluginSystems;

// Assets are downloaded at connection over in 'src/networking.rs'. It matches the asset hash from
// the server config with the clients stored assets, and requests them if it doesn't have them.
// AssetState::Loading is set from there.
#[derive(States, Default, Debug, Clone, PartialEq, Eq, Hash)]
pub enum AssetState {
    #[default]
    Inactive,
    Downloading,
    Loading,
}

// TODO: This doesn't actually work, if there's any error it will panic.
// TODO: Loading will have to be async to not lag the client, need to show progress in the gui.
// Would also be nice to make all the functions private to their own modules, it makes the global
// namespace filthy.
pub struct AssetPlugin;
impl Plugin for AssetPlugin {
    fn build(&self, app: &mut App) {
        app.init_state::<AssetState>()
            .add_plugins(plugins::WasmPlugin)
            .add_plugins(models::ModelPlugin)
            .add_plugins(particles::ParticleEffectPlugin);

        app.add_systems(
            OnEnter(AssetState::Loading),
            (
                particles::load_particle_textures,
                block_textures::load_block_textures,
                plugins::load_plugins,
                ApplyDeferred,
                materials::load_materials,
                ApplyDeferred,
                particles::load_particle_effects,
                ApplyDeferred,
                models::load_models,
                crate::blocks::load_blocks,
                ApplyDeferred,
                crate::ui::server::load_interfaces,
                finish_loading,
            )
                .chain(),
        )
        .add_systems(OnEnter(GameState::Launcher), reset);
    }
}

fn reset(mut asset_state: ResMut<NextState<AssetState>>) {
    asset_state.set(AssetState::Inactive);
}

fn finish_loading(mut asset_state: ResMut<NextState<AssetState>>) {
    info!("Finished loading assets");
    asset_state.set(AssetState::Inactive);
}
