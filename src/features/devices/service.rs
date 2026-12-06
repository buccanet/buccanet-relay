//! Deleting a device: the relay drops the days it took a credential, closes its streams and
//! drops its registration. Certificates are signed on request and never stored, and nothing else
//! the relay keeps names a device, so the token then names nothing.

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Deletes the device a token hash names, its registration last so a failure half way leaves a
/// token that can ask again. A token that names no device has nothing left to delete.
pub async fn delete(state: &AppState, token_hash: &str) -> AppResult<()> {
    let Some(device) = state.devices.by_token_hash(token_hash).await? else { return Ok(()) };
    if !state.limits.device.allow(&device.id) {
        return Err(AppError::rate_limited("Slow down a little."));
    }
    state.credentials.delete_device(&device.id).await?;
    state.hub.close_device(&device.id);
    state.devices.delete(&device.id).await?;
    Ok(())
}
