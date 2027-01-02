use std::collections::{HashMap, HashSet};

use bevy::{
    animation::RepeatAnimation,
    audio::Volume,
    camera::primitives::Aabb,
    ecs::message::MessageCursor,
    gltf::Gltf,
    input::{
        keyboard::Key,
        mouse::{AccumulatedMouseScroll, MouseScrollPixelsPerLine},
    },
    math::{Mat3A, Vec3A},
    picking::pointer::PointerButton,
    prelude::*,
    window::{CursorOptions, PrimaryWindow},
};
use fmc_protocol::{messages, plugins::PluginId};
use smallvec::SmallVec;
use wasmtime::{
    Engine, Store, Trap,
    component::{HasSelf, Linker},
};

use crate::{
    assets::models::{Model, Models},
    audio::AUDIO_PATH,
    game_state::GameState,
    models::ModelEntities,
    networking::NetworkClient,
    player::{
        Player,
        camera::{CameraModel, MainCamera},
    },
    settings::Settings,
    ui::{
        InputFocus, InterfaceCursor,
        server::{
            Interface, InterfaceEvent, InterfaceNode, InterfaceTarget, InterfaceVisibilityEvent,
            Interfaces, find_node, get_node, spawn_template,
        },
        text_input::{TextBox, TextBoxFocus},
    },
    world::{BlockPosition, Origin, WorldMap},
};

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PluginSystems;

pub struct WasmPlugin;
impl Plugin for WasmPlugin {
    fn build(&self, app: &mut App) {
        let engine = Engine::default();
        let store = Store::new(&engine, WasmState::default());
        let mut linker = wasmtime::component::Linker::new(&engine);
        wit::Plugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |state: &mut WasmState| state)
            .unwrap();

        app.insert_resource(WasmHost {
            engine,
            store,
            linker,
            plugins: HashMap::new(),
        });

        app.add_systems(
            Update,
            (run_plugins, plugin_activation)
                .in_set(PluginSystems)
                .run_if(in_state(GameState::Playing)),
        );
    }
}

const PLUGIN_PATH: &str = "server_assets/active/plugins/";

pub(super) fn load_plugins(host: ResMut<WasmHost>, net: Res<NetworkClient>) {
    let directory = match std::fs::read_dir(Settings::data_dir().join(PLUGIN_PATH)) {
        Ok(dir) => dir,
        Err(e) => {
            net.disconnect(&format!(
                "Misconfigured assets: Failed to read from plugin directory at '{}'\n Error: {}",
                PLUGIN_PATH, e
            ));
            return;
        }
    };

    // Needed for split borrowing
    let host = host.into_inner();
    host.plugins.clear();
    host.store = Store::new(&host.engine, WasmState::default());

    for dir_entry in directory {
        let path = match dir_entry {
            Ok(d) => d.path(),
            Err(e) => {
                net.disconnect(&format!(
                    "Misconfigured assets: Failed to read the file path of a plugin\n\
                    Error: {}",
                    e
                ));
                return;
            }
        };

        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let id = PluginId::new(&name);

        let component = wasmtime::component::Component::from_file(&host.engine, path).unwrap();
        let plugin = wit::Plugin::instantiate(&mut host.store, &component, &host.linker).unwrap();

        let state = host.store.data_mut();
        state.current_plugin = id;
        state.inputs.insert(id, Input::default());

        // TODO: Assuming no error
        plugin.call_init_plugin(&mut host.store).unwrap();

        let update_frequency = plugin
            .call_set_update_frequency(&mut host.store)
            // TODO: Assuming no error
            .unwrap()
            .map(|freq| Timer::from_seconds(freq, TimerMode::Repeating));

        host.plugins.insert(
            id,
            Instance {
                name,
                enabled: false,
                plugin,
                update_frequency,
            },
        );
    }
}

// TODO: Even though dependencies are -O3 optimized in debug, running the player physics still
// jump from ~300 micros to ~30 when going from debug to release. What causes this?
fn run_plugins(
    world: &mut World,
    mut data_cursor: Local<MessageCursor<messages::PluginData>>,
    mut interface_cursor: Local<MessageCursor<InterfaceEvent>>,
) {
    let mut host = world.remove_resource::<WasmHost>().unwrap();
    let data_events = world
        .remove_resource::<Messages<messages::PluginData>>()
        .unwrap();
    let interface_events = world.remove_resource::<Messages<InterfaceEvent>>().unwrap();

    let gui_open = *world.resource::<InputFocus>() == InputFocus::Gui;
    let keyboard = Keyboard::read(world);
    let mouse = Mouse::read(world);

    let state = host.store.data_mut();
    state._world = Some(world as *mut World);

    let keyboard_captured = host
        .plugins
        .iter()
        .any(|(id, plugin)| plugin.enabled && state.capturing.contains(id));

    for (id, _) in host.plugins.iter().filter(|(_, plugin)| plugin.enabled) {
        let has_keyboard = !gui_open && (!keyboard_captured || state.capturing.contains(id));
        let input = state.inputs.get_mut(id).unwrap();
        input.keyboard.update(has_keyboard.then_some(&keyboard));
        input.mouse.update(&mouse, gui_open);
    }

    for plugin_data in data_cursor.read(&data_events) {
        let Some((id, plugin)) = plugin_data
            .plugin()
            .and_then(|id| host.plugins.get_key_value(&id))
            .filter(|(_, plugin)| plugin.enabled)
        else {
            error!(
                "Received data for plugin with id '{:?}', but there is no enabled plugin with that id",
                plugin_data.plugin()
            );
            continue;
        };

        host.store.data_mut().current_plugin = *id;
        let result = plugin
            .plugin
            .call_handle_server_data(&mut host.store, &plugin_data.data);
        plugin.check(result);
    }

    for interface_event in interface_cursor.read(&interface_events) {
        host.send_ui_event(
            interface_event.interface_name(),
            &wit_event(interface_event),
        );
    }

    let time = world.get_resource::<Time>().unwrap();
    for (id, plugin) in host.plugins.iter_mut().filter(|(_, plugin)| plugin.enabled) {
        host.store.data_mut().current_plugin = *id;

        if let Some(timer) = &mut plugin.update_frequency {
            host.store.data_mut().delta_time =
                timer.duration().as_secs_f32().min(time.delta_secs());

            timer.tick(time.delta());

            for _ in 0..timer.times_finished_this_tick().max(1) as usize {
                let result = plugin.plugin.call_update(&mut host.store);
                plugin.check(result);

                // On any subsequent run we clear all just_pressed/just_released so they don't
                // get handled twice.
                let input = host.store.data_mut().inputs.get_mut(id).unwrap();
                input.keyboard.clear_just();
                input.mouse.clear_just();
            }
        } else {
            host.store.data_mut().delta_time = time.delta_secs();
            let result = plugin.plugin.call_update(&mut host.store);
            plugin.check(result);
        }
    }

    for (name, enabled) in std::mem::take(&mut host.store.data_mut().plugin_activations) {
        if let Some(plugin) = host.plugins.get_mut(&PluginId::new(&name)) {
            plugin.enabled = enabled;
        }
    }

    world.insert_resource(data_events);
    world.insert_resource(interface_events);
    world.insert_resource(host);
}

impl From<&InterfaceTarget> for wit::fmc::api::ui::Target {
    fn from(target: &InterfaceTarget) -> Self {
        Self {
            interface: target.interface.clone(),
            node: target.node.to_bits(),
        }
    }
}

fn wit_event(event: &InterfaceEvent) -> wit::Event {
    use wit::fmc::api::ui::{Pointer, TextInput};

    fn button(button: &PointerButton) -> wit::MouseButton {
        match button {
            PointerButton::Primary => wit::MouseButton::Left,
            PointerButton::Secondary => wit::MouseButton::Right,
            PointerButton::Middle => wit::MouseButton::Middle,
        }
    }

    match event {
        InterfaceEvent::Pressed { target, button: b } => wit::Event::Pressed(Pointer {
            target: target.as_ref().map(Into::into),
            button: button(b),
        }),
        InterfaceEvent::Released { target, button: b } => wit::Event::Released(Pointer {
            target: target.as_ref().map(Into::into),
            button: button(b),
        }),
        InterfaceEvent::Entered(target) => wit::Event::Entered(target.into()),
        InterfaceEvent::Left(target) => wit::Event::Left(target.into()),
        InterfaceEvent::TextChanged { target, text } => wit::Event::TextChanged(TextInput {
            target: target.into(),
            text: text.clone(),
        }),
    }
}

fn plugin_activation(
    mut wasm_host: ResMut<WasmHost>,
    mut plugin_events: MessageReader<messages::Plugin>,
) {
    for event in plugin_events.read() {
        let (id, enabled) = match event {
            messages::Plugin::Enable(id) => (id, true),
            messages::Plugin::Disable(id) => (id, false),
        };

        if let Some(plugin) = wasm_host.plugins.get_mut(id) {
            plugin.enabled = enabled;
        }
    }
}

mod wit {
    wasmtime::component::bindgen!({
        path: "crates/fmc_client_api/src/api.wit",
    });
    // TODO: I'd like to just use bevy's types, but it complains about traits that are not derived,
    // maybe the foreign type constraint?
    use self::fmc::api::math::*;

    impl From<self::fmc::api::ui::Val> for bevy::ui::Val {
        fn from(value: self::fmc::api::ui::Val) -> Self {
            match value {
                self::fmc::api::ui::Val::Auto => Self::Auto,
                self::fmc::api::ui::Val::Px(px) => Self::Px(px),
                self::fmc::api::ui::Val::Percent(percent) => Self::Percent(percent),
            }
        }
    }

    impl From<bevy::math::Vec2> for Vec2 {
        fn from(value: bevy::math::Vec2) -> Self {
            Vec2 {
                x: value.x,
                y: value.y,
            }
        }
    }

    impl From<bevy::math::IVec3> for IVec3 {
        fn from(value: bevy::math::IVec3) -> Self {
            IVec3 {
                x: value.x,
                y: value.y,
                z: value.z,
            }
        }
    }

    impl From<IVec3> for bevy::math::IVec3 {
        fn from(value: IVec3) -> Self {
            bevy::math::IVec3 {
                x: value.x,
                y: value.y,
                z: value.z,
            }
        }
    }

    impl From<bevy::math::Vec3> for Vec3 {
        fn from(value: bevy::math::Vec3) -> Self {
            Vec3 {
                x: value.x,
                y: value.y,
                z: value.z,
            }
        }
    }

    impl From<bevy::math::Vec3A> for Vec3 {
        fn from(value: bevy::math::Vec3A) -> Self {
            Vec3 {
                x: value.x,
                y: value.y,
                z: value.z,
            }
        }
    }

    impl From<Vec3> for bevy::math::Vec3 {
        fn from(value: Vec3) -> Self {
            bevy::math::Vec3 {
                x: value.x,
                y: value.y,
                z: value.z,
            }
        }
    }

    impl From<bevy::math::Quat> for DQuat {
        fn from(value: bevy::math::Quat) -> Self {
            DQuat {
                x: value.x as f64,
                y: value.y as f64,
                z: value.z as f64,
                w: value.w as f64,
            }
        }
    }

    impl From<DQuat> for bevy::math::Quat {
        fn from(value: DQuat) -> Self {
            bevy::math::Quat::from_xyzw(
                value.x as f32,
                value.y as f32,
                value.z as f32,
                value.w as f32,
            )
        }
    }
}

struct Instance {
    name: String,
    enabled: bool,
    plugin: wit::Plugin,
    update_frequency: Option<Timer>,
}

impl Instance {
    fn check(&self, result: wasmtime::Result<()>) {
        if let Err(error) = result
            && error.downcast_ref::<Trap>() != Some(&Trap::CannotEnterComponent)
        {
            error!("Plugin '{}' crashed: {}", self.name, error.root_cause());
        }
    }
}

#[derive(Resource)]
pub(super) struct WasmHost {
    engine: Engine,
    store: Store<WasmState>,
    linker: Linker<WasmState>,
    plugins: HashMap<PluginId, Instance>,
}

impl WasmHost {
    fn send_ui_event(&mut self, interface_name: Option<&str>, event: &wit::Event) {
        for (id, plugin) in self.plugins.iter().filter(|(_, plugin)| plugin.enabled) {
            let subscribed = self
                .store
                .data()
                .subscriptions
                .get(id)
                .is_some_and(|interfaces| match interface_name {
                    Some(interface_name) => interfaces.contains(interface_name),
                    None => !interfaces.is_empty(),
                });
            if !subscribed {
                continue;
            }

            self.store.data_mut().current_plugin = *id;
            let result = plugin.plugin.call_handle_ui_event(&mut self.store, event);
            plugin.check(result);
        }
    }
}

type Keys = SmallVec<[wit::Key; 8]>;
type MouseButtons = SmallVec<[wit::MouseButton; 4]>;

#[derive(Default)]
struct Input {
    keyboard: Keyboard,
    mouse: Mouse,
}

#[derive(Clone, Default)]
struct Keyboard {
    pressed: Keys,
    just_pressed: Keys,
    just_released: Keys,
}

impl Keyboard {
    fn read(world: &World) -> Self {
        fn physical(key_code: &KeyCode) -> Option<wit::Key> {
            let key = match key_code {
                KeyCode::KeyA => wit::Key::A,
                KeyCode::KeyB => wit::Key::B,
                KeyCode::KeyC => wit::Key::C,
                KeyCode::KeyD => wit::Key::D,
                KeyCode::KeyE => wit::Key::E,
                KeyCode::KeyF => wit::Key::F,
                KeyCode::KeyG => wit::Key::G,
                KeyCode::KeyH => wit::Key::H,
                KeyCode::KeyI => wit::Key::I,
                KeyCode::KeyJ => wit::Key::J,
                KeyCode::KeyK => wit::Key::K,
                KeyCode::KeyL => wit::Key::L,
                KeyCode::KeyM => wit::Key::M,
                KeyCode::KeyN => wit::Key::N,
                KeyCode::KeyO => wit::Key::O,
                KeyCode::KeyP => wit::Key::P,
                KeyCode::KeyQ => wit::Key::Q,
                KeyCode::KeyR => wit::Key::R,
                KeyCode::KeyS => wit::Key::S,
                KeyCode::KeyT => wit::Key::T,
                KeyCode::KeyU => wit::Key::U,
                KeyCode::KeyV => wit::Key::V,
                KeyCode::KeyW => wit::Key::W,
                KeyCode::KeyX => wit::Key::X,
                KeyCode::KeyY => wit::Key::Y,
                KeyCode::KeyZ => wit::Key::Z,
                KeyCode::Digit0 => wit::Key::Digit0,
                KeyCode::Digit1 => wit::Key::Digit1,
                KeyCode::Digit2 => wit::Key::Digit2,
                KeyCode::Digit3 => wit::Key::Digit3,
                KeyCode::Digit4 => wit::Key::Digit4,
                KeyCode::Digit5 => wit::Key::Digit5,
                KeyCode::Digit6 => wit::Key::Digit6,
                KeyCode::Digit7 => wit::Key::Digit7,
                KeyCode::Digit8 => wit::Key::Digit8,
                KeyCode::Digit9 => wit::Key::Digit9,
                KeyCode::Space => wit::Key::Space,
                KeyCode::Enter => wit::Key::Enter,
                KeyCode::Tab => wit::Key::Tab,
                KeyCode::Backspace => wit::Key::Backspace,
                KeyCode::Delete => wit::Key::Delete,
                KeyCode::Slash => wit::Key::Slash,
                KeyCode::ArrowUp => wit::Key::ArrowUp,
                KeyCode::ArrowDown => wit::Key::ArrowDown,
                KeyCode::ArrowLeft => wit::Key::ArrowLeft,
                KeyCode::ArrowRight => wit::Key::ArrowRight,
                KeyCode::F1 => wit::Key::F1,
                KeyCode::F2 => wit::Key::F2,
                KeyCode::F3 => wit::Key::F3,
                KeyCode::F4 => wit::Key::F4,
                KeyCode::F5 => wit::Key::F5,
                KeyCode::F6 => wit::Key::F6,
                KeyCode::F7 => wit::Key::F7,
                KeyCode::F8 => wit::Key::F8,
                KeyCode::F9 => wit::Key::F9,
                KeyCode::F10 => wit::Key::F10,
                KeyCode::F11 => wit::Key::F11,
                KeyCode::F12 => wit::Key::F12,
                _ => return None,
            };

            Some(key)
        }

        fn logical(key: &Key) -> Option<wit::Key> {
            match key {
                Key::Escape => Some(wit::Key::Escape),
                Key::Shift => Some(wit::Key::Shift),
                Key::Control => Some(wit::Key::Control),
                Key::Alt => Some(wit::Key::Alt),
                Key::Super => Some(wit::Key::Super),
                _ => None,
            }
        }

        let physical_keys = world.resource::<ButtonInput<KeyCode>>();
        let logical_keys = world.resource::<ButtonInput<Key>>();
        Self {
            pressed: physical_keys
                .get_pressed()
                .filter_map(physical)
                .chain(logical_keys.get_pressed().filter_map(logical))
                .collect(),
            just_pressed: physical_keys
                .get_just_pressed()
                .filter_map(physical)
                .chain(logical_keys.get_just_pressed().filter_map(logical))
                .collect(),
            just_released: physical_keys
                .get_just_released()
                .filter_map(physical)
                .chain(logical_keys.get_just_released().filter_map(logical))
                .collect(),
        }
    }

    fn update(&mut self, input: Option<&Self>) {
        match input {
            Some(input) => *self = input.clone(),
            None => {
                self.just_pressed.clear();
                self.just_released = std::mem::take(&mut self.pressed);
            }
        }
    }

    fn clear_just(&mut self) {
        self.just_pressed.clear();
        self.just_released.clear();
    }
}

#[derive(Clone, Default)]
struct Mouse {
    pressed: MouseButtons,
    just_pressed: MouseButtons,
    just_released: MouseButtons,
    position: Option<Vec2>,
    scroll: Vec2,
}

impl Mouse {
    fn read(world: &mut World) -> Self {
        fn to_button(button: &MouseButton) -> Option<wit::MouseButton> {
            match button {
                MouseButton::Left => Some(wit::MouseButton::Left),
                MouseButton::Right => Some(wit::MouseButton::Right),
                MouseButton::Middle => Some(wit::MouseButton::Middle),
                _ => None,
            }
        }

        let ui_scale = world.resource::<UiScale>().0;
        let position = world
            .query_filtered::<(&Window, &CursorOptions), With<PrimaryWindow>>()
            .single(world)
            .ok()
            .filter(|(_, cursor)| cursor.visible)
            .and_then(|(window, _)| window.cursor_position())
            .map(|position| position / ui_scale);

        let scroll = world
            .resource::<AccumulatedMouseScroll>()
            .to_lines(world.resource::<MouseScrollPixelsPerLine>())
            .delta;

        let input = world.resource::<ButtonInput<MouseButton>>();
        Self {
            pressed: input.get_pressed().filter_map(to_button).collect(),
            just_pressed: input.get_just_pressed().filter_map(to_button).collect(),
            just_released: input.get_just_released().filter_map(to_button).collect(),
            position,
            scroll,
        }
    }

    fn update(&mut self, input: &Self, blocked: bool) {
        if blocked {
            self.just_pressed.clear();
            self.just_released = std::mem::take(&mut self.pressed);
            self.position = input.position;
            self.scroll = Vec2::ZERO;
        } else {
            *self = input.clone();
        }
    }

    fn clear_just(&mut self) {
        self.just_pressed.clear();
        self.just_released.clear();
        self.scroll = Vec2::ZERO;
    }
}

struct WasmState {
    delta_time: f32,
    inputs: HashMap<PluginId, Input>,
    capturing: HashSet<PluginId>,
    current_plugin: PluginId,
    subscriptions: HashMap<PluginId, HashSet<String>>,
    plugin_activations: Vec<(String, bool)>,
    _world: Option<*mut World>,
}

impl Default for WasmState {
    fn default() -> Self {
        Self {
            delta_time: 0.0,
            inputs: HashMap::new(),
            capturing: HashSet::new(),
            current_plugin: PluginId::INVALID,
            subscriptions: HashMap::new(),
            plugin_activations: Vec::new(),
            _world: None,
        }
    }
}

impl WasmState {
    // Lifetimes let you borrow world while you borrow keyboard events
    fn world<'a, 'b>(&'a mut self) -> &'b mut World {
        unsafe { self._world.unwrap().as_mut().unwrap() }
    }
}

unsafe impl Send for WasmState {}
unsafe impl Sync for WasmState {}
impl wit::fmc::api::math::Host for WasmState {}
impl wit::fmc::api::transform::Host for WasmState {}

impl wit::fmc::api::input::Host for WasmState {
    fn get_keyboard(&mut self) -> wit::Keyboard {
        let keyboard = &self.inputs[&self.current_plugin].keyboard;
        wit::Keyboard {
            pressed: keyboard.pressed.to_vec(),
            just_pressed: keyboard.just_pressed.to_vec(),
            just_released: keyboard.just_released.to_vec(),
        }
    }

    fn capture_keyboard(&mut self, capture: bool) {
        if capture {
            self.capturing.insert(self.current_plugin);
        } else {
            self.capturing.remove(&self.current_plugin);
        }
    }

    fn get_mouse(&mut self) -> wit::Mouse {
        let mouse = &self.inputs[&self.current_plugin].mouse;
        wit::Mouse {
            pressed: mouse.pressed.to_vec(),
            just_pressed: mouse.just_pressed.to_vec(),
            just_released: mouse.just_released.to_vec(),
            position: mouse.position.map(Into::into),
            scroll: mouse.scroll.into(),
        }
    }
}

impl wit::fmc::api::camera::Host for WasmState {
    fn get_transform(&mut self) -> wit::Transform {
        let def = Transform::default();
        let transform = self
            .world()
            .query_filtered::<&Transform, With<MainCamera>>()
            .single(self.world());

        let transform = if let Ok(t) = transform {
            t
        } else {
            warn!("default");
            &def
        };
        wit::Transform {
            translation: transform.translation.into(),
            rotation: transform.rotation.into(),
            scale: transform.scale.into(),
        }
    }

    fn set_transform(&mut self, new_transform: wit::Transform) {
        let Ok(mut transform) = self
            .world()
            .query_filtered::<&mut Transform, With<MainCamera>>()
            .single_mut(self.world())
        else {
            return;
        };

        transform.translation = new_transform.translation.into();
        transform.rotation = new_transform.rotation.into();
        transform.scale = new_transform.scale.into();
    }

    fn set_model(&mut self, asset: Option<u32>) {
        let Some(entity) = self.camera_model() else {
            return;
        };

        let world = self.world();
        let Some(asset) = asset else {
            world
                .entity_mut(entity)
                .insert((WorldAssetRoot::default(), Visibility::Hidden));
            world.get_mut::<AnimationPlayer>(entity).unwrap().stop_all();
            return;
        };

        let Some((scene, animation_graph)) = world
            .resource::<Models>()
            .get_config(&asset)
            .and_then(|config| {
                let gltf = world.resource::<Assets<Gltf>>().get(&config.gltf_handle)?;
                Some((gltf.scenes.first()?.clone(), config.animation_graph.clone()))
            })
        else {
            return;
        };

        let mut camera_model = world.entity_mut(entity);
        camera_model.insert((
            Model::Asset(asset),
            WorldAssetRoot(scene),
            Visibility::Hidden,
        ));
        if let Some(animation_graph) = animation_graph {
            camera_model.insert(AnimationGraphHandle(animation_graph));
        }
        camera_model
            .get_mut::<AnimationPlayer>()
            .unwrap()
            .stop_all();
    }

    fn set_model_transform(&mut self, new_transform: wit::Transform) {
        let Some(entity) = self.camera_model() else {
            return;
        };

        let Some(mut transform) = self.world().get_mut::<Transform>(entity) else {
            return;
        };

        transform.translation = new_transform.translation.into();
        transform.rotation = new_transform.rotation.into();
        transform.scale = new_transform.scale.into();
    }

    fn play_model_animation(&mut self, name: String, speed: f32, repeat: bool) {
        let Some((entity, index)) = self.camera_animation(&name) else {
            return;
        };

        let world = self.world();
        let duration = clip_duration(world, entity, index);

        let mut animation_player = world.get_mut::<AnimationPlayer>(entity).unwrap();
        let animation = animation_player.start(index);
        animation.set_speed(speed).set_repeat(if repeat {
            RepeatAnimation::Forever
        } else {
            RepeatAnimation::Never
        });

        if speed < 0.0
            && let Some(duration) = duration
        {
            animation.seek_to(duration);
        }
    }

    fn set_model_animation_speed(&mut self, name: String, speed: f32) {
        let Some((entity, index)) = self.camera_animation(&name) else {
            return;
        };

        if let Some(animation) = self
            .world()
            .get_mut::<AnimationPlayer>(entity)
            .unwrap()
            .into_inner()
            .animation_mut(index)
        {
            animation.set_speed(speed);
        }
    }

    fn model_animation_progress(&mut self, name: String) -> f32 {
        let Some((entity, index)) = self.camera_animation(&name) else {
            return 1.0;
        };

        let world = self.world();
        let Some(animation) = world
            .get::<AnimationPlayer>(entity)
            .and_then(|animation_player| animation_player.animation(index))
        else {
            return 1.0;
        };

        if animation.is_finished() {
            return 1.0;
        }

        let Some(duration) = clip_duration(world, entity, index).filter(|duration| *duration > 0.0)
        else {
            return 1.0;
        };

        let progress = (animation.seek_time() / duration).clamp(0.0, 1.0);
        if animation.speed() < 0.0 {
            1.0 - progress
        } else {
            progress
        }
    }
}

fn clip_duration(world: &World, entity: Entity, index: AnimationNodeIndex) -> Option<f32> {
    let graph_handle = world.get::<AnimationGraphHandle>(entity)?;
    let graph = world
        .resource::<Assets<AnimationGraph>>()
        .get(&graph_handle.0)?;
    let AnimationNodeType::Clip(clip_handle) = &graph.get(index)?.node_type else {
        return None;
    };
    let clip = world.resource::<Assets<AnimationClip>>().get(clip_handle)?;
    Some(clip.duration())
}

impl WasmState {
    fn camera_model(&mut self) -> Option<Entity> {
        let world = self.world();
        world
            .query_filtered::<Entity, With<CameraModel>>()
            .single(world)
            .ok()
    }

    fn camera_animation(&mut self, name: &str) -> Option<(Entity, AnimationNodeIndex)> {
        let entity = self.camera_model()?;
        let world = self.world();
        let Model::Asset(asset) = world.get::<Model>(entity)? else {
            return None;
        };
        let index = world
            .resource::<Models>()
            .get_config(asset)?
            .named_animations
            .get(name)
            .copied()?;
        Some((entity, index))
    }

    fn node(&mut self, node: u64) -> Option<Entity> {
        let entity = Entity::try_from_bits(node)?;
        self.world().get::<InterfaceNode>(entity).map(|_| entity)
    }

    fn set_interface_visibility(&mut self, interface: &str, visible: bool) {
        let world = self.world();
        let Some(interface_entity) = world
            .get_resource::<Interfaces>()
            .and_then(|interfaces| interfaces.get(interface).copied())
        else {
            warn!(
                "Plugin tried to change the visibility of a non-existent interface: '{interface}'"
            );
            return;
        };

        world.write_message(InterfaceVisibilityEvent {
            interface_entity,
            visible,
        });
    }
}

impl wit::fmc::api::ui::Host for WasmState {
    fn get(&mut self, path: String) -> Option<u64> {
        get_node(self.world(), &path).map(|entity| entity.to_bits())
    }

    fn find(&mut self, parent: u64, path: String) -> Option<u64> {
        let parent = self.node(parent)?;
        find_node(self.world(), parent, &path).map(|entity| entity.to_bits())
    }

    fn spawn(&mut self, parent: u64, template: String) -> Option<u64> {
        let parent = self.node(parent)?;
        let world = self.world();

        let interface = world.get::<InterfaceNode>(parent)?.interface;
        let config = world
            .get::<Interface>(interface)?
            .template(&template)?
            .clone();

        let asset_server = world.resource::<AssetServer>().clone();
        let entity = {
            let mut commands = world.commands();
            let mut entity_commands = commands.spawn(ChildOf(parent));
            spawn_template(
                &mut entity_commands,
                interface,
                &template,
                &config,
                &asset_server,
            );
            entity_commands.id()
        };
        world.flush();

        Some(entity.to_bits())
    }

    fn despawn(&mut self, node: u64) {
        let Some(entity) = self.node(node) else {
            return;
        };
        self.world().despawn(entity);
    }

    fn set_visible(&mut self, node: u64, visible: bool) {
        let Some(entity) = self.node(node) else {
            return;
        };

        self.world().entity_mut(entity).insert(if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }

    fn set_text(&mut self, node: u64, text: String) {
        let Some(entity) = self.node(node) else {
            return;
        };

        let world = self.world();
        if let Some(mut text_box) = world.get_mut::<TextBox>(entity) {
            text_box.text = text;
            return;
        }

        let Some(text_entity) = world.get::<Children>(entity).and_then(|children| {
            children
                .iter()
                .find(|child| world.get::<Text>(*child).is_some())
        }) else {
            return;
        };

        world.get_mut::<Text>(text_entity).unwrap().0 = text;
    }

    fn set_image(&mut self, node: u64, path: Option<String>) {
        let Some(entity) = self.node(node) else {
            return;
        };

        let world = self.world();
        let Some(path) = path else {
            world.entity_mut(entity).remove::<ImageNode>();
            return;
        };

        let image: Handle<Image> = world
            .resource::<AssetServer>()
            .load(format!("server_assets/active/textures/{path}"));

        if let Some(mut image_node) = world.get_mut::<ImageNode>(entity) {
            image_node.image = image;
        } else {
            world.entity_mut(entity).insert(ImageNode::new(image));
        }
    }

    fn set_color(&mut self, node: u64, color: wit::fmc::api::ui::Color) {
        let Some(entity) = self.node(node) else {
            return;
        };

        let color = match color {
            wit::fmc::api::ui::Color::Srgba((r, g, b, a)) => Color::srgba(r, g, b, a),
            wit::fmc::api::ui::Color::LinearRgba((r, g, b, a)) => Color::linear_rgba(r, g, b, a),
        };

        self.world()
            .entity_mut(entity)
            .insert(BackgroundColor(color));
    }

    fn set_transform(&mut self, node: u64, transform: wit::fmc::api::ui::NodeTransform) {
        let Some(entity) = self.node(node) else {
            return;
        };

        self.world().entity_mut(entity).insert(UiTransform {
            translation: Val2::px(transform.translation.x, transform.translation.y),
            scale: Vec2::new(transform.scale.x, transform.scale.y),
            rotation: Rot2::radians(transform.rotation),
        });
    }

    fn set_width(&mut self, node: u64, width: wit::fmc::api::ui::Val) {
        let Some(entity) = self.node(node) else {
            return;
        };

        if let Some(mut node) = self.world().get_mut::<Node>(entity) {
            node.width = width.into();
        }
    }

    fn set_height(&mut self, node: u64, height: wit::fmc::api::ui::Val) {
        let Some(entity) = self.node(node) else {
            return;
        };

        if let Some(mut node) = self.world().get_mut::<Node>(entity) {
            node.height = height.into();
        }
    }

    fn open(&mut self, interface_name: String) {
        self.set_interface_visibility(&interface_name, true);
    }

    fn close(&mut self, interface_name: String) {
        self.set_interface_visibility(&interface_name, false);
    }

    fn subscribe(&mut self, interface_name: String) {
        self.subscriptions
            .entry(self.current_plugin)
            .or_default()
            .insert(interface_name);
    }

    fn focus_textbox(&mut self, node: u64) {
        let Some(entity) = self.node(node) else {
            return;
        };

        if self.world().get::<TextBox>(entity).is_none() {
            return;
        }

        wit::fmc::api::ui::Host::unfocus_textbox(self);
        self.world().entity_mut(entity).insert(TextBoxFocus);
    }

    fn set_cursor_visible(&mut self, visible: bool) {
        self.world().resource_mut::<InterfaceCursor>().0 = visible;
    }

    fn unfocus_textbox(&mut self) {
        let world = self.world();
        let focused: Vec<Entity> = world
            .query_filtered::<Entity, (With<TextBoxFocus>, With<InterfaceNode>)>()
            .iter(world)
            .collect();
        for focused_entity in focused {
            world.entity_mut(focused_entity).remove::<TextBoxFocus>();
        }
    }
}

impl wit::PluginImports for WasmState {
    fn log(&mut self, message: String) {
        info!(message);
    }

    fn send_server_data(&mut self, data: Vec<u8>) {
        self.world()
            .resource::<NetworkClient>()
            .send_message(messages::PluginData { data });
    }

    fn enable_plugin(&mut self, name: String) {
        self.plugin_activations.push((name, true));
    }

    fn disable_plugin(&mut self, name: String) {
        self.plugin_activations.push((name, false));
    }

    fn delta_time(&mut self) -> f32 {
        self.delta_time
    }

    fn get_player_position(&mut self) -> wit::Vec3 {
        let world = self.world();
        let Ok(transform) = world
            .query_filtered::<&Transform, With<Player>>()
            .single(world)
        else {
            return Vec3::NAN.into();
        };

        transform.translation.into()
    }

    fn set_player_position(&mut self, position: wit::Vec3) {
        let world = self.world();
        let Ok(mut transform) = world
            .query_filtered::<&mut Transform, With<Player>>()
            .single_mut(world)
        else {
            return;
        };

        transform.translation = position.into();
    }

    fn play_sound(&mut self, sound: String, position: Option<wit::Vec3>, volume: f32, speed: f32) {
        let world = self.world();
        let source = world
            .resource::<AssetServer>()
            .load::<AudioSource>(AUDIO_PATH.to_owned() + &sound);

        world.spawn((
            Transform::from_translation(position.map(Vec3::from).unwrap_or_default()),
            AudioPlayer(source),
            PlaybackSettings::DESPAWN
                .with_spatial(position.is_some())
                .with_speed(speed)
                .with_volume(Volume::Linear(volume.clamp(0.0, 1.0))),
        ));
    }

    fn get_block(&mut self, block_position: wit::IVec3) -> Option<wit::BlockId> {
        let world = self.world();
        let origin = world.get_resource::<Origin>().unwrap();
        let world_map = world.get_resource::<WorldMap>().unwrap();
        let block_position = BlockPosition(IVec3::from(block_position) + origin.as_ivec3());
        world_map.get_block(&block_position)
    }

    fn get_block_state(&mut self, block_position: wit::IVec3) -> Option<wit::BlockState> {
        let world = self.world();
        let origin = world.get_resource::<Origin>().unwrap();
        let world_map = world.get_resource::<WorldMap>().unwrap();
        let block_position = BlockPosition(IVec3::from(block_position) + origin.as_ivec3());
        world_map.get_block_state(&block_position).map(|b| b.0)
    }

    fn get_models(&mut self, min: wit::Vec3, max: wit::Vec3) -> Vec<u32> {
        let world = self.world();
        let mut model_query = world.query::<(Entity, &GlobalTransform, &Model)>();
        let configs = world.get_resource::<Models>().unwrap();
        let model_entites = world.get_resource::<ModelEntities>().unwrap();

        let min = Vec3A::new(min.x, min.y, min.z);
        let max = Vec3A::new(max.x, max.y, max.z);

        let mut models = Vec::new();
        for (entity, transform, model) in model_query.iter(&world) {
            let aabb = match model {
                Model::Asset(asset_id) => {
                    let model_config = configs.get_config(asset_id).unwrap();
                    &model_config.aabb
                }
                Model::Custom { aabb } => aabb,
            };

            let transformed_aabb = transform_aabb(transform, aabb);

            if min.cmple(transformed_aabb.max()).all() && max.cmpge(transformed_aabb.min()).all() {
                let Some(model_id) = model_entites.get_model_id(&entity) else {
                    // Models may be spawned by a plugin or the client itself, in which case they
                    // won't be accounted for in the ModelEntities
                    continue;
                };
                models.push(model_id);
            }
        }

        models
    }

    fn get_model_transform(&mut self, model_id: u32) -> wit::Transform {
        let world = self.world();
        let mut model_query = world.query_filtered::<&GlobalTransform, With<Model>>();
        let model_entities = world.get_resource::<ModelEntities>().unwrap();

        // TODO: Not safe to unwrap
        let entity = model_entities.get_entity(&model_id).unwrap();
        let transform = model_query.get(world, entity).unwrap();

        return wit::Transform {
            translation: transform.translation().into(),
            rotation: transform.rotation().into(),
            scale: transform.scale().into(),
        };
    }
}

fn transform_aabb(transform: &GlobalTransform, aabb: &Aabb) -> Aabb {
    // If you rotate a square normally, its aabb will grow larger at 45 degrees because the
    // diagonal of the square is longer and pointing in the axis direction. We don't want
    // our aabbs to grow larger, we want a constant volume because they are easier to deal with
    // in physics. Lets us use uniform aabbs without worrying about contortions.
    //
    // let abs_rot_mat = DMat3::from_cols(
    //     rot_mat.x_axis.abs(),
    //     rot_mat.y_axis.abs(),
    //     rot_mat.z_axis.abs(),
    // );
    //
    // This is how you do it normally, each column will have a euclidean distance of 1. At a 45
    // degree angle around the y axis, this will give an x_axis of
    // [sqrt(2)/2=0.707, 0.0, 0.707], i.e. take 70% of the x extent and 70% of the z
    // extent. We want it to only take 50%. This is done by normalizing it so its total
    // sum is 1.
    let rot_mat = Mat3A::from_quat(transform.rotation());
    let abs_rot_mat = Mat3A::from_cols(
        rot_mat.x_axis.abs() / rot_mat.x_axis.abs().element_sum(),
        rot_mat.y_axis.abs() / rot_mat.y_axis.abs().element_sum(),
        rot_mat.z_axis.abs() / rot_mat.z_axis.abs().element_sum(),
    );

    Aabb {
        center: rot_mat * aabb.center * Vec3A::from(transform.scale())
            + transform.translation_vec3a(),
        half_extents: abs_rot_mat * aabb.half_extents * Vec3A::from(transform.scale()),
    }
}
