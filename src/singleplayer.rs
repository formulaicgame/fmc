use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
};

use bevy::prelude::*;
use fmc_protocol::messages;

use crate::{game_state::GameState, settings::Settings};

pub struct SinglePlayerPlugin;
impl Plugin for SinglePlayerPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(LocalServer::default())
            .add_systems(Update, kill_server.run_if(in_state(GameState::Launcher)))
            .add_systems(OnEnter(GameState::Launcher), stop_server);
    }
}

#[derive(Resource, Default)]
pub struct LocalServer {
    process: Option<Child>,
    kill_timer: Option<Timer>,
}

impl LocalServer {
    pub fn path() -> PathBuf {
        Settings::data_dir()
            .join("fmc_server/server")
            .with_extension(std::env::consts::EXE_EXTENSION)
    }

    #[track_caller]
    pub fn start(&mut self, world_path: &Path) -> std::io::Result<()> {
        if self.process.is_some() {
            panic!("Attempted to launch a second singleplayer server.");
        }

        info!("Starting singleplayer server");
        let process = Self::command()?
            .arg(world_path)
            .stdin(Stdio::piped())
            .spawn()?;
        self.process = Some(process);

        Ok(())
    }

    pub fn extract_assets() -> std::io::Result<ExitStatus> {
        Self::command()?.arg("--extract-assets").status()
    }

    fn command() -> std::io::Result<Command> {
        let mut command = Command::new(std::fs::canonicalize(Self::path())?);
        command
            .current_dir(Settings::data_dir().join("fmc_server"))
            // The server listens for this in order to organize its files differently when running
            // as a cargo project. We don't want that when running it through the client.
            .env_remove("CARGO");

        // #[cfg(windows)]
        // {
        //     use std::os::windows::process::CommandExt;
        //
        //     const CREATE_NO_WINDOW: u32 = 0x08000000;
        //     command.creation_flags(CREATE_NO_WINDOW);
        // }

        Ok(command)
    }
}

// Catches when the user closes the window without quitting the game.
impl Drop for LocalServer {
    fn drop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let mut stdin = process.stdin.as_mut().unwrap();
            stdin.write_all(b"stop\n");

            let time = std::time::Instant::now();
            while time.elapsed().as_secs_f32() < 0.10 {
                match process.try_wait() {
                    Ok(Some(_)) => return,
                    _ => continue,
                }
            }

            process.kill().ok();
        }
    }
}

fn kill_server(time: Res<Time>, mut server: ResMut<LocalServer>) {
    if let Some(timer) = server.kill_timer.as_mut() {
        timer.tick(time.delta());

        if timer.is_finished() {
            error!("Couldn't stop server gracefully, killing it.");
            server.process.as_mut().unwrap().kill().ok();
            server.process = None;
            server.kill_timer = None;
            return;
        }

        match server.process.as_mut().unwrap().try_wait() {
            Ok(Some(_)) => {
                server.process = None;
                server.kill_timer = None;
            }
            _ => (),
        }
    }
}

// Try to gracefully stop the server
fn stop_server(mut server: ResMut<LocalServer>) {
    if let Some(process) = server.process.as_mut() {
        let mut stdin = process.stdin.as_mut().unwrap();
        stdin.write_all(b"stop\n");
        server.kill_timer = Some(Timer::new(
            std::time::Duration::from_millis(250),
            TimerMode::Once,
        ));
    }
}
