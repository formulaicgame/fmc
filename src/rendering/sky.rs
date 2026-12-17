use bevy::prelude::*;
use fmc_protocol::messages;

use crate::{assets::AssetState, game_state::GameState, player::Player};

use super::materials::SkyMaterial;

pub struct SkyPlugin;
impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(OnEnter(AssetState::Loading), setup)
            .add_systems(OnEnter(GameState::Launcher), cleanup)
            .add_systems(Update, pass_time.run_if(in_state(GameState::Playing)));
    }
}

#[derive(Component)]
struct SkyBox;

fn cleanup(mut commands: Commands, skybox: Query<Entity, With<SkyBox>>) {
    if let Ok(entity) = skybox.single() {
        commands.entity(entity).despawn();
    }
}

fn setup(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    player: Single<Entity, With<Player>>,
    mut sky_materials: ResMut<Assets<SkyMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    commands.spawn((
        ChildOf(*player),
        Mesh3d(meshes.add(Cuboid::from_length(1000.0))),
        MeshMaterial3d(sky_materials.add(SkyMaterial {
            sky_texture: asset_server.load("server_assets/active/textures/sky.png"),
        })),
        SkyBox,
    ));

    commands.insert_resource(GlobalAmbientLight {
        color: Color::NONE,
        brightness: 1.0,
        affects_lightmapped_meshes: false,
    });
}

fn pass_time(
    mut ambient_light: ResMut<GlobalAmbientLight>,
    mut shader_data: MessageReader<messages::ShaderData>,
) {
    for data in shader_data.read() {
        let value = f32::from_bits(data.value);
        let mut slots = ambient_light.color.to_linear();

        match data.slot {
            0 => slots.red = value,
            1 => slots.green = value,
            2 => slots.blue = value,
            3 => slots.alpha = value,
            _ => continue,
        }

        ambient_light.color = slots.into();
    }
}
