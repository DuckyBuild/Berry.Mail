//! Persistent, recipient-scoped SMTP delivery.
mod routing;
use mail_send::{SmtpClient, SmtpClientBuilder, smtp::AssertReply};
use rmail_core::{DeliveryJob, DeliveryOutcome, Error, MailCore, Store};
pub use routing::{Route, Routes};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::watch,
    task::JoinSet,
};

pub struct Relay(SmtpClientBuilder<String>);
impl Relay {
    pub fn new(
        host: String,
        port: u16,
        implicit_tls: bool,
        hostname: &str,
        credentials: Option<(String, String)>,
    ) -> io::Result<Self> {
        if !rmail_core::valid_hostname(hostname) || !rmail_core::valid_hostname(&host) || port == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid relay host or port",
            ));
        }
        let mut builder = SmtpClientBuilder::new(host, port)
            .map_err(io::Error::other)?
            .implicit_tls(implicit_tls)
            .helo_host(hostname)
            // mail-send applies one deadline to TCP, the greeting, TLS and AUTH together.
            .timeout(Duration::from_secs(600));
        if let Some(credentials) = credentials {
            builder = builder.credentials(credentials);
        }
        Ok(Self(builder))
    }

    async fn connect(
        &self,
    ) -> mail_send::Result<(
        SmtpClient<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>,
        Option<usize>,
    )> {
        // Keep the post-TLS EHLO response to negotiate envelope parameters.
        let transport = self.0.clone().say_ehlo(false);
        tokio::time::timeout(self.0.timeout, async {
            let mut client = transport.connect().await?;
            let capabilities = client.ehlo(&self.0.local_host).await?;
            if let Some(credentials) = &self.0.credentials {
                client.authenticate(credentials, &capabilities).await?;
            }
            Ok((client, advertised_limit(&capabilities)))
        })
        .await
        .map_err(|_| mail_send::Error::Timeout)?
    }

    async fn test_connection(&self) -> io::Result<()> {
        let result = tokio::time::timeout(Duration::from_secs(30), async {
            let (client, _) = self.connect().await?;
            client.quit().await
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Relay connection test timed out"))?;
        // A remote reply can contain arbitrary text, including echoed AUTH material.
        result.map_err(|error| match error {
            mail_send::Error::AuthenticationFailed(reply) => {
                io::Error::other(format!("Relay authentication failed (SMTP {})", reply.code))
            }
            mail_send::Error::UnexpectedReply(reply) => {
                io::Error::other(format!("Unexpected relay response (SMTP {})", reply.code))
            }
            mail_send::Error::UnsupportedAuthMechanism | mail_send::Error::Auth(_) => {
                io::Error::other("Relay authentication mechanism failed")
            }
            mail_send::Error::MissingStartTls => {
                io::Error::other("Relay does not advertise STARTTLS")
            }
            mail_send::Error::Tls(_) | mail_send::Error::InvalidTLSName => {
                io::Error::other("Relay TLS negotiation failed")
            }
            mail_send::Error::Io(e) => {
                io::Error::new(e.kind(), format!("Relay connection failed: {}", e.kind()))
            }
            _ => io::Error::other("Relay connection test failed"),
        })
    }

    async fn deliver(
        &self,
        job: &DeliveryJob,
        file: std::fs::File,
        signature: &str,
    ) -> DeliveryOutcome {
        // Configuration and connection failures apply to the relay, not the recipient.
        let (client, limit) = match self.connect().await {
            Ok(client) => client,
            Err(error) => return temporary_failure(&error),
        };
        match begin_data(
            client,
            job,
            message_size(&file, signature),
            limit,
            self.0.credentials.is_some(),
        )
        .await
        {
            Ok(session) => send_body(session, file, signature).await,
            Err(outcome) => outcome,
        }
    }
}

// Reserve capacity before MAIL so that closing a completed or rejected
// transaction never delays committing its outcome.
static SESSIONS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
type Permit = tokio::sync::SemaphorePermit<'static>;

fn advertised_limit(capabilities: &smtp_proto::EhloResponse<String>) -> Option<usize> {
    capabilities
        .has_capability(smtp_proto::EXT_SIZE)
        .then_some(capabilities.size)
}

fn message_size(mut file: &std::fs::File, signature: &str) -> Option<u64> {
    // Mail Core positions the cursor past the stored Return-Path before delivery.
    let offset = io::Seek::stream_position(&mut file).ok()?;
    file.metadata()
        .ok()?
        .len()
        .checked_sub(offset)?
        .checked_add(signature.len() as u64)
}

async fn begin_data<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut client: SmtpClient<T>,
    job: &DeliveryJob,
    size: Option<u64>,
    limit: Option<usize>,
    authenticated_relay: bool,
) -> Result<(SmtpClient<T>, Permit), DeliveryOutcome> {
    let permit = SESSIONS
        .acquire()
        .await
        .expect("delivery semaphore is never closed");
    if let (Some(size), Some(max)) = (size, limit)
        && max > 0
        && size > max as u64
    {
        quit(client, permit);
        return Err(DeliveryOutcome::PermanentWithStatus {
            code: None,
            subject: 3,
            detail: 4,
        });
    }
    let result = async {
        // RFC 5321 section 4.5.3.2 assigns each envelope command its own deadline.
        client.timeout = Duration::from_secs(300);
        let mut parameters = mail_send::smtp::message::Parameters::default();
        if let Some(bytes) = size.filter(|_| limit.is_some()) {
            parameters.add(("SIZE".to_owned(), bytes.to_string()));
        }
        if authenticated_relay {
            parameters.add(("AUTH", "<>"));
        }
        client.mail_from(&job.sender, &parameters).await?;
        client.rcpt_to(&job.recipient, &Default::default()).await?;
        client.timeout = Duration::from_secs(120);
        client.cmd(b"DATA\r\n").await?.assert_code(354)
    }
    .await;
    match result {
        Ok(()) => Ok((client, permit)),
        Err(error) => Err(end_failed_transaction(client, permit, error)),
    }
}

fn reply_code(error: &mail_send::Error) -> Option<u16> {
    match error {
        mail_send::Error::UnexpectedReply(reply)
        | mail_send::Error::AuthenticationFailed(reply) => Some(reply.code),
        _ => None,
    }
}

fn temporary_failure(error: &mail_send::Error) -> DeliveryOutcome {
    if let mail_send::Error::UnexpectedReply(reply) | mail_send::Error::AuthenticationFailed(reply) =
        error
        && (400..500).contains(&reply.code)
        && let [4, subject, detail] = reply.esc
    {
        return DeliveryOutcome::TemporaryWithStatus {
            code: reply.code,
            subject,
            detail,
        };
    }
    DeliveryOutcome::Temporary(reply_code(error))
}

fn smtp_failure(error: mail_send::Error) -> DeliveryOutcome {
    match error {
        mail_send::Error::UnexpectedReply(reply) if (500..600).contains(&reply.code) => {
            match reply.esc {
                [5, subject, detail] => DeliveryOutcome::PermanentWithStatus {
                    code: Some(reply.code),
                    subject,
                    detail,
                },
                _ => DeliveryOutcome::Permanent(reply.code),
            }
        }
        error => temporary_failure(&error),
    }
}

async fn send_body<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    (mut client, permit): (SmtpClient<T>, Permit),
    file: std::fs::File,
    signature: &str,
) -> DeliveryOutcome {
    match transfer_body(&mut client, file, signature).await {
        Ok(BodyTransfer::Finished) => {}
        Ok(BodyTransfer::InvalidContent) => {
            // Drop the connection mid-DATA, before the peer can accept a partial message.
            return DeliveryOutcome::PermanentWithStatus {
                code: None,
                subject: 6,
                detail: 0,
            };
        }
        Err(_) => return DeliveryOutcome::Temporary(None),
    }
    // RFC 5321 section 4.5.3.2.6 gives the receiver time to commit the message.
    match tokio::time::timeout(Duration::from_secs(600), client.read()).await {
        Ok(reply) => match reply.and_then(|reply| reply.into_positive_completion()) {
            Ok(reply) => {
                quit(client, permit);
                DeliveryOutcome::Delivered(reply.code)
            }
            Err(error) => end_failed_transaction(client, permit, error),
        },
        Err(_) => DeliveryOutcome::Temporary(None),
    }
}

fn end_failed_transaction<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    client: SmtpClient<T>,
    permit: Permit,
    error: mail_send::Error,
) -> DeliveryOutcome {
    if reply_code(&error).is_some_and(|code| (400..600).contains(&code) && code != 421) {
        quit(client, permit);
    }
    smtp_failure(error)
}

fn quit<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut client: SmtpClient<T>,
    permit: Permit,
) {
    tokio::spawn(async move {
        let _permit = permit;
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            let _ = client.cmd(b"QUIT\r\n").await;
            client.stream.shutdown().await
        })
        .await;
    });
}

// RFC 5321 section 4.5.3.2.5 limits the wait for each network write.
const DATA_WRITE_TIMEOUT: Duration = Duration::from_secs(180);

async fn write_data<W: AsyncWrite + Unpin>(writer: &mut W, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let count = tokio::time::timeout(DATA_WRITE_TIMEOUT, writer.write(bytes)).await??;
        if count == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[count..];
    }
    Ok(())
}

enum BodyTransfer {
    Finished,
    InvalidContent,
}

async fn transfer_body<T: AsyncRead + AsyncWrite + Unpin>(
    client: &mut SmtpClient<T>,
    file: std::fs::File,
    signature: &str,
) -> io::Result<BodyTransfer> {
    let mut reader = BufReader::new(tokio::fs::File::from_std(file));
    let writer = &mut client.stream;
    write_data(writer, signature.as_bytes()).await?;
    const BLOCK_SIZE: usize = 8192;
    let mut block = Vec::with_capacity(BLOCK_SIZE + 1001);
    let mut line = Vec::with_capacity(1000);
    loop {
        line.clear();
        let n = (&mut reader)
            .take(1001)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 {
            break;
        }
        if n > 1000 || !line.ends_with(b"\r\n") || line[..n - 2].contains(&b'\r') {
            return Ok(BodyTransfer::InvalidContent);
        }
        if line.starts_with(b".") {
            block.push(b'.');
        }
        block.extend_from_slice(&line);
        if block.len() >= BLOCK_SIZE {
            write_data(writer, &block).await?;
            block.clear();
        }
    }
    block.extend_from_slice(b".\r\n");
    write_data(writer, &block).await?;
    tokio::time::timeout(DATA_WRITE_TIMEOUT, writer.flush())
        .await
        .map_err(io::Error::from)??;
    Ok(BodyTransfer::Finished)
}

// Keep a completed SMTP attempt in memory while retrying its database write.
async fn retry_storage<T, F>(
    shutdown: &mut watch::Receiver<bool>,
    operation: &'static str,
    mut work: F,
) -> io::Result<Option<T>>
where
    T: Send + 'static,
    F: FnMut() -> rmail_core::Result<T> + Send + 'static,
{
    let mut delay = Duration::from_secs(1);
    loop {
        let (result, returned) = tokio::task::spawn_blocking(move || (work(), work)).await?;
        match result {
            Ok(value) => return Ok(Some(value)),
            Err(Error::Storage | Error::StorageFull) => {
                tracing::warn!(operation, "Queue storage unavailable");
                if *shutdown.borrow() {
                    return Ok(None);
                }
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {},
                    _ = shutdown.changed() => return Ok(None),
                }
                delay = (delay * 2).min(Duration::from_secs(60));
                work = returned;
            }
            Err(error) => return Err(io::Error::other(error)),
        }
    }
}

pub async fn run<S: Store>(
    core: MailCore<S>,
    routes: impl Into<Arc<Routes>>,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    let mut deliveries = JoinSet::new();
    let (stop_jobs, _) = watch::channel(false);
    let mut result = schedule(
        core,
        routes.into(),
        &mut shutdown,
        &stop_jobs,
        &mut deliveries,
    )
    .await;
    stop_jobs.send_replace(true);
    // Let every claimed recipient persist its result before returning.
    while let Some(done) = deliveries.join_next().await {
        result = result.and(done.map_err(io::Error::from).and_then(|job| job));
    }
    result
}

async fn schedule<S: Store>(
    core: MailCore<S>,
    routes: Arc<Routes>,
    shutdown: &mut watch::Receiver<bool>,
    stop_jobs: &watch::Sender<bool>,
    deliveries: &mut JoinSet<io::Result<()>>,
) -> io::Result<()> {
    const MAX_ACTIVE_DELIVERIES: usize = 4;
    let mut next_notice = tokio::time::Instant::now();
    while !*shutdown.borrow() && shutdown.has_changed().is_ok() {
        while let Some(done) = deliveries.try_join_next() {
            done??;
        }
        if tokio::time::Instant::now() >= next_notice {
            let worker = core.clone();
            let hostname = routes.hostname.clone();
            match tokio::task::spawn_blocking(move || worker.report_delivery_failure(&hostname))
                .await?
            {
                Ok(()) if deliveries.len() == MAX_ACTIVE_DELIVERIES => {
                    next_notice = tokio::time::Instant::now() + Duration::from_secs(1);
                }
                Ok(()) => {}
                Err(Error::Storage | Error::StorageFull) => {
                    tracing::warn!("Failure notice storage unavailable");
                    next_notice = tokio::time::Instant::now() + Duration::from_secs(5);
                }
                Err(error) => return Err(io::Error::other(error)),
            }
        }
        if deliveries.len() == MAX_ACTIVE_DELIVERIES {
            tokio::select! {
                Some(done) = deliveries.join_next() => done??,
                _ = tokio::time::sleep_until(next_notice) => {},
                _ = shutdown.changed() => break,
            }
            continue;
        }
        let worker = core.clone();
        let Some(next) = retry_storage(shutdown, "claim", move || {
            Ok(worker.claim_delivery()?.map(|job| {
                let file = worker.prepare_delivery(&job);
                (job, file)
            }))
        })
        .await?
        else {
            break;
        };
        if let Some((job, file)) = next {
            let routes = routes.clone();
            let worker = core.clone();
            let mut shutdown = stop_jobs.subscribe();
            deliveries.spawn(async move {
                let outcome = match file {
                    Ok((file, signature)) => {
                        let delivery = routes.deliver(&job, file, &signature);
                        tokio::pin!(delivery);
                        tokio::select! {
                            outcome = &mut delivery => outcome,
                            _ = shutdown.changed() => {
                                tokio::time::timeout(Duration::from_secs(5), &mut delivery)
                                    .await
                                    .unwrap_or(DeliveryOutcome::Temporary(None))
                            }
                        }
                    }
                    Err(error) => {
                        tracing::warn!(job = job.id, ?error, "Could not prepare queued message");
                        DeliveryOutcome::Temporary(None)
                    }
                };
                tracing::info!(
                    job = job.id,
                    attempt = job.attempt,
                    ?outcome,
                    "Delivery attempt finished"
                );
                retry_storage(&mut shutdown, "finish", move || {
                    worker.finish_delivery(job.clone(), outcome)
                })
                .await?;
                Ok(())
            });
        } else {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                Some(done) = deliveries.join_next(), if !deliveries.is_empty() => done??,
                _ = shutdown.changed() => break,
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
