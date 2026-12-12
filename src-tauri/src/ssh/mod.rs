pub use aerotab_shared::ssh::*;

pub async fn init() -> crate::Result<()> {
    aerotab_shared::ssh::init()
        .await
        .map_err(|e| crate::CoreError::Ssh(e.to_string()))
}
