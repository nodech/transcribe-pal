#![cfg(feature = "tray")]

use std::sync::{
    Arc,
    atomic::{self, AtomicBool},
};

use anyhow::{Error, anyhow};

use crate::{
    audio::session::{BroadcastMessage, SessionAPI},
    shutdown::AtomicShutdown,
};
use ksni::blocking::TrayMethods;

const ICON_WIDTH: i32 = 48;
const ICON_HEIGHT: i32 = 48;

const ICON_BYTES: usize = (ICON_WIDTH * ICON_HEIGHT * 4) as usize;

const ICON_ON: &[u8; ICON_BYTES] =
    include_bytes!(concat!(env!("OUT_DIR"), "/tray-on.icon"));
const ICON_OFF: &[u8; ICON_BYTES] =
    include_bytes!(concat!(env!("OUT_DIR"), "/tray-off.icon"));

#[derive(Debug, Default)]
enum TranscribeTrayStatus {
    #[default]
    Paused,
    Playing,
}

#[derive(Debug, Default)]
pub(crate) struct TranscribeTray {
    status: TranscribeTrayStatus,
}

impl ksni::Tray for TranscribeTray {
    fn id(&self) -> String {
        env!("CARGO_PKG_NAME").into()
    }

    fn title(&self) -> String {
        "transcribe-pal-t".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let data = match self.status {
            TranscribeTrayStatus::Playing => ICON_ON,
            TranscribeTrayStatus::Paused => ICON_OFF,
        };

        vec![ksni::Icon {
            width: ICON_WIDTH,
            height: ICON_HEIGHT,
            data: data.to_vec(),
        }]
    }
}

impl TranscribeTray {
    pub(crate) fn start(
        session_api: SessionAPI,
    ) -> Result<TranscribeTrayHandle, Error> {
        let handle = TranscribeTrayHandle {
            requested: Arc::new(AtomicBool::new(false)),
            handle: Self::default().spawn()?,
        };

        // TODO: Maybe consider tray thread with separate
        // consumer channel.
        handle.clone().subscribe(session_api)?;

        Ok(handle)
    }
}

#[derive(Clone)]
pub(crate) struct TranscribeTrayHandle {
    requested: Arc<AtomicBool>,
    handle: ksni::blocking::Handle<TranscribeTray>,
}

impl AtomicShutdown for TranscribeTrayHandle {
    fn is_shutdown(&self) -> bool {
        self.handle.is_closed()
    }

    fn request_shutdown(&self) {
        if !self.requested.swap(true, atomic::Ordering::SeqCst) {
            _ = self.handle.shutdown();
        }
    }
}

impl TranscribeTrayHandle {
    pub(crate) fn subscribe(
        self,
        session_api: SessionAPI,
    ) -> anyhow::Result<()> {
        // TODO: Maybe consider tray thread, as this internally uses channel
        // so this may for some reason stall.
        if let Err(e) = session_api.subscribe(Box::new(
            move |message: BroadcastMessage| {
                if self.is_shutdown() {
                    return false;
                }

                self.update(message);
                true
            },
        )) {
            return Err(anyhow!(
                "Failed to subscribe to session from tray: {:?}",
                e,
            ));
        }

        Ok(())
    }

    pub(crate) fn update(&self, message: BroadcastMessage) {
        self.handle.update(|tray: &mut TranscribeTray| match message {
            BroadcastMessage::Playing => {
                tray.status = TranscribeTrayStatus::Playing;
            }
            BroadcastMessage::Paused => {
                tray.status = TranscribeTrayStatus::Paused;
            }
        });
    }
}
