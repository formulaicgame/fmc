use crate::prelude::*;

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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct PluginId(pub(crate) u64);

impl PluginId {
    pub const INVALID: Self = Self(0);

    pub const fn new(name: &str) -> Self {
        Self(hash(name))
    }
}

const fn hash(name: &str) -> u64 {
    let bytes = name.as_bytes();
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x100000001b3);
        i += 1;
    }
    hash
}

pub trait PluginPacket {
    const PLUGIN: &'static str;
    const TAG: Option<&'static str> = None;

    const PLUGIN_ID: PluginId = PluginId::new(Self::PLUGIN);
    const TAG_ID: u64 = match Self::TAG {
        Some(tag) => {
            let id = hash(tag);
            assert!(id != 0, "tag hashes to the reserved value 0");
            id
        }
        None => 0,
    };

    fn to_message(&self) -> PluginData
    where
        Self: Serialize,
    {
        let mut data = Vec::new();
        data.extend_from_slice(&Self::PLUGIN_ID.0.to_le_bytes());
        data.extend_from_slice(&Self::TAG_ID.to_le_bytes());
        bincode::serialize_into(&mut data, self).unwrap();
        PluginData { data }
    }

    fn from_message<'a>(message: &'a PluginData) -> Option<Self>
    where
        Self: Deserialize<'a> + Sized,
    {
        if message.plugin()? != Self::PLUGIN_ID || message.tag()? != Self::TAG_ID {
            return None;
        }
        bincode::deserialize(message.payload()).ok()
    }
}
