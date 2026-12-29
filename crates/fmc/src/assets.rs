use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::Cursor,
};

use crate::bevy::prelude::*;
use fmc_protocol::{MessageType, messages};

/// Manages the server's assets
pub struct AssetPlugin;
impl Plugin for AssetPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreStartup, compress_assets);
        app.configure_sets(
            PreStartup,
            (
                AssetSet::Models,
                AssetSet::Items,
                AssetSet::ParticleEffects,
                AssetSet::Blocks,
            )
                .chain(),
        );
    }
}

/// A [SystemSet] to manage the order assets are loaded in.
#[derive(SystemSet, Debug, Hash, PartialEq, Eq, Clone)]
pub enum AssetSet {
    Models,
    Items,
    Blocks,
    ParticleEffects,
}

/// A [MessageType::AssetResponse] of the client assets, compressed and ready to be sent to the
/// clients when they connect.
#[derive(Resource)]
pub struct Assets {
    pub hash: u64,
    pub asset_message: Vec<u8>,
}

// TODO: Compile item/block json into a single file that's sorted by id. Maybe other things? Would
// improve loading time by a lot, especially as the assets grow in size + the code for loading these
// is convoluted as a consequence of having to deal with navigating the files on both server
// and client end.
fn compress_assets(mut commands: Commands) {
    let mut archive = tar::Builder::new(Vec::new());
    archive.append_dir_all(".", "assets/client").unwrap();

    let archive = messages::AssetResponse {
        file: archive.into_inner().unwrap(),
    };

    let hash = hash(&archive.file);

    let mut message = vec![0; 5];

    message[0] = MessageType::AssetResponse as u8;
    bincode::serialize_into(&mut message, &archive).unwrap();
    let size = message.len() as u32 - 5;
    message[1..5].copy_from_slice(&size.to_le_bytes());

    // TODO: This needs to be max compressed, as it will probably reach hundreds of megabytes.
    // Compressing it would take several seconds each startup. Need to store uncrompressed archive
    // hash so that we know whether we need to rebuild, avoid compressing.
    let compressed_message = zstd::bulk::compress(&message, 5).unwrap();
    let mut compressed = Vec::from((compressed_message.len() as u32).to_le_bytes());
    compressed.extend(compressed_message);

    // if let Ok(saved_assets) = std::fs::read("assets/assets.tar.zstd") {
    //     if hash(&saved_assets) != hash(&possibly_changed_assets) {
    //         // Tarball doesn't match the asset directory (something added since last run)
    //         std::fs::write("assets/assets.tar.zstd", &possibly_changed_assets).unwrap();
    //     }
    // } else {
    //     // Assets haven't been saved to a tarball yet
    //     std::fs::write("assets/assets.tar.zstd", &possibly_changed_assets).unwrap();
    // }

    commands.insert_resource(Assets {
        hash,
        asset_message: compressed,
    });
}

fn hash(archive: &[u8]) -> u64 {
    let mut hash = 0u64;
    let mut reader = tar::Archive::new(Cursor::new(archive));
    for entry in reader.entries_with_seek().unwrap() {
        let entry = entry.unwrap();
        let start = entry.raw_file_position() as usize;
        let data = &archive[start..start + entry.size() as usize];

        // New hasher each time so it doesn't depend on order
        let mut hasher = DefaultHasher::new();
        entry.path_bytes().hash(&mut hasher);
        data.hash(&mut hasher);
        hash = hash.wrapping_add(hasher.finish());
    }
    hash
}
