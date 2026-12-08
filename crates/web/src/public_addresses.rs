use super::{Api, ApiError, token, work};
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use rmail_core::{MailCore, Store, public_mail_address};
use std::{net::IpAddr, time::Duration};
use tokio::sync::Semaphore;

#[derive(serde::Serialize)]
pub(super) struct Addresses {
    ipv4: Option<IpAddr>,
    ipv6: Option<IpAddr>,
}

pub(super) async fn detect<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<Json<Addresses>> {
    let session = token(&headers)?;
    work(move || {
        if !core.is_server_admin(&session)? {
            return Err(rmail_core::Error::Denied.into());
        }
        Ok(())
    })
    .await?;
    static LOOKUPS: Semaphore = Semaphore::const_new(2);
    let _permit = LOOKUPS
        .try_acquire()
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
    let https = HttpsConnectorBuilder::new()
        .try_with_platform_verifier()
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "public_ip_unavailable"))?
        .https_only()
        .enable_http1()
        .build();
    let client = Client::builder(TokioExecutor::new()).build(https);
    let (ipv4, ipv6) = tokio::join!(
        lookup(&client, Uri::from_static("https://api.ipify.org/"), true),
        lookup(&client, Uri::from_static("https://api6.ipify.org/"), false),
    );
    Ok(Json(Addresses { ipv4, ipv6 }))
}

async fn lookup(
    client: &Client<HttpsConnector<HttpConnector>, Body>,
    uri: Uri,
    ipv4: bool,
) -> Option<IpAddr> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let reply = client.get(uri).await.ok()?;
        if reply.status() != StatusCode::OK {
            return None;
        }
        let bytes = to_bytes(Body::new(reply.into_body()), 64).await.ok()?;
        candidate(&bytes, ipv4)
    })
    .await
    .ok()
    .flatten()
}

fn candidate(bytes: &[u8], ipv4: bool) -> Option<IpAddr> {
    let ip: IpAddr = std::str::from_utf8(bytes).ok()?.trim().parse().ok()?;
    (ip.is_ipv4() == ipv4 && public_mail_address(ip)).then_some(ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn local_http_responses_are_bounded_and_redirects_are_ignored() {
        use axum::{Router, response::Redirect, routing::get};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new()
                    .route("/valid", get(|| async { "8.8.4.4" }))
                    .route(
                        "/large",
                        get(|| async { format!("{}8.8.4.4", " ".repeat(80)) }),
                    )
                    .route("/redirect", get(|| async { Redirect::temporary("/valid") })),
            )
            .await
            .unwrap();
        });
        let connector = HttpsConnectorBuilder::new()
            .try_with_platform_verifier()
            .unwrap()
            .https_or_http()
            .enable_http1()
            .build();
        let client = Client::builder(TokioExecutor::new()).build(connector);
        for (path, expected) in [
            ("valid", Some("8.8.4.4")),
            ("large", None),
            ("redirect", None),
            ("absent", None),
        ] {
            let uri = format!("http://{address}/{path}").parse().unwrap();
            assert_eq!(
                lookup(&client, uri, true).await,
                expected.map(|s| s.parse().unwrap())
            );
        }
        server.abort();
    }
    #[test]
    fn checks_address_family_and_public_routability() {
        assert_eq!(
            candidate(b"8.8.8.8\n", true).unwrap().to_string(),
            "8.8.8.8"
        );
        assert!(candidate(b"2606:4700:4700::1111", false).is_some());
        for (body, v4) in [
            ("8.8.8.8", false),
            ("::1", false),
            ("100.64.0.1", true),
            ("192.168.1.2", true),
            ("fc00::1", false),
            ("8.8.8.8, 1.1.1.1", true),
        ] {
            assert!(candidate(body.as_bytes(), v4).is_none());
        }
    }
}
