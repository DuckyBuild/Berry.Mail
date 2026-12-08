use rmail_tls::Certificate;
use std::{io, path::PathBuf, time::Duration};
use tokio::sync::watch;

/// One polling task serves every listener using the configured identity.
pub async fn watch_files(
    identity: Certificate,
    chain: PathBuf,
    key: PathBuf,
    mut stop: watch::Receiver<bool>,
) -> io::Result<()> {
    let mut reported_failure = false;
    loop {
        tokio::select! {
            _ = stop.changed() => return Ok(()),
            _ = tokio::time::sleep(Duration::from_secs(10)) => {}
        }
        let identity = identity.clone();
        let (chain, key) = (chain.clone(), key.clone());
        match tokio::task::spawn_blocking(move || identity.reload(&chain, &key)).await? {
            Ok(changed) => {
                if changed {
                    tracing::info!("Reloaded configured TLS certificate");
                }
                reported_failure = false;
            }
            Err(_) if !reported_failure => {
                tracing::warn!(
                    "Could not reload configured TLS certificate; retaining active identity"
                );
                reported_failure = true;
            }
            Err(_) => {}
        }
    }
}
