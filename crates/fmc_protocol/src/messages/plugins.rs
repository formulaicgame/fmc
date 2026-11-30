use crate::prelude::*;

use crate::plugins::PluginId;

/// Enable or disable a client plugin
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub enum Plugin {
    Enable(PluginId),
    Disable(PluginId),
}

/// Used to send data from and to plugins
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, ServerBound, Serialize, Deserialize, Debug, Clone)]
pub struct PluginData {
    pub data: Vec<u8>,
}

impl PluginData {
    pub fn plugin(&self) -> Option<PluginId> {
        let bytes = self.data.first_chunk::<8>()?;
        Some(PluginId(u64::from_le_bytes(*bytes)))
    }

    pub fn tag(&self) -> Option<u64> {
        let bytes: [u8; 8] = self.data.get(8..16)?.try_into().ok()?;
        Some(u64::from_le_bytes(bytes))
    }

    pub fn payload(&self) -> &[u8] {
        self.data.get(16..).unwrap_or(&[])
    }
}
