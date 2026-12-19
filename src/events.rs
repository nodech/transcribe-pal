#![cfg(all(unix, feature = "daemon"))]

use std::{
    error::Error,
    fmt::Display,
    process::{Command, Stdio},
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
};

use tracing::{debug, error, info, instrument};

use crate::{
    audio::session::{BroadcastMessage, SessionAPI},
    shutdown::AtomicShutdown,
};

type ExecError = Box<dyn Error + Sync + Send + 'static>;
type EventCommand =
    Box<dyn Fn(Event) -> Result<(), ExecError> + Send + 'static>;

#[derive(Debug)]
pub(crate) enum Event {
    Playing,
    Paused,
    Shutdown,
}

impl Event {
    fn name(&self) -> &'static str {
        match self {
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Shutdown => "shutdown",
        }
    }
}

impl Display for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum EventCommandsError {}

struct EventCommands {
    on_play: Vec<EventCommand>,
    on_pause: Vec<EventCommand>,
    events: mpsc::Receiver<Event>,
}

impl EventCommands {
    #[instrument(level = "debug", name = "events:start", skip_all)]
    fn start(
        session_api: SessionAPI,
        on_play: Vec<EventCommand>,
        on_pause: Vec<EventCommand>,
    ) -> EventCommandsHandle {
        let (tx, rx) = mpsc::channel();
        let mut server = EventCommands { events: rx, on_play, on_pause };

        let thread_handle = thread::Builder::new()
            .name("events".into())
            .spawn(move || {
                debug!("events server started");
                let result = server.run();
                debug!("events server stopped");
                result
            })
            .unwrap();

        let sub_tx = tx.clone();
        let sub_fn = Box::new(move |msg: BroadcastMessage| -> bool {
            let resend = match msg {
                BroadcastMessage::Playing => Event::Playing,
                BroadcastMessage::Paused => Event::Paused,
            };

            _ = sub_tx.send(resend);

            true
        });

        let handle = EventCommandsHandle { sender: tx, handle: thread_handle };

        if session_api.subscribe(sub_fn).is_err() {
            handle.request_shutdown();
        }

        handle
    }

    #[instrument(level = "debug", name = "events.run", skip_all)]
    fn run(&mut self) -> Result<(), EventCommandsError> {
        while let Ok(msg) = self.events.recv() {
            match msg {
                Event::Playing => self.play_all(),
                Event::Paused => self.pause_all(),
                Event::Shutdown => {
                    info!("shutting down EventCommands.");
                    break;
                }
            }
        }

        Ok(())
    }

    fn play_all(&mut self) {
        for play in &self.on_play {
            _ = play(Event::Playing);
        }
    }

    fn pause_all(&mut self) {
        for pause in &self.on_pause {
            _ = pause(Event::Paused);
        }
    }
}

pub(crate) struct EventCommandsBuilder {
    on_play: Vec<EventCommand>,
    on_pause: Vec<EventCommand>,
}

impl EventCommandsBuilder {
    pub(crate) fn new() -> Self {
        Self { on_play: vec![], on_pause: vec![] }
    }

    pub(crate) fn on_play(&mut self, cmd: EventCommand) -> &mut Self {
        self.on_play.push(cmd);
        self
    }

    pub(crate) fn on_pause(&mut self, cmd: EventCommand) -> &mut Self {
        self.on_pause.push(cmd);
        self
    }

    pub(crate) fn start(self, api: SessionAPI) -> EventCommandsHandle {
        EventCommands::start(api, self.on_play, self.on_pause)
    }
}

pub(crate) struct EventCommandsHandle {
    handle: JoinHandle<Result<(), EventCommandsError>>,
    sender: Sender<Event>,
}

impl EventCommandsHandle {
    pub(crate) fn join(
        self,
    ) -> thread::Result<Result<(), EventCommandsError>> {
        self.handle.join()
    }
}

impl AtomicShutdown for EventCommandsHandle {
    fn is_shutdown(&self) -> bool {
        self.handle.is_finished()
    }

    fn request_shutdown(&self) {
        if let Err(e) = self.sender.send(Event::Shutdown) {
            error!("Failed to shutdown events: {e}");
        }
    }
}

pub(crate) fn cmd_handler(cmd: String) -> EventCommand {
    Box::new(move |event: Event| {
        debug!("Executing {cmd} for event: {event}");

        let mut child = Command::new(cmd.clone())
            .arg(event.name())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let exit = child.wait()?;

        if !exit.success() {
            debug!("Command {cmd} exitted with error");
        }

        Ok(())
    })
}
