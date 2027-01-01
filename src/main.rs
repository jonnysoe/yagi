#[cfg(not(target_os = "windows"))]
compile_error!("yagi only supports Windows for now.");

mod archives;
mod cache;
mod cli;
mod error;
mod gui;
mod http;
mod installer;
mod log;
mod metadata;
mod updater;
mod version;
mod win;

use clap::Parser;

use crate::cli::{Cli, Commands, run_cli};
use crate::log::Logger;

fn main() {
    let cli = Cli::parse();
    match cli.command {
        None | Some(Commands::Gui) => {
            win::detach_console_if_owned();
            gui::launch_gui();
        }
        Some(cmd) => {
            if let Err(err) = run_cli(cmd) {
                Logger::stderr_only().error(err.to_string());
                std::process::exit(1);
            }
        }
    }
}
