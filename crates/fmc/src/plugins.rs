use std::collections::HashMap;

use fmc_protocol::{
    messages,
    plugins::{PluginId, PluginPacket},
};
use serde::de::DeserializeOwned;

use crate::{
    bevy::ecs::{
        message::Messages,
        system::{FilteredResourcesMutParamBuilder, ParamBuilder, SystemParamBuilder},
        world::{FilteredResourcesMut, FilteredResourcesMutBuilder},
    },
    networking::{NetworkMessage, NetworkSystems, Server},
    prelude::*,
};

#[derive(Message, Deref, Debug)]
pub struct PluginMessage<T> {
    pub player_entity: Entity,
    #[deref]
    pub message: T,
}

fn send_message<T>(
    resources: &mut FilteredResourcesMut<'_, '_>,
    player_entity: Entity,
    plugin_data: &messages::PluginData,
) -> bool
where
    T: PluginPacket + DeserializeOwned + Send + Sync + 'static,
{
    let Some(message) = T::from_message(plugin_data) else {
        return false;
    };
    resources
        .get_mut::<Messages<PluginMessage<T>>>()
        .unwrap()
        .write(PluginMessage {
            player_entity,
            message,
        });
    true
}

struct RegisteredMessage {
    send: fn(&mut FilteredResourcesMut<'_, '_>, Entity, &messages::PluginData) -> bool,
    plugin: &'static str,
    tag: Option<&'static str>,
    packet: &'static str,
}

#[derive(Resource, Default)]
struct PluginMessageRegistry {
    messages: HashMap<(PluginId, u64), RegisteredMessage>,
    plugin_names: HashMap<PluginId, &'static str>,
    access: Vec<fn(&mut FilteredResourcesMutBuilder)>,
}

pub trait AddPluginMessage {
    fn add_plugin_message<T>(&mut self) -> &mut Self
    where
        T: PluginPacket + DeserializeOwned + Send + Sync + 'static;
}

impl AddPluginMessage for App {
    fn add_plugin_message<T>(&mut self) -> &mut Self
    where
        T: PluginPacket + DeserializeOwned + Send + Sync + 'static,
    {
        self.add_message::<PluginMessage<T>>();
        let mut registry = self
            .world_mut()
            .get_resource_or_init::<PluginMessageRegistry>();

        let previous = registry.messages.insert(
            (T::PLUGIN_ID, T::TAG_ID),
            RegisteredMessage {
                send: send_message::<T>,
                plugin: T::PLUGIN,
                tag: T::TAG,
                packet: std::any::type_name::<T>(),
            },
        );
        assert!(
            previous.is_none(),
            "Plugin message registered twice: {}",
            std::any::type_name::<T>()
        );

        registry.plugin_names.insert(T::PLUGIN_ID, T::PLUGIN);
        registry.access.push(|builder| {
            builder.add_write::<Messages<PluginMessage<T>>>();
        });
        self
    }
}

pub struct PluginMessageRouterPlugin;
impl Plugin for PluginMessageRouterPlugin {
    fn build(&self, _app: &mut App) {}

    fn finish(&self, app: &mut App) {
        let PluginMessageRegistry {
            messages,
            plugin_names,
            access,
        } = app
            .world_mut()
            .remove_resource::<PluginMessageRegistry>()
            .unwrap_or_default();

        let router = (
            ParamBuilder::resource::<Server>(),
            ParamBuilder::of::<MessageReader<NetworkMessage<messages::PluginData>>>(),
            FilteredResourcesMutParamBuilder::new(
                move |builder: &mut FilteredResourcesMutBuilder| {
                    for add_access in &access {
                        add_access(builder);
                    }
                },
            ),
        )
            .build_state(app.world_mut())
            .build_system(
                move |net: Res<Server>,
                      mut plugin_data_events: MessageReader<
                    NetworkMessage<messages::PluginData>,
                >,
                      mut resources: FilteredResourcesMut| {
                    for plugin_data in plugin_data_events.read() {
                        let player_entity = plugin_data.player_entity;

                        let (Some(plugin), Some(tag)) = (plugin_data.plugin(), plugin_data.tag())
                        else {
                            net.send_one(
                                player_entity,
                                messages::Disconnect {
                                    message:
                                        "Sent plugin data too short to contain a plugin id and tag"
                                            .to_owned(),
                                },
                            );
                            net.disconnect(player_entity);
                            continue;
                        };

                        let Some(message) = messages.get(&(plugin, tag)) else {
                            let reason = match plugin_names.get(&plugin) {
                                Some(name) => {
                                    format!("Sent data with an unknown tag to plugin '{}'", name)
                                }
                                None => "Sent data to an unknown plugin".to_owned(),
                            };
                            net.send_one(player_entity, messages::Disconnect { message: reason });
                            net.disconnect(player_entity);
                            continue;
                        };

                        if !(message.send)(&mut resources, player_entity, &plugin_data.message) {
                            let destination = match message.tag {
                                Some(tag) => format!("{}/{}", message.plugin, tag),
                                None => message.plugin.to_owned(),
                            };
                            net.send_one(
                                player_entity,
                                messages::Disconnect {
                                    message: format!(
                                        "Sent malformed data for '{}' ({})",
                                        destination, message.packet
                                    ),
                                },
                            );
                            net.disconnect(player_entity);
                        }
                    }
                },
            );

        app.add_systems(First, router.after(NetworkSystems));
    }
}
