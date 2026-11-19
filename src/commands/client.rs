#![cfg(all(unix, feature = "daemon"))]

use std::io::{BufWriter, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use anyhow::{Context, anyhow};
use clap::{Args, Subcommand};
use tracing::instrument;

use crate::commands::common::RuntimeDir;
use crate::shutdown::SimpleShutdown;

#[derive(Debug, Subcommand)]
pub(crate) enum ClientCommand {
    /// Play the audio stream
    Play,
    /// Pause the audio stream
    Pause,
}

#[derive(Debug, Args)]
pub(crate) struct ClientCommandArgs {
    /// Path to the sock dir
    #[arg(long)]
    sock_dir: Option<PathBuf>,

    #[command(subcommand)]
    client_command: ClientCommand,
}

#[instrument(level = "info", name = "client", skip_all)]
pub(crate) fn run(
    cmd_args: ClientCommandArgs,
    _sshutdown: SimpleShutdown,
) -> anyhow::Result<()> {
    let runtime_dir = RuntimeDir::new(cmd_args.sock_dir);
    let sock_file = runtime_dir.daemon_sock();

    let connection = UnixStream::connect(&sock_file)
        .map_err(|_| anyhow!("Failed to connect to daemon"))?;
    let mut writer = BufWriter::new(connection);

    match cmd_args.client_command {
        ClientCommand::Play => {
            writer
                .write_all(b"play\n")
                .context("Failed to write play command to daemon")?;
        }
        ClientCommand::Pause => {
            writer
                .write_all(b"pause\n")
                .context("Failed to pause play command to daemon")?;
        }
    }

    writer.flush().context("Failed to flush command to daemon")?;

    Ok(())
}
