//! Bounded TCP sessions shared by the mail protocols.
mod login;
pub use login::{Login, PasswordAttemptError, SignInError, password_attempt, plain_credentials};
use std::{
    future::Future,
    io::{self, Read, Write},
    net::{IpAddr, Shutdown, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, net::TcpListener, sync::watch, task::JoinSet};
const SESSION_LIMIT: usize = 32;
const IDLE: Duration = Duration::from_secs(300);
pub async fn serve(
    listener: TcpListener,
    busy: Option<&'static [u8]>,
    stop: impl Future<Output = ()>,
    handle: impl Fn(TimedSocket, IpAddr) -> io::Result<()> + Send + Sync + 'static,
) -> io::Result<()> {
    let handle = Arc::new(handle);
    let mut sessions = JoinSet::new();
    let (closing, _) = watch::channel(false);
    tokio::pin!(stop);
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => break,
            Some(_) = sessions.join_next(), if !sessions.is_empty() => {},
            accepted = listener.accept() => {
                let (mut client,peer) = accepted?;
                if sessions.len() >= SESSION_LIMIT {
                    if let Some(reply)=busy {let _=client.write_all(reply).await;}
                    continue;
                }
                let socket = client.into_std()?;
                socket.set_nonblocking(false)?;
                let control = socket.try_clone()?;
                let mut shutdown = closing.subscribe();
                let handle=handle.clone();
                sessions.spawn(async move {
                    let mut task = tokio::task::spawn_blocking(move || handle(TimedSocket::new(socket)?,peer.ip()));
                    tokio::select! {
                        _ = shutdown.changed() => { let _ = control.shutdown(Shutdown::Both); let _ = task.await; }
                        _ = &mut task => {}
                    }
                });
            }
        }
    }
    drop(listener);
    // Let active transactions complete before interrupting idle readers.
    if tokio::time::timeout(Duration::from_secs(5), async {
        while sessions.join_next().await.is_some() {}
    })
    .await
    .is_err()
    {
        closing.send_replace(true);
        while sessions.join_next().await.is_some() {}
    }
    Ok(())
}

/// Watches the whole login exchange, including the first TLS handshake.
pub struct AuthenticationDeadline {
    end: tokio::time::Instant,
    timer: tokio::task::JoinHandle<()>,
}

impl AuthenticationDeadline {
    fn start(socket: &TcpStream, window: Duration) -> io::Result<Self> {
        let control = socket.try_clone()?;
        let end = tokio::time::Instant::now() + window;
        let timer = tokio::spawn(async move {
            tokio::time::sleep_until(end).await;
            let _ = control.shutdown(Shutdown::Both);
        });
        Ok(Self { end, timer })
    }

    fn expired(&self) -> bool {
        tokio::time::Instant::now() >= self.end
    }
}

impl Drop for AuthenticationDeadline {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

pub struct TimedSocket {
    socket: TcpStream,
    end: Instant,
    idle: ReadTimeout,
}
impl Read for TimedSocket {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let remaining = self.end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.socket
            .set_read_timeout(Some(self.idle.get().min(remaining)))?;
        self.socket.read(out)
    }
}
impl Write for TimedSocket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}
pub trait Transport: Read + Write {
    /// Finish an intentional protocol shutdown after writing its final reply.
    fn finish(&mut self) -> io::Result<()>;
}

impl Transport for TimedSocket {
    fn finish(&mut self) -> io::Result<()> {
        self.flush()
    }
}

impl<S: Read + Write> Transport for rustls::StreamOwned<rustls::ServerConnection, S> {
    fn finish(&mut self) -> io::Result<()> {
        self.conn.send_close_notify();
        self.flush()
    }
}

impl TimedSocket {
    pub fn authentication_deadline(&self) -> io::Result<AuthenticationDeadline> {
        AuthenticationDeadline::start(&self.socket, Duration::from_secs(60))
    }
    pub fn set_lifetime(&mut self, lifetime: Duration) {
        self.end = Instant::now() + lifetime;
    }
    pub fn read_timeout(&self) -> ReadTimeout {
        self.idle.clone()
    }
    fn new(socket: TcpStream) -> io::Result<Self> {
        socket.set_write_timeout(Some(Duration::from_secs(30)))?;
        Ok(Self {
            socket,
            end: Instant::now() + Duration::from_secs(1800),
            idle: ReadTimeout(Arc::new(std::sync::atomic::AtomicU64::new(
                IDLE.as_millis() as u64,
            ))),
        })
    }
}

#[derive(Clone)]
pub struct ReadTimeout(Arc<std::sync::atomic::AtomicU64>);
impl ReadTimeout {
    pub fn set(&self, timeout: Duration) {
        self.0.store(
            timeout.as_millis().max(1) as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    pub fn get(&self) -> Duration {
        Duration::from_millis(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn login_deadline_disconnects_only_pending_connections() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        for authenticated in [false, true] {
            let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (mut server, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let window = Duration::from_secs(60);
            let mut guard = Some(AuthenticationDeadline::start(&server, window).unwrap());
            tokio::time::advance(window / 2).await;
            peer.write_all(b"a").unwrap();
            let mut byte = [0];
            server.read_exact(&mut byte).unwrap();
            if authenticated {
                drop(guard.take());
            }
            tokio::time::advance(window).await;
            if authenticated {
                server.write_all(b"b").unwrap();
                peer.read_exact(&mut byte).unwrap();
                assert_eq!(byte, *b"b");
            } else {
                let deadline = guard.as_mut().unwrap();
                assert!(deadline.expired());
                (&mut deadline.timer).await.unwrap();
                assert_eq!(peer.read(&mut byte).unwrap(), 0);
            }
        }
    }
}
