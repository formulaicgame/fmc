use std::time::Duration;

use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    picking::{events::PointerPress, pointer::PointerButton},
    prelude::*,
};

use crate::ui::{DEFAULT_FONT_SIZE_PX, server::InterfaceNode};

use super::{DEFAULT_FONT_HANDLE, DEFAULT_FONT_SIZE};

pub(super) struct TextInputPlugin;
impl Plugin for TextInputPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreUpdate, edit)
            .add_systems(Update, (focus, update_text))
            .add_observer(focus_on_press)
            .add_observer(on_add_textbox);
    }
}

/// A text input field. A text component will be inserted as a child of the entity unless a text
/// entity is explicitly provided.
#[derive(Component)]
pub struct TextBox {
    pub width: Val,
    pub height: Val,
    pub text_entity: Entity,
    pub text: String,
    pub placeholder_text: String,
    pub font: Handle<Font>,
    pub font_size: FontSize,
    pub color: Color,
    pub shadow: bool,
    pub autofocus: bool,
}

impl TextBox {
    pub fn new(placeholder_text: &str) -> Self {
        Self {
            placeholder_text: placeholder_text.to_owned(),
            ..default()
        }
    }

    pub fn with_autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    pub fn with_text(mut self, text: &str) -> Self {
        self.text = text.to_owned();
        self
    }
}

impl Default for TextBox {
    fn default() -> Self {
        Self {
            width: Val::Auto,
            height: Val::Auto,
            text_entity: Entity::PLACEHOLDER,
            text: String::new(),
            placeholder_text: String::new(),
            font: DEFAULT_FONT_HANDLE,
            font_size: DEFAULT_FONT_SIZE,
            color: Color::WHITE,
            shadow: true,
            autofocus: false,
        }
    }
}

#[derive(Component)]
pub struct TextBoxFocus;

fn focus_on_press(
    mut press: On<PointerPress>,
    mut commands: Commands,
    text_boxes: Query<(), (With<TextBox>, Without<TextBoxFocus>, Without<InterfaceNode>)>,
    previous_focus: Query<Entity, (With<TextBoxFocus>, Without<InterfaceNode>)>,
) {
    if press.button != PointerButton::Primary || !text_boxes.contains(press.entity) {
        return;
    }
    press.propagate(false);

    if let Ok(previous) = previous_focus.single() {
        commands.entity(previous).remove::<TextBoxFocus>();
    }
    commands.entity(press.entity).insert(TextBoxFocus);
}

fn focus(
    mut commands: Commands,
    newly_visible: Query<(Entity, &TextBox, &InheritedVisibility), Changed<InheritedVisibility>>,
    previous_focus: Query<
        (Entity, Ref<InheritedVisibility>),
        (With<TextBoxFocus>, Without<InterfaceNode>),
    >,
    mut keyboard_input: MessageReader<KeyboardInput>,
) {
    let mut new_focus = false;

    for (entity, text_box, visibility) in newly_visible.iter() {
        if text_box.autofocus && visibility.get() {
            commands.entity(entity).insert(TextBoxFocus);
            new_focus = true;
            break;
        }
    }

    for input in keyboard_input.read() {
        // Only trigger on first press
        if !input.state.is_pressed() {
            continue;
        }

        if input.logical_key == Key::Escape {
            new_focus = true;
        }
    }

    if let Ok((entity, visibility)) = previous_focus.single() {
        if new_focus || (visibility.is_changed() && !visibility.get()) {
            commands.entity(entity).remove::<TextBoxFocus>();
        }
    }
}

fn on_add_textbox(
    add: On<Add<TextBox>>,
    mut commands: Commands,
    mut text_boxes: Query<&mut TextBox>,
    mut nodes: Query<(&mut Node, &mut ScrollPosition)>,
    parents: Query<&ChildOf>,
) {
    let mut text_box = text_boxes.get_mut(add.entity).unwrap();
    let has_text_entity = text_box.text_entity != Entity::PLACEHOLDER;

    // gui textboxes insert their own text, wrap their it in many layers of layout with the TextBox
    // on the outer entity
    let container = if has_text_entity {
        parents.get(text_box.text_entity).unwrap().parent()
    } else {
        add.entity
    };
    let (mut node, mut scroll_position) = nodes.get_mut(container).unwrap();
    node.overflow.x = OverflowAxis::Scroll;
    scroll_position.x = f32::MAX;

    if has_text_entity {
        return;
    }

    commands.entity(add.entity).with_children(|parent| {
        let mut text_commands = parent.spawn((
            Text::new(&text_box.text),
            TextLayout::no_wrap(),
            Pickable::IGNORE,
            TextFont {
                font: text_box.font.clone().into(),
                font_size: text_box.font_size,
                ..default()
            },
            TextColor(text_box.color),
            Node {
                position_type: PositionType::Absolute,
                ..default()
            },
        ));
        if text_box.shadow {
            text_commands.insert(TextShadow {
                offset: Vec2::splat(DEFAULT_FONT_SIZE_PX / 12.0),
                ..default()
            });
        }
        text_box.text_entity = text_commands.id();
    });
}

// TODO: TextBox should have an autofocus field.
// fn focus_text_box_on_interface_change(
//     mut commands: Commands,
//     focused_text_box: Query<Entity, With<FocusedTextBox>>,
//     text_box_query: Query<
//         (Entity, &InheritedVisibility),
//         (With<TextBox>, Changed<InheritedVisibility>),
//     >,
// ) {
//     for (entity, visibility) in text_box_query.iter() {
//         if let Ok(prev_entity) = focused_text_box.get_single() {
//             commands.entity(prev_entity).remove::<FocusedTextBox>();
//         }
//
//         if visibility.get() {
//             commands.entity(entity).insert(FocusedTextBox);
//             return;
//         }
//     }
// }

fn edit(
    mut focused_text_boxes: Query<(&mut TextBox, &InheritedVisibility), With<TextBoxFocus>>,
    mut keyboard_input: MessageReader<KeyboardInput>,
) {
    // A gui textbox and a server interface textbox are never visible at the same time.
    let Some((mut text_box, _)) = focused_text_boxes
        .iter_mut()
        .find(|(_, visibility)| visibility.get())
    else {
        keyboard_input.clear();
        return;
    };

    // TODO: There is currently no way to read the keyboard input properly. Res<Input<Keycode>> has
    // no utility function for discerning if it is a valid char, you have to match the whole thing,
    // but more importantly is does not consider the repeat properties of the WM.
    for input in keyboard_input.read() {
        if input.state != ButtonState::Pressed {
            continue;
        }

        match &input.logical_key {
            Key::Character(key) => {
                text_box.text.push_str(key.as_str());
            }
            Key::Backspace => {
                text_box.text.pop();
            }
            Key::Space => {
                text_box.text.push(' ');
            }
            _ => (),
        }
    }
}

fn update_text(
    time: Res<Time>,
    mut text_query: Query<&mut Text>,
    text_box_query: Query<(Ref<TextBox>, Has<TextBoxFocus>)>,
    mut removed_focus: RemovedComponents<TextBoxFocus>,
    mut cursor_timer: Local<Option<Timer>>,
    mut cursor_visible: Local<bool>,
) {
    for (text_box, has_focus) in text_box_query.iter() {
        if !text_box.is_changed() && !has_focus {
            continue;
        }

        let Ok(mut text) = text_query.get_mut(text_box.text_entity) else {
            continue;
        };
        text.clear();

        if !text_box.text.is_empty() {
            text.push_str(&text_box.text);
        } else if !has_focus {
            text.push_str(&text_box.placeholder_text);
        };

        if has_focus {
            let cursor_timer = cursor_timer.get_or_insert(Timer::new(
                Duration::from_secs_f32(0.5),
                TimerMode::Repeating,
            ));
            cursor_timer.tick(time.delta());

            if cursor_timer.just_finished() {
                *cursor_visible = !*cursor_visible;
            }

            if *cursor_visible {
                text.push('█');
            } else {
                text.push(' ');
            }
        }
    }

    for entity in removed_focus.read() {
        let Ok((text_box, _)) = text_box_query.get(entity) else {
            continue;
        };
        let Ok(mut text) = text_query.get_mut(text_box.text_entity) else {
            continue;
        };

        text.clear();

        if !text_box.text.is_empty() {
            text.push_str(&text_box.text);
        } else {
            text.push_str(&text_box.placeholder_text);
        };
    }
}
