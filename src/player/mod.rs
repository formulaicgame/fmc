use bevy::{
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow, WindowFocused},
};
use fmc_protocol::messages;

use crate::{
    game_state::GameState,
    networking::NetworkClient,
    settings::Settings,
    world::{MovesWithOrigin, Origin},
};

pub mod camera;

#[derive(Component)]
pub struct Player;

/// Contains everything needed to add first-person fly camera behavior to your game
pub struct PlayerPlugin;
impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(camera::CameraPlugin)
            .add_systems(Startup, setup_player)
            .add_systems(
                Update,
                (send_position_to_server, send_clicks).run_if(in_state(GameState::Playing)),
            )
            // TODO: This is another one of the things the server just sends on connection.
            // Workaround by just having it run all the time, but once the server can be notified
            // that the client is actually ready to receive it should be moved above with the rest.
            .add_systems(Update, handle_position_updates_from_server);
    }
}

fn setup_player(mut commands: Commands, settings: Res<Settings>) {
    commands
        .spawn((
            Player,
            Transform::from_translation(Vec3::NAN),
            Visibility::default(),
            MovesWithOrigin,
        ))
        .with_children(|parent| {
            parent
                .spawn((
                    camera::camera_bundle(&settings),
                    // TODO: This has to be inverted or the audio will be
                    SpatialListener {
                        left_ear_offset: Vec3::X * 0.2 / 2.0,
                        right_ear_offset: Vec3::X * 0.2 / -2.0,
                    },
                ))
                .with_children(|parent| {
                    parent
                        .spawn(camera::camera_model_bundle())
                        .observe(camera::on_camera_model_ready);
                });
        });
}

fn send_clicks(
    net: Res<NetworkClient>,
    cursor: Single<&CursorOptions, With<PrimaryWindow>>,
    mouse_button_input: Res<ButtonInput<MouseButton>>,
    mut focus_events: MessageReader<WindowFocused>,
    mut left_pressed: Local<bool>,
    mut right_pressed: Local<bool>,
) {
    let cursor_locked = cursor.grab_mode != CursorGrabMode::None;
    let focus_lost = focus_events.read().any(|event| !event.focused);
    let interrupted = focus_lost || !cursor_locked;

    if cursor_locked && !*left_pressed && mouse_button_input.just_pressed(MouseButton::Left) {
        net.send_message(messages::LeftClick::Press);
        *left_pressed = true;
    }
    if *left_pressed && (mouse_button_input.just_released(MouseButton::Left) || interrupted) {
        net.send_message(messages::LeftClick::Release);
        *left_pressed = false;
    }

    if cursor_locked && !*right_pressed && mouse_button_input.just_pressed(MouseButton::Right) {
        net.send_message(messages::RightClick::Press);
        *right_pressed = true;
    }
    if *right_pressed && (mouse_button_input.just_released(MouseButton::Right) || interrupted) {
        net.send_message(messages::RightClick::Release);
        *right_pressed = false;
    }
}

fn handle_position_updates_from_server(
    origin: Res<Origin>,
    mut position_events: MessageReader<messages::PlayerPosition>,
    mut player_query: Query<&mut Transform, With<Player>>,
) {
    for event in position_events.read() {
        let mut transform = player_query.single_mut().unwrap();
        transform.translation = origin.to_local(event.position);
    }
}

fn send_position_to_server(
    net: Res<NetworkClient>,
    origin: Res<Origin>,
    time: Res<Time>,
    player_transform: Query<&Transform, With<Player>>,
    mut last_time: Local<f32>,
    mut last_position: Local<Vec3>,
    mut was_moving: Local<bool>,
) {
    *last_time += time.delta_secs();
    if *last_time < 1.0 / 24.0 {
        // Fixed time is 1/144, but we want to send updates to the server at a more reasonable
        // cadence.
        return;
    }
    *last_time = 0.0;

    let transform = player_transform.single().unwrap();

    if *last_position == transform.translation {
        if !*was_moving {
            return;
        }
        *was_moving = false;
    } else {
        *was_moving = true;
    }
    *last_position = transform.translation;

    net.send_message(messages::PlayerPosition {
        position: origin.to_global(transform.translation),
    });
}
