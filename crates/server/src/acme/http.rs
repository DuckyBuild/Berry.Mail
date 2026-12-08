//! The HTTP-01 listener has no routes into the dashboard or mail store.
use http_body_util::Full;
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::{CACHE_CONTROL, HOST},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{convert::Infallible, io, time::Duration};
use tokio::{net::TcpListener, sync::watch, task::JoinSet};

pub struct Challenge {
    host: String,
    path: String,
    body: Bytes,
}

impl Challenge {
    pub fn new(host: &str, token: &str, authorization: &str) -> Self {
        Self {
            host: host.to_owned(),
            path: format!("/.well-known/acme-challenge/{token}"),
            body: Bytes::copy_from_slice(authorization.as_bytes()),
        }
    }
}

fn answer(challenges: &[Challenge], request: Request<Incoming>) -> Response<Full<Bytes>> {
    let host = request
        .headers()
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<hyper::http::uri::Authority>().ok());
    let found = match (request.method(), host, request.uri().path_and_query()) {
        (&Method::GET, Some(host), Some(path)) => challenges.iter().find(|entry| {
            path.as_str() == entry.path && host.host().eq_ignore_ascii_case(&entry.host)
        }),
        _ => None,
    };
    let (status, bytes) = match found {
        Some(entry) => (StatusCode::OK, entry.body.clone()),
        None => (StatusCode::NOT_FOUND, Bytes::new()),
    };
    Response::builder()
        .status(status)
        .header(CACHE_CONTROL, "no-store")
        .header("content-type", "application/octet-stream")
        .body(Full::new(bytes))
        .unwrap()
}

pub async fn serve(
    listener: TcpListener,
    challenges: watch::Receiver<Vec<Challenge>>,
) -> io::Result<()> {
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = clients.join_next() => {}
            accepted = listener.accept(), if clients.len() < 32 => {
                let (socket, _) = accepted?;
                let active = challenges.clone();
                clients.spawn(async move {
                    let respond = service_fn(move |request| std::future::ready(Ok::<_, Infallible>(answer(&active.borrow(), request))));
                    let mut http = http1::Builder::new();
                    http.keep_alive(false).max_buf_size(8192);
                    let _ = tokio::time::timeout(Duration::from_secs(5), http.serve_connection(TokioIo::new(socket), respond)).await;
                });
            }
        }
    }
}
