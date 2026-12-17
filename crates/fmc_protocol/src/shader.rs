use crate::prelude::*;

#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone)]
pub struct ShaderData {
    pub slot: u32,
    pub value: u32,
}
