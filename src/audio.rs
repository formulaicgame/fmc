use bevy::{audio::Volume, math::DVec3, prelude::*};
use fmc_protocol::messages;

use crate::{
    game_state::GameState,
    settings::Settings,
    world::{MovesWithOrigin, Origin},
};

pub const AUDIO_PATH: &str = "server_assets/active/audio/";

pub struct AudioPlugin;
impl Plugin for AudioPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup)
            .add_systems(Update, play_sounds.run_if(in_state(GameState::Playing)));
    }
}

fn setup(mut commands: Commands, settings: Res<Settings>) {
    commands.insert_resource(GlobalVolume::new(Volume::Linear(settings.volume)));
}

fn play_sounds(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    origin: Res<Origin>,
    mut sound_events: MessageReader<messages::Sound>,
) {
    for sound in sound_events.read() {
        commands.spawn((
            Transform::from_translation(origin.to_local(sound.position.unwrap_or(DVec3::ZERO))),
            AudioPlayer::<AudioSource>(asset_server.load(AUDIO_PATH.to_owned() + &sound.sound)),
            PlaybackSettings::DESPAWN
                .with_spatial(sound.position.is_some())
                .with_speed(sound.speed)
                .with_volume(Volume::Linear(sound.volume.clamp(0.0, 1.0))),
            MovesWithOrigin,
        ));
    }
}
