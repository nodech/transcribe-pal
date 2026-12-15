#![cfg(all(unix, feature = "daemon"))]

mod api;

pub(crate) use api::APIServer;
