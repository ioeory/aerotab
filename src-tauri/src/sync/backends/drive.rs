//! Desktop Google Drive token provider bridging `oauth::drive` into `aerotab_shared::sync::backends::drive`.

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::Mutex;

pub use aerotab_shared::sync::backends::drive::{DriveBackend, DriveTokenProvider};

use crate::sync::{oauth::drive, SyncError};

struct DesktopDriveTokenProvider {
    client_id: String,
    token: Mutex<drive::Token>,
}

#[async_trait]
impl DriveTokenProvider for DesktopDriveTokenProvider {
    async fn access_token(&self) -> Result<String, SyncError> {
        let mut token = self.token.lock().await;
        if token.expires_at <= chrono::Utc::now().timestamp() + 60 {
            *token = drive::refresh(&self.client_id).await?;
        }
        Ok(token.access_token.clone())
    }

    async fn invalidate(&self, _token: &str) {
        if let Ok(refreshed) = drive::refresh_force(&self.client_id).await {
            *self.token.lock().await = refreshed;
        }
    }
}

pub async fn open_drive_backend(
    client_id: String,
    prefix: String,
) -> Result<DriveBackend, SyncError> {
    let client_id = client_id.trim().to_owned();
    let token = drive::refresh(&client_id).await?;
    let provider = Arc::new(DesktopDriveTokenProvider {
        client_id,
        token: Mutex::new(token),
    });
    DriveBackend::with_token_provider(prefix, provider, None, None)
}
