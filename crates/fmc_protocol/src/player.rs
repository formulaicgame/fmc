use crate::prelude::*;
use glam::{DVec3, Quat};

/// A player's position. Used by client to report its position or for the server to dictate.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, ServerBound, Serialize, Deserialize, Debug, Clone)]
pub struct PlayerPosition {
    /// Position of the player.
    pub position: DVec3,
}

/// A player's camera rotation. Used by client to report its facing or for the server to dictate.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, ServerBound, Serialize, Deserialize, Debug, Clone)]
pub struct PlayerRotation {
    /// Where the player camera is looking.
    pub rotation: Quat,
}

/// Send a left click to the server
#[derive(ServerBound, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum LeftClick {
    Press,
    Release,
}

/// Send a right click to the server.
#[derive(ServerBound, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum RightClick {
    Press,
    Release,
}

/// Notify the server of the client's render distance
#[derive(ServerBound, Serialize, Deserialize, Debug, Clone)]
pub struct RenderDistance {
    pub chunks: u32,
}
