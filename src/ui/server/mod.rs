use std::collections::HashMap;

use bevy::{
    asset::RenderAssetUsages,
    ecs::system::{EntityCommands, SystemParam},
    image::{CompressedImageFormats, ImageSampler},
    input::keyboard::Key,
    picking::{
        Pickable,
        events::{PointerPress, PointerRelease},
        hover::Hovered,
        pointer::PointerButton,
    },
    prelude::*,
    window::{CursorOptions, PrimaryWindow},
};
use serde::Deserialize;

use crate::{
    assets::PluginSystems,
    game_state::GameState,
    networking::NetworkClient,
    settings::Settings,
    ui::{DEFAULT_FONT_HANDLE, DEFAULT_FONT_SIZE_PX, InterfaceCursor, text_input::TextBox},
};

use super::client::GuiState;

const INTERFACE_CONFIG_PATH: &str = "server_assets/active/interfaces/";
const INTERFACE_TEXTURE_PATH: &str = "server_assets/active/textures/interfaces/";

pub struct ServerInterfacesPlugin;
impl Plugin for ServerInterfacesPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<InterfaceVisibilityEvent>()
            .add_message::<InterfaceEvent>()
            .add_observer(press_events)
            .add_observer(release_events)
            .add_systems(
                Update,
                (
                    hover_events,
                    text_changed_events.before(PluginSystems),
                    (
                        handle_escape.before(PluginSystems),
                        handle_visibility_events,
                        update_interfaces,
                    )
                        .chain(),
                )
                    .run_if(in_state(GameState::Playing)),
            )
            .add_systems(OnEnter(GameState::Launcher), cleanup);
    }
}

// This is inserted for every node in the interface that has an interface path.
#[derive(Component)]
pub struct InterfaceNode {
    pub interface: Entity,
}

#[derive(Component, Default)]
struct InterfaceButton;

// Maps interface names to their root entity, e.g. "inventory", but NOT "inventory/equipment".
// The interface names are extracted from their file names.
#[derive(Resource, Deref, DerefMut, Default)]
pub struct Interfaces(HashMap<String, Entity>);

pub fn load_interfaces(
    mut commands: Commands,
    net: Res<NetworkClient>,
    asset_server: Res<AssetServer>,
) {
    let mut interfaces = Interfaces::default();

    let directory = match std::fs::read_dir(Settings::data_dir().join(INTERFACE_CONFIG_PATH)) {
        Ok(dir) => dir,
        Err(e) => {
            net.disconnect(format!(
                "Misconfigured assets: Failed to read from interface configuration directory at '{}'\n\
                Error: {}",
                INTERFACE_CONFIG_PATH, e
            ));
            return;
        }
    };

    for dir_entry in directory {
        let entry = match dir_entry {
            Ok(d) => d,
            Err(e) => {
                net.disconnect(format!(
                    "Failed to read entry in the interface configuration directory\nError: {}",
                    e
                ));
                return;
            }
        };

        // Skip non-game interfaces, they have their own directory
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }

        let file_path = entry.path();

        let file = match std::fs::File::open(&file_path) {
            Ok(f) => f,
            Err(e) => {
                net.disconnect(format!(
                    "Failed to open interface configuration at: '{}'\nError: {}",
                    &file_path.display(),
                    e
                ));
                return;
            }
        };

        let mut node_config: NodeConfig = match serde_json::from_reader(&file) {
            Ok(c) => c,
            Err(e) => {
                net.disconnect(format!(
                    "Misconfigured assets: Failed to read interface configuration at: '{}'\n\
                Error: {}",
                    &file_path.display(),
                    e
                ));
                return;
            }
        };

        // (Probably) safe to unwrap here, as it has already loaded a file with the name.
        let interface_name = file_path.file_stem().unwrap().to_string_lossy().to_string();

        let mut interface_commands = commands.spawn((
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                ..default()
            },
            Interface {
                name: interface_name.clone(),
                is_open: false,
                templates: std::mem::take(&mut node_config.templates),
            },
            Visibility::Hidden,
            Pickable::IGNORE,
        ));

        if let Some(z_index) = node_config.z_index {
            interface_commands.insert(GlobalZIndex(z_index));
        }

        let interface_entity = interface_commands.id();
        interface_commands.with_children(|parent| {
            let mut entity_commands = parent.spawn_empty();
            spawn_node(
                &mut entity_commands,
                interface_entity,
                &node_config,
                &asset_server,
            );
        });

        interfaces.insert(interface_name, interface_entity);
    }

    commands.insert_resource(interfaces);
}

// NOTE(WORKAROUND): When spawning an Image, the dimensions of the image are
// inferred, but if it has children they're discarded and it uses the size of the children
// instead. Images must therefore be spawned with defined width/height to display correctly.
fn read_image_dimensions(image_path: &str) -> Vec2 {
    let image_data = match std::fs::read(
        Settings::data_dir().join(INTERFACE_TEXTURE_PATH.to_owned() + image_path),
    ) {
        Ok(i) => i,
        Err(_) => {
            return Vec2::ZERO;
        }
    };

    let image = match Image::from_buffer(
        &image_data,
        bevy::image::ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        false,
        ImageSampler::Default,
        RenderAssetUsages::default(),
    ) {
        Ok(i) => i,
        Err(_) => {
            return Vec2::ZERO;
        }
    };

    return image.size_f32();
}

// TODO: The server needs to validate that no interfaces share a name. The client doesn't
// need to care, it will just overwrite. It is hard to do with this recursion too.
pub fn spawn_node(
    entity_commands: &mut EntityCommands,
    interface: Entity,
    config: &NodeConfig,
    asset_server: &AssetServer,
) {
    entity_commands.insert(if config.image.is_some() {
        Pickable::default()
    } else {
        Pickable::IGNORE
    });

    if let Some(z_index) = config.z_index {
        entity_commands.insert(ZIndex(z_index));
    }

    if let Some(path) = &config.path {
        entity_commands.insert((
            InterfaceNode { interface },
            Name::new(path.clone()),
            Hovered::default(),
        ));
    }

    let node: Node = if let Some(image_path) = &config.image {
        let dimensions = read_image_dimensions(&image_path);
        let mut node: Node = config.style.clone().into();
        if node.width == Val::Auto {
            node.width = Val::Px(dimensions.x);
        }
        if node.height == Val::Auto {
            node.height = Val::Px(dimensions.y);
        }
        node
    } else {
        config.style.clone().into()
    };

    entity_commands.insert((
        node,
        BackgroundColor::from(config.background_color.unwrap_or(Color::NONE)),
        BorderColor::from(config.border_color.unwrap_or(Color::NONE)),
    ));

    if let Some(path) = &config.image {
        entity_commands.insert(ImageNode {
            image: asset_server.load(INTERFACE_TEXTURE_PATH.to_owned() + &path),
            image_mode: NodeImageMode::Stretch,
            visual_box: VisualBox::BorderBox,
            ..default()
        });
    }

    match &config.content {
        NodeContent::Nodes(nodes) => {
            entity_commands.with_children(|parent| {
                for child_config in nodes.iter() {
                    let mut parent_entity_commands = parent.spawn_empty();
                    spawn_node(
                        &mut parent_entity_commands,
                        interface,
                        child_config,
                        asset_server,
                    )
                }
            });
        }
        NodeContent::Button(nodes) => {
            entity_commands.insert((InterfaceButton, Pickable::default()));
            entity_commands.with_children(|parent| {
                for child_config in nodes.iter() {
                    let mut parent_entity_commands = parent.spawn_empty();
                    spawn_node(
                        &mut parent_entity_commands,
                        interface,
                        child_config,
                        asset_server,
                    )
                }
            });
        }
        NodeContent::TextBox {
            placeholder,
            font_size,
            color,
            font,
            shadow,
        } => {
            let mut text_box = TextBox::new(placeholder);
            if let Some(font) = font {
                text_box.font = asset_server.load(format!("server_assets/active/{font}"));
            }
            if let Some(font_size) = font_size {
                text_box.font_size = FontSize::Px(*font_size);
            }
            if let Some(color) = color {
                text_box.color = *color;
            }
            if let Some(shadow) = shadow {
                text_box.shadow = *shadow;
            }
            entity_commands.insert((text_box, Pickable::default()));
        }
        NodeContent::Text {
            text,
            font_size,
            color,
            font,
            shadow,
        } => {
            let font: Handle<Font> = match font {
                Some(font) => asset_server.load(format!("server_assets/active/{font}")),
                None => DEFAULT_FONT_HANDLE,
            };

            entity_commands.with_children(|parent| {
                let mut text_commands = parent.spawn((
                    Node::default(),
                    Pickable::IGNORE,
                    Text::new(text),
                    TextFont {
                        font: font.into(),
                        font_size: FontSize::Px(*font_size),
                        ..default()
                    },
                    TextColor(*color),
                ));
                if shadow.unwrap_or(true) {
                    text_commands.insert(TextShadow {
                        offset: Vec2::splat(DEFAULT_FONT_SIZE_PX / 12.0),
                        ..default()
                    });
                }
            });
        }
        NodeContent::None => (),
    }
}

pub fn spawn_template(
    entity_commands: &mut EntityCommands,
    interface: Entity,
    name: &str,
    config: &NodeConfig,
    asset_server: &AssetServer,
) {
    let mut config = config.clone();
    config.path = Some(name.to_owned());
    spawn_node(entity_commands, interface, &config, asset_server);
}

fn cleanup(
    mut commands: Commands,
    interfaces: Option<Res<Interfaces>>,
    mut interface_cursor: ResMut<InterfaceCursor>,
) {
    interface_cursor.0 = false;

    if let Some(interfaces) = interfaces {
        for interface_entity in interfaces.values() {
            commands.entity(*interface_entity).despawn();
        }
    }
}

/// Event used by keybindings to toggle an interface open or closed.
#[derive(Message)]
pub struct InterfaceVisibilityEvent {
    pub interface_entity: Entity,
    pub visible: bool,
}

pub struct InterfaceTarget {
    pub interface: String,
    pub node: Entity,
}

/// Event for plugins to keep track of interface state
#[derive(Message)]
pub enum InterfaceEvent {
    Pressed {
        target: Option<InterfaceTarget>,
        button: PointerButton,
    },
    Released {
        target: Option<InterfaceTarget>,
        button: PointerButton,
    },
    Entered(InterfaceTarget),
    Left(InterfaceTarget),
    TextChanged {
        target: InterfaceTarget,
        text: String,
    },
}

impl InterfaceEvent {
    pub fn interface_name(&self) -> Option<&str> {
        self.target().map(|target| target.interface.as_str())
    }

    fn target(&self) -> Option<&InterfaceTarget> {
        match self {
            Self::Pressed { target, .. } | Self::Released { target, .. } => target.as_ref(),
            Self::Entered(target) | Self::Left(target) | Self::TextChanged { target, .. } => {
                Some(target)
            }
        }
    }
}

fn text_changed_events(
    text_boxes: Query<(Entity, &InterfaceNode, Ref<TextBox>), Changed<TextBox>>,
    interfaces: Query<&Interface>,
    mut interface_events: MessageWriter<InterfaceEvent>,
) {
    for (node, interface_node, text_box) in text_boxes.iter() {
        if text_box.is_added() {
            continue;
        }

        let Ok(interface) = interfaces.get(interface_node.interface) else {
            continue;
        };

        interface_events.write(InterfaceEvent::TextChanged {
            target: InterfaceTarget {
                interface: interface.name.clone(),
                node,
            },
            text: text_box.text.clone(),
        });
    }
}

fn cursor_visible(cursor: &Query<&CursorOptions, With<PrimaryWindow>>) -> bool {
    cursor.single().is_ok_and(|cursor| cursor.visible)
}

fn hover_events(
    cursor: Query<&CursorOptions, With<PrimaryWindow>>,
    hovered: Query<(Entity, &InterfaceNode, Ref<Hovered>), Changed<Hovered>>,
    interfaces: Query<&Interface>,
    mut interface_events: MessageWriter<InterfaceEvent>,
) {
    if !cursor_visible(&cursor) {
        return;
    }

    for (node, interface_node, hovered) in hovered.iter() {
        if hovered.is_added() {
            continue;
        }

        let Ok(interface) = interfaces.get(interface_node.interface) else {
            continue;
        };
        let target = InterfaceTarget {
            interface: interface.name.clone(),
            node,
        };

        interface_events.write(if hovered.get() {
            InterfaceEvent::Entered(target)
        } else {
            InterfaceEvent::Left(target)
        });
    }
}

fn press_events(
    press: On<PointerPress>,
    targets: PointerTargets,
    mut interface_events: MessageWriter<InterfaceEvent>,
) {
    if press.original_event_target() != press.entity || !targets.cursor_visible() {
        return;
    }

    let target = if targets.is_window(press.entity) {
        None
    } else {
        let Some(target) = targets.node(press.entity) else {
            return;
        };
        Some(target)
    };

    interface_events.write(InterfaceEvent::Pressed {
        target,
        button: press.button,
    });
}

fn release_events(
    release: On<PointerRelease>,
    targets: PointerTargets,
    mut interface_events: MessageWriter<InterfaceEvent>,
) {
    if release.original_event_target() != release.entity || !targets.cursor_visible() {
        return;
    }

    let target = if targets.is_window(release.entity) {
        None
    } else {
        let Some(target) = targets.node(release.entity) else {
            return;
        };
        Some(target)
    };

    interface_events.write(InterfaceEvent::Released {
        target,
        button: release.button,
    });
}

#[derive(SystemParam)]
struct PointerTargets<'w, 's> {
    windows: Query<'w, 's, &'static CursorOptions, With<PrimaryWindow>>,
    buttons: Query<'w, 's, &'static InterfaceNode, Or<(With<InterfaceButton>, With<TextBox>)>>,
    interfaces: Query<'w, 's, &'static Interface>,
}

impl PointerTargets<'_, '_> {
    fn cursor_visible(&self) -> bool {
        self.windows.single().is_ok_and(|cursor| cursor.visible)
    }

    fn is_window(&self, entity: Entity) -> bool {
        self.windows.contains(entity)
    }

    fn node(&self, entity: Entity) -> Option<InterfaceTarget> {
        let interface_node = self.buttons.get(entity).ok()?;
        let interface = self.interfaces.get(interface_node.interface).ok()?;
        Some(InterfaceTarget {
            interface: interface.name.clone(),
            node: entity,
        })
    }
}

#[derive(Default, Deserialize, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct NodeConfig {
    /// Optional name, the server uses this when referring to an interfaces.
    path: Option<String>,
    /// Style used to render the interface node.
    style: NodeStyle,
    /// Content contained by the node.
    content: NodeContent,
    /// Image displayed in the node.
    image: Option<String>,
    /// Fill color, can be used to tint image
    background_color: Option<Color>,
    /// Color used for borders
    border_color: Option<Color>,
    z_index: Option<i32>,
    templates: HashMap<String, NodeConfig>,
}

#[derive(Component)]
pub struct Interface {
    name: String,
    is_open: bool,
    templates: HashMap<String, NodeConfig>,
}

impl Interface {
    pub fn template(&self, name: &str) -> Option<&NodeConfig> {
        self.templates.get(name)
    }
}

// Wrapper for 'Style' that is deserializable
#[derive(Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
struct NodeStyle {
    display: Display,
    box_sizing: BoxSizing,
    position_type: PositionType,
    overflow: Overflow,
    scrollbar_width: f32,
    overflow_clip_margin: OverflowClipMargin,
    left: Val,
    right: Val,
    top: Val,
    bottom: Val,
    width: Val,
    height: Val,
    min_width: Val,
    min_height: Val,
    max_width: Val,
    max_height: Val,
    aspect_ratio: Option<f32>,
    align_items: AlignItems,
    justify_items: JustifyItems,
    align_self: AlignSelf,
    justify_self: JustifySelf,
    align_content: AlignContent,
    justify_content: JustifyContent,
    direction: InlineDirection,
    margin: Rect,
    padding: Rect,
    border: Rect,
    border_radius: BorderRadius,
    flex_direction: FlexDirection,
    flex_wrap: FlexWrap,
    flex_grow: f32,
    flex_shrink: f32,
    flex_basis: Val,
    row_gap: Val,
    column_gap: Val,
    grid_auto_flow: GridAutoFlow,
    grid_template_rows: Vec<RepeatedGridTrack>,
    grid_template_columns: Vec<RepeatedGridTrack>,
    grid_auto_rows: Vec<GridTrack>,
    grid_auto_columns: Vec<GridTrack>,
    grid_row: GridPlacement,
    grid_column: GridPlacement,
}

impl Default for NodeStyle {
    fn default() -> Self {
        Self {
            display: Display::DEFAULT,
            box_sizing: BoxSizing::DEFAULT,
            position_type: PositionType::DEFAULT,
            left: Val::Auto,
            right: Val::Auto,
            top: Val::Auto,
            bottom: Val::Auto,
            flex_direction: FlexDirection::DEFAULT,
            flex_wrap: FlexWrap::DEFAULT,
            align_items: AlignItems::DEFAULT,
            justify_items: JustifyItems::DEFAULT,
            align_self: AlignSelf::DEFAULT,
            justify_self: JustifySelf::DEFAULT,
            align_content: AlignContent::DEFAULT,
            justify_content: JustifyContent::DEFAULT,
            direction: InlineDirection::default(),
            margin: Rect::default(),
            padding: Rect::default(),
            border: Rect::default(),
            border_radius: BorderRadius::default(),
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Val::Auto,
            width: Val::Auto,
            height: Val::Auto,
            min_width: Val::Auto,
            min_height: Val::Auto,
            max_width: Val::Auto,
            max_height: Val::Auto,
            aspect_ratio: None,
            overflow: Overflow::DEFAULT,
            scrollbar_width: 0.0,
            overflow_clip_margin: OverflowClipMargin::DEFAULT,
            row_gap: Val::ZERO,
            column_gap: Val::ZERO,
            grid_auto_flow: GridAutoFlow::DEFAULT,
            grid_template_rows: Vec::new(),
            grid_template_columns: Vec::new(),
            grid_auto_rows: Vec::new(),
            grid_auto_columns: Vec::new(),
            grid_column: GridPlacement::DEFAULT,
            grid_row: GridPlacement::DEFAULT,
        }
    }
}

impl From<NodeStyle> for Node {
    fn from(value: NodeStyle) -> Self {
        Node {
            display: value.display,
            box_sizing: value.box_sizing,
            position_type: value.position_type,
            overflow: value.overflow,
            scrollbar_width: value.scrollbar_width,
            overflow_clip_margin: value.overflow_clip_margin,
            left: value.left,
            right: value.right,
            top: value.top,
            bottom: value.bottom,
            width: value.width,
            height: value.height,
            min_width: value.min_width,
            min_height: value.min_height,
            max_width: value.max_width,
            max_height: value.max_height,
            aspect_ratio: value.aspect_ratio,
            align_items: value.align_items,
            justify_items: value.justify_items,
            align_self: value.align_self,
            justify_self: value.justify_self,
            align_content: value.align_content,
            justify_content: value.justify_content,
            direction: value.direction,
            margin: value.margin.into(),
            padding: value.padding.into(),
            border: value.border.into(),
            border_radius: value.border_radius,
            flex_direction: value.flex_direction,
            flex_wrap: value.flex_wrap,
            flex_grow: value.flex_grow,
            flex_shrink: value.flex_shrink,
            flex_basis: value.flex_basis,
            row_gap: value.row_gap,
            column_gap: value.column_gap,
            grid_auto_flow: value.grid_auto_flow,
            grid_template_rows: value.grid_template_rows,
            grid_template_columns: value.grid_template_columns,
            grid_auto_rows: value.grid_auto_rows,
            grid_auto_columns: value.grid_auto_columns,
            grid_row: value.grid_row,
            grid_column: value.grid_column,
        }
    }
}

// TODO: As json I want it to be like "content: [..]" for Nodes, but all others should be
// adjacently tagged like "content: {type: item_box_section, fields...}". Maybe the adjacently
// tagged ones need to be another enum that is wrapped by one of this enums variants.
#[derive(Default, Deserialize, Clone)]
enum NodeContent {
    #[default]
    None,
    // Layout nodes
    Nodes(Vec<NodeConfig>),
    // Customizable button that has its interactions sent to the server.
    Button(Vec<NodeConfig>),
    // Text input
    TextBox {
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        font_size: Option<f32>,
        #[serde(default)]
        color: Option<Color>,
        #[serde(default)]
        font: Option<String>,
        #[serde(default)]
        shadow: Option<bool>,
    },
    // A text field
    Text {
        text: String,
        font_size: f32,
        color: Color,
        #[serde(default)]
        font: Option<String>,
        #[serde(default)]
        shadow: Option<bool>,
    },
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct Rect {
    left: Option<Val>,
    right: Option<Val>,
    top: Option<Val>,
    bottom: Option<Val>,
}

impl From<Rect> for UiRect {
    fn from(value: Rect) -> Self {
        UiRect {
            left: value.left.unwrap_or(Val::Px(0.0)),
            right: value.right.unwrap_or(Val::Px(0.0)),
            top: value.top.unwrap_or(Val::Px(0.0)),
            bottom: value.bottom.unwrap_or(Val::Px(0.0)),
        }
    }
}

fn handle_visibility_events(
    mut interface_query: Query<&mut Interface>,
    mut interface_visibility_events: MessageReader<InterfaceVisibilityEvent>,
) {
    for event in interface_visibility_events.read() {
        let mut interface = interface_query.get_mut(event.interface_entity).unwrap();
        interface.is_open = event.visible;
    }
}

fn update_interfaces(
    gui_state: Res<State<GuiState>>,
    mut interface_query: Query<(&Interface, &mut Visibility)>,
) {
    let gui_open = *gui_state.get() != GuiState::None;

    for (interface, mut visibility) in interface_query.iter_mut() {
        let shown = interface.is_open && !gui_open;

        visibility.set_if_neq(if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

fn handle_escape(
    time: Res<Time>,
    input: Res<ButtonInput<Key>>,
    gui_state: Res<State<GuiState>>,
    mut next_gui_state: ResMut<NextState<GuiState>>,
    interface_cursor: Res<InterfaceCursor>,
    mut last_press: Local<Option<f32>>,
) {
    // Use logical key for escape so it can be rebound by the window manager
    if !input.just_pressed(Key::Escape) {
        return;
    }

    let now = time.elapsed_secs();
    let double_press = last_press.is_some_and(|last| now - last < 0.5);
    *last_press = Some(now);

    match gui_state.get() {
        GuiState::PauseMenu => next_gui_state.set(GuiState::None),
        GuiState::None if double_press || !interface_cursor.0 => {
            next_gui_state.set(GuiState::PauseMenu)
        }
        _ => (),
    }
}

pub fn get_node(world: &World, path: &str) -> Option<Entity> {
    let (interface_name, rest) = match path.split_once('/') {
        Some((interface_name, rest)) => (interface_name, Some(rest)),
        None => (path, None),
    };

    let interface_entity = *world.get_resource::<Interfaces>()?.get(interface_name)?;
    let root = *world.get::<Children>(interface_entity)?.first()?;

    match rest {
        Some(rest) => find_node(world, root, rest),
        None => world.get::<InterfaceNode>(root).map(|_| root),
    }
}

pub fn find_node(world: &World, parent: Entity, path: &str) -> Option<Entity> {
    for child in world.get::<Children>(parent)?.iter() {
        let name = world
            .get::<Name>(child)
            .filter(|_| world.get::<InterfaceNode>(child).is_some());

        let Some(name) = name else {
            if let Some(found) = find_node(world, child, path) {
                return Some(found);
            }
            continue;
        };

        if path == name.as_str() {
            return Some(child);
        }

        if let Some(rest) = path
            .strip_prefix(name.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            && let Some(found) = find_node(world, child, rest)
        {
            return Some(found);
        }
    }

    None
}
