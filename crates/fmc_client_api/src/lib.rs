mod transform;

pub use fmc_protocol as protocol;

use fmc_protocol::messages::PluginData;

pub trait Plugin: Send + Sync {
    fn new() -> Self
    where
        Self: Sized;

    fn update(&mut self);

    fn handle_server_data(&mut self, _data: PluginData) {}

    fn handle_ui_event(&mut self, _event: ui::Event) {}

    fn set_update_frequency(&mut self) -> Option<f32> {
        None
    }
}

#[macro_export]
macro_rules! register_plugin {
    ($plugin_type:ty) => {
        #[unsafe(export_name = "init-plugin")]
        pub extern "C" fn __init_plugin() {
            fmc_client_api::register_plugin(|| {
                Box::new(<$plugin_type as fmc_client_api::Plugin>::new())
            });
        }
    };
}

static mut PLUGIN: Option<Box<dyn Plugin>> = None;

#[doc(hidden)]
pub fn register_plugin(build_plugin: fn() -> Box<dyn Plugin>) {
    std::panic::set_hook(Box::new(|info| log(&info.to_string())));
    unsafe { PLUGIN = Some(build_plugin()) }
}

fn plugin() -> &'static mut dyn Plugin {
    #[expect(static_mut_refs)]
    unsafe {
        PLUGIN.as_deref_mut().unwrap()
    }
}

mod wit {
    wit_bindgen::generate!({
        skip: ["init-plugin"],
        path: "./src/api.wit",
        additional_type_attributes: {
            "fmc:api/input/keyboard": [#[derive(Default)]],
            "fmc:api/input/mouse": [#[derive(Default)]],
        },
        with: {
            "fmc:api/math": crate::math,
            "fmc:api/transform": crate::transform
        },
    });

    impl Keyboard {
        pub fn pressed(&self, key: Key) -> bool {
            self.pressed.contains(&key)
        }

        pub fn just_pressed(&self, key: Key) -> bool {
            self.just_pressed.contains(&key)
        }

        pub fn just_released(&self, key: Key) -> bool {
            self.just_released.contains(&key)
        }
    }

    impl fmc::api::ui::Event {
        fn target(&self) -> Option<&fmc::api::ui::Target> {
            match self {
                Self::Pressed(pointer) | Self::Released(pointer) => pointer.target.as_ref(),
                Self::Entered(target) | Self::Left(target) => Some(target),
                Self::TextChanged(input) => Some(&input.target),
            }
        }

        pub fn interface_name(&self) -> Option<&str> {
            self.target().map(|target| target.interface.as_str())
        }

        pub fn node(&self) -> Option<u64> {
            self.target().map(|target| target.node)
        }
    }

    impl Mouse {
        pub fn pressed(&self, button: MouseButton) -> bool {
            self.pressed.contains(&button)
        }

        pub fn just_pressed(&self, button: MouseButton) -> bool {
            self.just_pressed.contains(&button)
        }

        pub fn just_released(&self, button: MouseButton) -> bool {
            self.just_released.contains(&button)
        }
    }
}

pub use wit::{
    delta_time, disable_plugin, enable_plugin,
    fmc::api::{
        camera,
        input::{self, Key, Keyboard, Mouse, MouseButton},
        ui,
    },
    get_block, get_block_state, get_model_transform, get_models, get_player_position, log,
    play_sound, set_player_position,
};

pub fn send_server_data(data: PluginData) {
    wit::send_server_data(&data.data);
}

pub mod math {
    pub use glam::*;
}

pub mod prelude {
    pub use crate::math::{DQuat, IVec3, Quat, Vec2, Vec3};
    pub use crate::transform::Transform;
    pub use fmc_protocol::{
        messages::PluginData,
        plugins::{PluginId, PluginPacket},
    };
}

wit::export!(Component with_types_in wit);

struct Component;

impl wit::Guest for Component {
    fn set_update_frequency() -> Option<f32> {
        plugin().set_update_frequency()
    }

    fn update() {
        plugin().update()
    }

    fn handle_server_data(data: Vec<u8>) {
        plugin().handle_server_data(PluginData { data })
    }

    fn handle_ui_event(event: ui::Event) {
        plugin().handle_ui_event(event)
    }
}
