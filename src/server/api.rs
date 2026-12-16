#![cfg(all(unix, feature = "daemon"))]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use std::collections::BTreeMap;

use std::sync::Arc;
use std::sync::atomic::{self, AtomicBool, Ordering::SeqCst};
use std::sync::mpsc;

use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::Result;
use thiserror::Error;
use tracing::{debug, error, instrument};

use crate::audio::session::{BroadcastMessage, SessionAPI, SessionAPIError};
use crate::shutdown::AtomicShutdown;

const ATOMIC_ORDERING: atomic::Ordering = SeqCst;
const MAX_LINE_LEN: usize = 100;

#[derive(Debug, Error)]
pub(crate) enum APIServerError {
    #[error("Failed to bind to sock file: {0}")]
    BindError(std::io::Error),

    #[error("Failed to remove sock file: {0}")]
    RemoveError(std::io::Error),
}

pub(crate) struct APIServerHandle {
    thread_handle: JoinHandle<Result<(), APIServerError>>,
    socket_path: Arc<Path>,
    shutdown_flag: Arc<AtomicBool>,
}

impl APIServerHandle {
    pub fn join(self) -> thread::Result<Result<(), APIServerError>> {
        self.thread_handle.join()
    }
}

impl AtomicShutdown for APIServerHandle {
    fn is_shutdown(&self) -> bool {
        self.thread_handle.is_finished()
    }

    fn request_shutdown(&self) {
        self.shutdown_flag.store(true, ATOMIC_ORDERING);

        debug!("shutting down server.");
        let res = UnixStream::connect(&self.socket_path);
        drop(res)
    }
}

pub(crate) struct APIServer {
    socket_path: Arc<Path>,
    shutdown_flag: Arc<AtomicBool>,
    connection_id: ConnectionId,
    connections: BTreeMap<ConnectionId, ConnectionHandle>,
    session_api: SessionAPI,
}

impl APIServer {
    #[instrument(level = "debug", name = "api-server:start", skip_all)]
    pub fn start(
        sock_path: PathBuf,
        session_api: SessionAPI,
    ) -> APIServerHandle {
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let socket_path: Arc<Path> = sock_path.into();

        let mut server = APIServer {
            socket_path: socket_path.clone(),
            connection_id: 0,
            connections: BTreeMap::new(),
            shutdown_flag: shutdown_flag.clone(),
            session_api,
        };

        let handle = thread::Builder::new()
            .name("api-server".into())
            .spawn(move || {
                debug!("Starting server...");

                let res = server.run();
                debug!("Server stopped.");
                res
            })
            .unwrap();

        APIServerHandle {
            thread_handle: handle,
            socket_path: socket_path.clone(),
            shutdown_flag: shutdown_flag.clone(),
        }
    }

    #[instrument(level = "debug", name = "api-server.run", skip_all)]
    fn run(&mut self) -> Result<(), APIServerError> {
        let bind = UnixListener::bind(&self.socket_path)
            .map_err(APIServerError::BindError)?;

        debug!("Accepting connections at: {:?}", &self.socket_path);
        while !self.shutdown_flag.load(ATOMIC_ORDERING) {
            let Ok((stream, _)) = bind.accept() else {
                debug!("Failed to accept connection");
                continue;
            };

            self.connection_id = self.connection_id.wrapping_add(1);

            if self.shutdown_flag.load(ATOMIC_ORDERING) {
                break;
            }

            match ConnectionHandle::start(
                stream,
                self.connection_id,
                self.session_api.clone(),
            ) {
                Ok(handle) => {
                    debug!("Accepted connection");
                    self.connections.insert(self.connection_id, handle);
                }
                Err(e) => {
                    eprintln!("Failed to initialize connection: {:?}", e);
                }
            }

            self.cleanup_closed();
        }

        debug!("closing server...");

        self.request_shutdown();
        self.wait_for_shutdown();

        drop(bind);
        fs::remove_file(&self.socket_path)
            .map_err(APIServerError::RemoveError)?;

        Ok(())
    }

    fn cleanup_closed(&mut self) {
        let connections: BTreeMap<_, _> =
            self.connections.extract_if(.., |_, v| v.is_shutdown()).collect();

        for connection in connections.into_values() {
            _ = connection.join()
        }
    }

    fn request_shutdown(&mut self) {
        for connection in self.connections.values() {
            connection.request_shutdown();
        }
    }

    fn wait_for_shutdown(&mut self) {
        let connections = std::mem::take(&mut self.connections);

        for (_, connection) in connections.into_iter() {
            _ = connection.join()
        }
    }
}

#[derive(Debug, Error)]
enum ConnectionError {
    #[error("Stream clone failed: {0}")]
    StreamClone(std::io::Error),

    #[error("Write to stream failed: {0}")]
    StreamWrite(std::io::Error),

    #[error("Set write timeout failed: {0}")]
    SetTimeout(std::io::Error),

    #[error("Failed to subscribe: {0}")]
    Subscribe(SessionAPIError),
}

type ConnectionId = u32;

struct ConnectionHandle {
    id: ConnectionId,
    shutdown: Arc<ConnectionShutdown>,
    read_handle: JoinHandle<Result<(), ConnectionError>>,
    write_handle: JoinHandle<Result<(), ConnectionError>>,
}

impl ConnectionHandle {
    #[instrument(level = "debug", name = "connection:start", skip_all)]
    fn start(
        stream: UnixStream,
        id: ConnectionId,
        session_api: SessionAPI,
    ) -> Result<ConnectionHandle, ConnectionError> {
        stream
            .set_write_timeout(Some(Duration::from_secs(1)))
            .map_err(ConnectionError::SetTimeout)?;

        let stream_shutdown =
            stream.try_clone().map_err(ConnectionError::StreamClone)?;

        let stream_write =
            stream.try_clone().map_err(ConnectionError::StreamClone)?;

        let stream_read = BufReader::new(stream);

        let (write_channel, write_rx) = mpsc::sync_channel(20);

        let shutdown = Arc::new(ConnectionShutdown {
            id,
            flag: AtomicBool::new(false),
            write_channel: write_channel.clone(),
            stream_shutdown,
        });

        let mut conn_read = ConnectionRead {
            id,
            max_line_len: MAX_LINE_LEN,
            session_api: session_api.clone(),
            stream_read,
        };

        let mut conn_write =
            ConnectionWrite { id, stream_write, rx: write_rx };

        let read_shutdown = Arc::clone(&shutdown);
        let read_handle = thread::Builder::new()
            .name(format!("con-read-{id}"))
            .spawn(move || conn_read.read(read_shutdown))
            .unwrap();

        let writer_shutdown = Arc::clone(&shutdown);
        let write_handle = thread::Builder::new()
            .name(format!("con-write-{id}"))
            .spawn(move || conn_write.write(writer_shutdown))
            .unwrap();

        let subscribe_write = write_channel.clone();
        let subscribed = Box::new(move |message: BroadcastMessage| -> bool {
            match subscribe_write.try_send(message.into()) {
                Ok(_) => true,
                // We skip slow consumers by dropping messages,
                // but we don't drop them.
                // Consumers need to ensure big enough buffer.
                Err(mpsc::TrySendError::Full(_)) => true,
                Err(mpsc::TrySendError::Disconnected(_)) => false,
            }
        });

        if let Err(e) = session_api.subscribe(subscribed) {
            shutdown.request_shutdown();
            return Err(ConnectionError::Subscribe(e));
        }

        Ok(ConnectionHandle { id, read_handle, write_handle, shutdown })
    }

    #[instrument(level = "debug", name = "connection::join", skip_all)]
    fn join(self) -> thread::Result<Result<(), ConnectionError>> {
        debug!("joining {} connection threads.", self.id);
        let write = self.write_handle.join();
        let read = self.read_handle.join();
        debug!("joined {} connection threads.", self.id);

        Ok(write?.and(read?))
    }
}

impl AtomicShutdown for ConnectionHandle {
    fn is_shutdown(&self) -> bool {
        self.read_handle.is_finished() && self.write_handle.is_finished()
    }

    fn request_shutdown(&self) {
        self.shutdown.request_shutdown();
    }
}

struct ConnectionShutdown {
    id: ConnectionId,
    flag: AtomicBool,
    stream_shutdown: UnixStream,
    write_channel: mpsc::SyncSender<WriteCommand>,
}

impl ConnectionShutdown {
    fn request_shutdown(&self) {
        if self.flag.swap(true, ATOMIC_ORDERING) {
            return;
        }

        _ = self.write_channel.try_send(WriteCommand::Shutdown);
        _ = self
            .stream_shutdown
            .shutdown(std::net::Shutdown::Both)
            .inspect_err(|e| {
                error!("Failed to shutdown connection {}: {:?}", self.id, e);
            });
    }

    fn is_requested(&self) -> bool {
        self.flag.load(ATOMIC_ORDERING)
    }
}

struct ConnectionRead {
    id: ConnectionId,
    max_line_len: usize,
    stream_read: BufReader<UnixStream>,
    session_api: SessionAPI,
}

impl ConnectionRead {
    #[instrument(level = "debug", name = "connection:read", skip_all)]
    fn read(
        &mut self,
        shutdown: Arc<ConnectionShutdown>,
    ) -> Result<(), ConnectionError> {
        debug!("Read {} was initialized", self.id);

        let max_read: usize = self.max_line_len + 1;
        let mut take_stream = (&mut self.stream_read).take(max_read as u64);
        let mut line_buffer = String::with_capacity(max_read);

        while let Ok(r) = take_stream.read_line(&mut line_buffer)
            && r > 0
        {
            if !line_buffer.ends_with('\n') {
                debug!("Line too long or connection ended mid-line");
                break;
            }

            let lower = line_buffer.trim().to_lowercase();

            if lower == "pause" {
                _ = self.session_api.pause();
            }

            if lower == "play" {
                _ = self.session_api.play();
            }

            take_stream = (&mut self.stream_read).take(max_read as u64);
            line_buffer.clear();
        }

        shutdown.request_shutdown();

        debug!("Connection {} read stopped", self.id);

        Ok(())
    }
}

#[derive(Debug)]
enum WriteMessage {
    Playing,
    Paused,
}

impl WriteMessage {
    fn as_bytes(&self) -> &[u8] {
        use WriteMessage::*;

        match self {
            Playing => b"playing\n",
            Paused => b"paused\n",
        }
    }
}

#[derive(Debug)]
enum WriteCommand {
    Write(WriteMessage),
    Shutdown,
}

impl From<BroadcastMessage> for WriteCommand {
    fn from(value: BroadcastMessage) -> Self {
        match value {
            BroadcastMessage::Playing => Self::Write(WriteMessage::Playing),
            BroadcastMessage::Paused => Self::Write(WriteMessage::Paused),
        }
    }
}

struct ConnectionWrite {
    id: ConnectionId,
    stream_write: UnixStream,
    rx: mpsc::Receiver<WriteCommand>,
}

impl ConnectionWrite {
    #[instrument(level = "debug", name = "connection:write", skip_all)]
    fn write(
        &mut self,
        shutdown: Arc<ConnectionShutdown>,
    ) -> Result<(), ConnectionError> {
        let mut result = Ok(());

        while !shutdown.is_requested() {
            match self.rx.recv() {
                Err(mpsc::RecvError) => {
                    // Disconnected, we shutdown
                    break;
                }

                Ok(WriteCommand::Shutdown) => {
                    break;
                }

                Ok(WriteCommand::Write(message)) => {
                    if shutdown.is_requested() {
                        break;
                    }

                    if let Err(e) =
                        self.stream_write.write_all(message.as_bytes())
                    {
                        result = Err(ConnectionError::StreamWrite(e));
                        break;
                    }
                }
            }
        }

        shutdown.request_shutdown();

        debug!("Connection {} write stopped", self.id);

        result
    }
}
