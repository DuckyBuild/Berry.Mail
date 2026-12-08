use crate::{check_records, verification_resolver};
use rmail_core::{MailCore, Store};
use std::{io, time::Duration};
use tokio::sync::watch;

async fn check_next<S: Store>(core: MailCore<S>) -> io::Result<bool> {
    let reader = core.clone();
    let next = tokio::task::spawn_blocking(move || reader.next_dns_check())
        .await?
        .map_err(io::Error::other)?;
    let Some((lease, records)) = next else {
        return Ok(false);
    };
    let results = check_records(verification_resolver().await, &records).await;
    tokio::task::spawn_blocking(move || core.finish_dns_check(lease, records, results))
        .await?
        .map_err(io::Error::other)?;
    Ok(true)
}

async fn recheck_ownership<S: Store>(core: MailCore<S>) -> io::Result<bool> {
    let reader = core.clone();
    let next = tokio::task::spawn_blocking(move || reader.next_ownership_check())
        .await?
        .map_err(io::Error::other)?;
    let Some((lease, proof)) = next else {
        return Ok(false);
    };
    let status = crate::check_ownership(verification_resolver().await, &proof).await;
    let result =
        tokio::task::spawn_blocking(move || core.finish_ownership_check(None, lease, status))
            .await?;
    match result {
        Ok(_) | Err(rmail_core::Error::Conflict) => Ok(true),
        Err(error) => Err(io::Error::other(error)),
    }
}

pub async fn run<S: Store>(core: MailCore<S>, closing: watch::Receiver<bool>) -> io::Result<()> {
    let regular = run_checks(|| check_next(core.clone()), closing.clone());
    if core.schedules_ownership_checks() {
        let check = || recheck_ownership(core.clone());
        tokio::join!(regular, check_loop(&check, closing));
    } else {
        regular.await;
    }
    Ok(())
}

async fn run_checks<F, Fut>(check: F, closing: watch::Receiver<bool>)
where
    F: Fn() -> Fut,
    Fut: Future<Output = io::Result<bool>>,
{
    // Each check claims a different due domain in the storage transaction.
    tokio::join!(
        check_loop(&check, closing.clone()),
        check_loop(&check, closing)
    );
}

async fn check_loop<F, Fut>(check: &F, mut closing: watch::Receiver<bool>)
where
    F: Fn() -> Fut,
    Fut: Future<Output = io::Result<bool>>,
{
    while !*closing.borrow() {
        let result = tokio::select! {
            _ = closing.changed() => break,
            result = check() => result,
        };
        let delay = match result {
            Ok(true) => Duration::from_secs(1),
            Ok(false) => Duration::from_secs(30),
            Err(error) => {
                tracing::warn!(%error, "Scheduled DNS verification could not finish");
                Duration::from_secs(5)
            }
        };
        tokio::select! {
            _ = closing.changed() => break,
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn slow_dns_checks_leave_capacity_for_another_domain() {
        let (closing, shutdown) = watch::channel(false);
        let (started, mut attempts) = mpsc::unbounded_channel();
        let runner = tokio::spawn(run_checks(
            move || {
                let started = started.clone();
                async move {
                    let (release, held) = tokio::sync::oneshot::channel::<()>();
                    started.send(release).unwrap();
                    held.await.unwrap();
                    Ok(true)
                }
            },
            shutdown,
        ));
        let _slow = attempts.recv().await.unwrap();
        let second = tokio::time::timeout(Duration::from_secs(2), attempts.recv())
            .await
            .expect("another domain must be checked")
            .unwrap();
        assert!(attempts.try_recv().is_err());
        second.send(()).unwrap();
        let _next = tokio::time::timeout(Duration::from_secs(3), attempts.recv())
            .await
            .expect("a free worker must keep checking")
            .unwrap();
        closing.send_replace(true);
        tokio::time::timeout(Duration::from_secs(1), runner)
            .await
            .unwrap()
            .unwrap();
    }
}
