use super::{Api, ApiError, token, work};
use axum::{
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{
    client::legacy::{
        Client,
        connect::{HttpConnector, dns::Name},
    },
    rt::TokioExecutor,
};
use rmail_core::{MailCore, Store, public_mail_address, valid_hostname};
use std::{io, net::IpAddr, time::Duration};
use tokio::sync::Semaphore;

fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        Some("image/x-icon")
    } else {
        None
    }
}

fn response(bytes: Vec<u8>) -> Response {
    match mime(&bytes) {
        Some(kind) => (
            [
                (header::CONTENT_TYPE, kind),
                (
                    header::CONTENT_SECURITY_POLICY,
                    "sandbox; default-src 'none'",
                ),
            ],
            bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn fetch(name: &str) -> Api<Vec<u8>> {
    if !valid_hostname(name)
        || !name.contains('.')
        || name.parse::<IpAddr>().is_ok()
        || !name
            .rsplit('.')
            .next()
            .is_some_and(|s| s.bytes().any(|b| b.is_ascii_alphabetic()))
    {
        return Err(rmail_core::Error::Invalid.into());
    }
    static FETCHES: Semaphore = Semaphore::const_new(4);
    let _permit = FETCHES
        .acquire()
        .await
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        // This is the transport's resolver. No second DNS lookup can replace a checked address.
        let resolver = tower::service_fn(|host: Name| async move {
            let public = tokio::net::lookup_host((host.as_str(), 443))
                .await?
                .filter(|addr| public_mail_address(addr.ip()))
                .collect::<Vec<_>>();
            Ok::<_, io::Error>(public.into_iter())
        });
        let mut http = HttpConnector::new_with_resolver(resolver);
        http.enforce_http(false);
        let connector = HttpsConnectorBuilder::new()
            .try_with_platform_verifier()
            .ok()?
            .https_only()
            .enable_http1()
            .wrap_connector(http);
        let client = Client::builder(TokioExecutor::new()).build::<_, Body>(connector);
        for path in ["favicon.ico", "apple-touch-icon.png"] {
            let uri: Uri = format!("https://{name}/{path}").parse().ok()?;
            let reply = client.get(uri).await.ok()?;
            if reply.status() == StatusCode::OK {
                let bytes = to_bytes(Body::new(reply.into_body()), 262144).await.ok()?;
                if mime(&bytes).is_some() {
                    return Some(bytes.to_vec());
                }
            }
        }
        None
    })
    .await;
    Ok(result.ok().flatten().unwrap_or_default())
}

pub(super) async fn preview<S: Store>(
    State(core): State<MailCore<S>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Api<Response> {
    let auth = token(&headers)?;
    work(move || {
        if core.is_server_admin(&auth)? {
            Ok(())
        } else {
            Err(rmail_core::Error::Denied.into())
        }
    })
    .await?;
    Ok(response(fetch(&name).await?))
}

pub(super) async fn saved<S: Store>(
    State(core): State<MailCore<S>>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Api<Response> {
    let auth = token(&headers)?;
    let reader = core.clone();
    let (name, cached) = work(move || Ok(reader.domain_favicon(&auth, id)?)).await?;
    if let Some(bytes) = cached {
        return Ok(response(bytes));
    }
    let image = fetch(&name).await?;
    let result = response(image.clone());
    let auth = token(&headers)?;
    work(move || Ok(core.cache_domain_favicon(&auth, id, name, image)?)).await?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognizes_only_supported_raster_formats() {
        assert_eq!(mime(b"<svg></svg>"), None);
        assert_eq!(mime(&[0, 0, 1, 0, 1, 0]), Some("image/x-icon"));
        assert_eq!(mime(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
    }
}
