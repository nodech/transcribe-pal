#![cfg(feature = "tray")]

use anyhow::Error;

use crate::{shutdown::AtomicShutdown, tray};
use ksni::blocking::TrayMethods;

const ICON_WIDTH: i32 = 48;
const ICON_HEIGHT: i32 = 48;

const ICON_BYTES: usize = (ICON_WIDTH * ICON_HEIGHT * 4) as usize;

const ICON_ON: &[u8; ICON_BYTES] =
    include_bytes!(concat!(env!("OUT_DIR"), "/tray-on.icon"));
const ICON_OFF: &[u8; ICON_BYTES] =
    include_bytes!(concat!(env!("OUT_DIR"), "/tray-off.icon"));

#[derive(Debug, Default)]
pub(crate) struct TranscribeTray {
    transcribing: bool,
}

impl ksni::Tray for TranscribeTray {
    fn id(&self) -> String {
        env!("CARGO_PKG_NAME").into()
    }

    fn title(&self) -> String {
        "transcribe-pal-t".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let pixels = if self.transcribing { ICON_ON } else { ICON_OFF };

        vec![ksni::Icon {
            width: ICON_WIDTH as i32,
            height: ICON_HEIGHT as i32,
            data: pixels.to_vec(),
        }]
    }
}

impl TranscribeTray {
    pub(crate) fn start() -> Result<TranscribeTrayHandle, Error> {
        let handle = Self::default().spawn()?;

        Ok(TranscribeTrayHandle { handle })
    }
}

pub(crate) struct TranscribeTrayHandle {
    handle: ksni::blocking::Handle<TranscribeTray>,
}
