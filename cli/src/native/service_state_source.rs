//! Existing-installation readers must not initiate an upgrade during a census,
//! schema preview or browser catalog import.
use super::service_model::ServiceState;
use super::service_store::{selected_service_state, JsonServiceStateStore, ServiceStateStore};
use std::{fs, io, path::Path};

pub(crate) fn load_existing(path: &Path) -> Result<ServiceState, String> {
    match selected_service_state(path)? {
        Some(snapshot) => Ok(snapshot),
        None => JsonServiceStateStore::new(path).load(),
    }
}

/// JSON is an in-memory projection for versioned legacy readers. Never use it
/// as a replacement for the selected database or as a rollback image.
pub(crate) fn read_document(path: &Path) -> io::Result<String> {
    match selected_service_state(path).map_err(io::Error::other)? {
        Some(snapshot) => serde_json::to_string(&snapshot).map_err(io::Error::other),
        None => fs::read_to_string(path),
    }
}
