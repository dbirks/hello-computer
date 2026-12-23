//! Common capture and input handles supplied by portal and direct Mutter sources.

use std::{
    os::fd::OwnedFd,
    sync::{Arc, Mutex},
};

use agent_types::BackendError;

use super::{coords::StreamGeometry, input::Input};

pub type GeometryHandle = Arc<Mutex<StreamGeometry>>;

/// A started desktop source. The PipeWire fd is present for portal sessions;
/// direct Mutter sources instead connect to the announced node on the regular
/// PipeWire socket.
pub trait SessionSource: Send + Sync {
    fn node_id(&self) -> u32;
    fn geometry_handle(&self) -> GeometryHandle;
    fn pipewire_fd(&self) -> Result<Option<OwnedFd>, BackendError>;
    fn input(&self) -> Input;

    fn geometry(&self) -> StreamGeometry {
        let geometry = self.geometry_handle();
        let geometry = geometry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *geometry
    }
}

#[must_use]
pub fn geometry_handle(initial: StreamGeometry) -> GeometryHandle {
    Arc::new(Mutex::new(initial))
}

pub fn update_frame_size(
    handle: &GeometryHandle,
    frame_px: (u32, u32),
) -> Result<(), BackendError> {
    let mut geometry = handle
        .lock()
        .map_err(|_| BackendError::Capture("stream geometry lock was poisoned".into()))?;
    if geometry.logical_size.0 <= 0 || geometry.logical_size.1 <= 0 {
        geometry.logical_size = (
            i32::try_from(frame_px.0)
                .map_err(|_| BackendError::Capture("captured width is too large".into()))?,
            i32::try_from(frame_px.1)
                .map_err(|_| BackendError::Capture("captured height is too large".into()))?,
        );
    }
    geometry.frame_px = frame_px;
    Ok(())
}
