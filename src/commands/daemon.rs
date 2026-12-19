#![cfg(all(unix, feature = "daemon"))]

use std::path::PathBuf;
use std::time::Duration;
use std::{fs, io};

use anyhow::anyhow;
use clap::Args;
use tracing::{debug, instrument};

use crate::audio;
use crate::events::{EventCommandsBuilder, cmd_handler};
use crate::lockfile::acquire_lock_file;

use crate::commands::common::{
    CommandModelKind, MultiWriterOptions, RuntimeDir, multi_writer,
};

use crate::model::{self, StoreDirectoryPath};
use crate::shutdown::{ShutdownAllController, SimpleShutdown};
use crate::transcribe::{
    self, MAX_SPEECH_END_DELAY_MS, MIN_SPEECH_END_DELAY_MS, ModelConfig,
    ModelKind,
};

use crate::server;

#[cfg(feature = "tray")]
use crate::tray;

#[derive(Debug, Args)]
#[command(after_help = concat!(
    "Commands passed with --play-command or --pause-command run one at a time.\n",
    "A long-running command delays later commands and daemon shutdown.",
))]
pub(crate) struct DaemonCommandArgs {
    /// Audio host on the system
    #[arg(long)]
    host: Option<String>,

    /// Audio device on the host
    #[arg(long)]
    device: Option<String>,

    #[cfg(feature = "wayland")]
    /// Print text using wtype
    #[arg(long)]
    wtype: bool,

    /// Print to stdout
    #[arg(long)]
    stdout: bool,

    /// Path to the store
    #[arg(long)]
    store_dir: Option<PathBuf>,

    /// Path to the sock dir
    #[arg(long)]
    sock_dir: Option<PathBuf>,

    #[arg(long, value_enum, default_value_t = CommandModelKind::Parakeet)]
    model: CommandModelKind,

    /// Microphone threshold (0.0 - 1.0)
    #[arg(long)]
    mic_threshold: Option<f32>,

    #[arg(
        long,
        help = format!("Speech end delay in milliseconds ({MIN_SPEECH_END_DELAY_MS} - {MAX_SPEECH_END_DELAY_MS})"),
        value_parser = clap::value_parser!(u64).range(
            MIN_SPEECH_END_DELAY_MS..=MAX_SPEECH_END_DELAY_MS)
    )]
    speech_end_delay: Option<u64>,

    #[cfg(feature = "tray")]
    /// Don't show the tray
    #[arg(long)]
    no_tray: bool,

    /// Start transcribing on start
    #[arg(long, short)]
    play_on_start: bool,

    /// Commands to execute on "playing"
    #[arg(long)]
    play_command: Vec<String>,

    /// Commands to execute on "paused"
    #[arg(long)]
    pause_command: Vec<String>,
}

#[instrument(level = "info", name = "daemon", skip_all)]
pub(crate) fn run(
    cmd_args: DaemonCommandArgs,
    sshutdown: SimpleShutdown,
) -> anyhow::Result<()> {
    let DaemonCommandArgs {
        host,
        device,
        #[cfg(feature = "wayland")]
        wtype,
        stdout,
        store_dir,
        sock_dir,
        model,
        mic_threshold,
        speech_end_delay,
        #[cfg(feature = "tray")]
        no_tray,
        play_on_start,

        play_command,
        pause_command,
    } = cmd_args;

    let model_kind = ModelKind::from(model);

    let store_dir = StoreDirectoryPath::from_opt_path(store_dir)?;
    let model_manifests = model::load_manifests()?;
    let manifest = model_manifests.get(model_kind.as_str()).ok_or(anyhow!(
        "Model {} is not supported (No manifest).",
        model_kind.as_str()
    ))?;

    let fs_backend = model::FSBackend::new();
    let mut store = model::Store::new(store_dir, fs_backend);
    let model_store = model::ModelStore::from_store(&mut store, manifest);

    let multi = multi_writer(MultiWriterOptions {
        stdout,
        #[cfg(feature = "wayland")]
        wtype,
    })?;

    let model = ModelConfig::default()
        .with_path_opt(Some(model_store.model_path()))
        .with_kind(model_kind);

    let model_config = model.audio_conig();

    debug!(model = ?model, model_audio_config = ?model_config,
        "model configs");

    let transcriber = transcribe::AudioTranscriberBuilder::default()
        .try_with_mic_threshold_opt(mic_threshold)?
        .try_with_speech_end_delay_opt(
            speech_end_delay.map(Duration::from_millis),
        )?
        .with_model(model)
        .build(multi)?;

    debug!("built transcriber");

    let device_config = audio::SessionConfig {
        audio_config: audio::SessionAudioConfig {
            preferred_host: host,
            preferred_device: device,
            buffer_size: Some(2048),
            timeout: Some(Duration::from_secs(1)),

            model_config,
        },
        retry_config: audio::SessionRetryConfig::default(),
    };

    let runtime_dir = RuntimeDir::new(sock_dir);

    fs::create_dir_all(&runtime_dir)?;

    let sock_file = runtime_dir.daemon_sock();
    let lock_file = runtime_dir.daemon_lock();

    let _lock = acquire_lock_file(&lock_file)?;

    fs::remove_file(&sock_file).or_else(|e| {
        if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) }
    })?;

    let session_handle = audio::Session::start(device_config, transcriber);
    let session_api = session_handle.api();

    let mut event_commands = EventCommandsBuilder::new();

    for play_cmd in play_command {
        event_commands.on_play(cmd_handler(play_cmd));
    }

    for pause_cmd in pause_command {
        event_commands.on_pause(cmd_handler(pause_cmd));
    }

    let events_handle = event_commands.start(session_api.clone());

    #[cfg(feature = "tray")]
    let tray_handle = (!no_tray)
        .then(|| tray::TranscribeTray::start(session_api.clone()))
        .transpose()?;

    if play_on_start {
        session_api.play().map_err(|e| {
            anyhow!("Failed to start playing the stream: {:?}", e)
        })?;
    }

    let server_handle = server::APIServer::start(sock_file, session_api);

    {
        let mut shutdown = ShutdownAllController::default();
        shutdown.register(&sshutdown);
        shutdown.register(&session_handle);
        shutdown.register(&server_handle);
        shutdown.register(&events_handle);
        #[cfg(feature = "tray")]
        if let Some(tray_handle) = tray_handle.as_ref() {
            shutdown.register(tray_handle);
        }

        shutdown.wait();
    }

    session_handle
        .join()
        .expect("Failed to join thread")
        .map_err(|e| anyhow!("Audio session failed: {:?}", e))?;

    server_handle
        .join()
        .expect("Failed to join thread")
        .map_err(|e| anyhow!("Daemon server failed: {:?}.", e))?;

    events_handle
        .join()
        .expect("Failed to join thread")
        .map_err(|e| anyhow!("Event handle server failed: {:?}", e))?;

    Ok(())
}
