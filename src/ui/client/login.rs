use bevy::{
    picking::{events::PointerPress, pointer::PointerButton},
    prelude::*,
};

use super::{GuiState, Interface, Interfaces};
use crate::{
    networking::Identity,
    ui::{client::widgets::*, text_input::TextBox},
};

pub struct LoginPlugin;
impl Plugin for LoginPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, interface_setup)
            .add_systems(Update, login_with_enter.run_if(in_state(GuiState::Login)))
            .add_observer(press_login_button);
    }
}

#[derive(Component)]
struct LoginButton;

#[derive(Component)]
struct Username;

fn interface_setup(mut commands: Commands, mut interfaces: ResMut<Interfaces>) {
    let entity = commands
        .spawn((
            Interface,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                row_gap: Val::Px(4.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            ImageNode {
                image: super::BACKGROUND,
                image_mode: NodeImageMode::Stretch,
                ..default()
            },
        ))
        .with_children(|parent| {
            parent
                .spawn(Node {
                    width: Val::Percent(30.0),
                    height: Val::Px(50.0),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    row_gap: Val::Percent(3.0),
                    ..default()
                })
                .with_children(|parent| {
                    parent.spawn_text("Enter username:");
                    parent
                        .spawn_textbox(TextBox::default().with_autofocus())
                        .insert(Username);
                    parent
                        .spawn_button(
                            "Play",
                            ButtonStyle {
                                color: Color::from(Srgba::GREEN),
                                ..default()
                            },
                        )
                        .insert(LoginButton);
                });
        })
        .id();

    interfaces.insert(GuiState::Login, entity);
}

fn press_login_button(
    mut press: On<PointerPress>,
    mut ui_state: ResMut<NextState<GuiState>>,
    mut identity: ResMut<Identity>,
    username: Query<&TextBox, With<Username>>,
    login_button: Query<(), With<LoginButton>>,
) {
    if press.button != PointerButton::Primary || !login_button.contains(press.entity) {
        return;
    }
    press.propagate(false);

    let username = &username.single().unwrap().text;

    if username.is_empty() {
        return;
    }

    identity.username = username.clone();
    identity.save();

    ui_state.set(GuiState::MainMenu);
}

fn login_with_enter(
    mut ui_state: ResMut<NextState<GuiState>>,
    mut identity: ResMut<Identity>,
    keys: Res<ButtonInput<KeyCode>>,
    username: Query<&TextBox, With<Username>>,
) {
    if !keys.just_pressed(KeyCode::Enter) {
        return;
    }

    let username = &username.single().unwrap().text;

    if username.is_empty() {
        return;
    }

    identity.username = username.clone();
    identity.save();

    ui_state.set(GuiState::MainMenu);
}
