use glam::DVec3;

use crate::prelude::*;

/// Play sounds on client
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone, Default)]
pub struct Sound {
    /// Position the sound should be emitted from. If "None", the sound will be heard uniformly from
    /// all directions.
    pub position: Option<DVec3>,
    /// The volume the sound will be played at, [0..1]
    pub volume: f32,
    /// Playback speed
    pub speed: f32,
    // TODO: Make this an integer id to save bandwidth.
    //
    /// Path to sound that should be played.
    pub sound: String,
}

/// For responsiveness the client is able to play the sound of walking on/in blocks, this allows the server
/// to decide if it should be enabled or not.
#[cfg_attr(feature = "bevy", derive(Message))]
#[derive(ClientBound, Serialize, Deserialize, Debug, Clone, Default)]
pub struct EnableClientAudio(pub bool);
