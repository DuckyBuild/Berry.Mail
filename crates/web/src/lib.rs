//! Local HTTPS administration adapter. All durable state and authorization live in Mail Core.
mod aliases;
mod assets;
mod audit;
mod backups;
mod catch_all;
mod client_settings;
pub use client_settings::{ClientListeners, ManagedCertificate};
mod directory;
mod dns;
mod domain_test;
mod drafts;
mod favicon;
mod forwarding;
mod language;
mod mail_tls;
mod mailbox;
mod public_addresses;
mod queue;
mod request;
mod sessions;
mod setup_access;
mod spam;
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use rmail_core::{Error, MailCore, SessionToken, Store};
use rmail_net::{Login, SignInError};
use serde::Deserialize;
use serde_json::{Value, json};
pub use setup_access::SetupAccess;
use std::{future::Future, io, net::SocketAddr, time::Duration};
use tokio::{net::TcpListener, sync::Semaphore};

const COOKIE: &str = "__Host-rmail";
static WORKERS: Semaphore = Semaphore::const_new(4);

struct ApiError(StatusCode, &'static str);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}
impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        use StatusCode as S;
        let (status, code) = match error {
            Error::Invalid => (S::BAD_REQUEST, "invalid_input"),
            Error::ForwardingDomainUnverified => (S::CONFLICT, "forwarding_domain_unverified"),
            Error::InvalidMailHostname => (S::BAD_REQUEST, "invalid_mail_hostname"),
            Error::InvalidPublicIpv4 => (S::BAD_REQUEST, "invalid_public_ipv4"),
            Error::InvalidPublicIpv6 => (S::BAD_REQUEST, "invalid_public_ipv6"),
            Error::MissingConfirmedIpv6 => (S::BAD_REQUEST, "missing_confirmed_ipv6"),
            Error::FactorRequired => (S::UNAUTHORIZED, "factor_required"),
            Error::Authentication => (S::UNAUTHORIZED, "authentication_required"),
            Error::Denied => (S::FORBIDDEN, "access_denied"),
            Error::DomainAccountsChanged => (S::CONFLICT, "domain_accounts_changed"),
            Error::DeletionConfirmation => (S::CONFLICT, "deletion_confirmation"),
            Error::OutstandingDeliveries => (S::CONFLICT, "outstanding_deliveries"),
            Error::Conflict => (S::CONFLICT, "conflict"),
            Error::Missing => (S::NOT_FOUND, "not_found"),
            Error::SendingLimit => (S::TOO_MANY_REQUESTS, "sending_limit"),
            Error::Quota => (S::CONFLICT, "quota_exceeded"),
            Error::Size => (S::PAYLOAD_TOO_LARGE, "size_limit"),
            Error::StorageFull => (S::INSUFFICIENT_STORAGE, "storage_full"),
            Error::Storage | Error::Integrity => (S::INTERNAL_SERVER_ERROR, "storage_error"),
        };
        Self(status, code)
    }
}
type Api<T> = Result<T, ApiError>;
type Payload<T> = Result<Json<T>, JsonRejection>;
fn payload<T>(data: Payload<T>) -> Api<T> {
    data.map(|Json(v)| v)
        .map_err(|e| ApiError(e.status(), "invalid_json"))
}
async fn work<T: Send + 'static>(f: impl FnOnce() -> Api<T> + Send + 'static) -> Api<T> {
    let permit = WORKERS
        .try_acquire()
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"))?
}
fn token(headers: &HeaderMap) -> Api<SessionToken> {
    let mut cookies = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|h| h.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .filter(|(k, _)| *k == COOKIE);
    if let Some((_, v)) = cookies.next()
        && cookies.next().is_none()
        && v.len() == 64
        && v.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(SessionToken::from_bearer(v.into()));
    }
    Err(Error::Authentication.into())
}
async fn guard(req: Request, next: Next) -> Response {
    // Browser scripts from other origins cannot set this header without a successful CORS preflight.
    let mut response = if req.method() != Method::GET
        && req.method() != Method::HEAD
        && (req
            .headers()
            .get("x-rmail-request")
            .is_none_or(|v| v != "1")
            || req.headers().get(header::ORIGIN).is_some_and(|origin| {
                req.headers()
                    .get(header::HOST)
                    .and_then(|v| v.to_str().ok())
                    .is_none_or(|host| {
                        origin.to_str().ok() != Some(format!("https://{host}").as_str())
                    })
            })) {
        ApiError(StatusCode::FORBIDDEN, "origin_denied").into_response()
    } else if matches!(
        (
            req.method(),
            req.extensions()
                .get::<axum::extract::MatchedPath>()
                .map(|path| path.as_str())
        ),
        (&Method::GET, Some(backups::EXPORT))
            | (&Method::PUT, Some(backups::PATH))
            | (&Method::POST, Some(backups::VERIFY | backups::RESTORE))
    ) {
        // A full snapshot can outlive an ordinary API request. The handler bounds concurrency.
        next.run(req).await
    } else {
        // Leave time for authorization and audit before the 30-second SMTP probe.
        let deadline = match req.extensions().get::<axum::extract::MatchedPath>() {
            Some(path) if path.as_str() == dns::RELAY_TEST_PATH => Duration::from_secs(45),
            _ => Duration::from_secs(30),
        };
        match tokio::time::timeout(deadline, next.run(req)).await {
            Ok(response) => response,
            Err(_) => ApiError(StatusCode::REQUEST_TIMEOUT, "request_timeout").into_response(),
        }
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    code: Option<String>,
    login: String,
    password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    setup_token: Option<String>,
    login: String,
    password: String,
    locale: Option<String>,
}
async fn health<S: Store>(State(core): State<MailCore<S>>) -> Api<Json<Value>> {
    let probe = work(move || {
        core.setup_required()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage_unavailable"))?;
        Ok(Json(json!({"status":"ready"})))
    });
    tokio::time::timeout(Duration::from_secs(3), probe)
        .await
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage_timeout"))?
}
async fn status<S: Store>(
    State(core): State<MailCore<S>>,
    axum::Extension(access): axum::Extension<SetupAccess>,
) -> Api<Json<Value>> {
    work(move || {
        let required = core.setup_required()?;
        let mut status = json!({"setup_required":required,"default_locale":core.server_locale()?});
        if required && access.is_remote() {
            status["setup_token_required"] = Value::Bool(true);
        }
        Ok(Json(status))
    })
    .await
}
async fn bootstrap<S: Store>(
    axum::Extension(access): axum::Extension<SetupAccess>,
    State(core): State<MailCore<S>>,
    data: Payload<Bootstrap>,
) -> Api<StatusCode> {
    let creds = payload(data)?;
    work(move || {
        if !core.setup_required()? {
            return Err(ApiError(StatusCode::CONFLICT, "setup_complete"));
        }
        access.authorize(creds.setup_token)?;
        if let Some(locale) = &creds.locale {
            language::supported(locale)?;
        }

        core.bootstrap_with_locale(&creds.login, &creds.password, creds.locale.as_deref())?;
        access.completed();
        Ok(StatusCode::CREATED)
    })
    .await
}
async fn login<S: Store>(
    State(core): State<MailCore<S>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    data: Payload<Credentials>,
) -> Api<Response> {
    let creds = payload(data)?;
    let session = work(move || {
        let mut guard = Login::new(&core, None);
        guard
            .sign_in_with_code(
                &creds.login,
                &creds.password,
                peer.ip(),
                rmail_core::SessionSource::Web,
                creds.code.as_deref(),
            )
            .map_err(|e| match e {
                SignInError::FactorRequired => Error::FactorRequired.into(),
                SignInError::Invalid => ApiError(StatusCode::UNAUTHORIZED, "invalid_credentials"),
                SignInError::Busy => ApiError(StatusCode::TOO_MANY_REQUESTS, "login_throttled"),
            })?;
        Ok(guard.token.take().unwrap())
    })
    .await?;
    let cookie = format!(
        "{COOKIE}={}; Path=/; Secure; HttpOnly; SameSite=Strict",
        session.bearer()
    );
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}
async fn runtime_statistics<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<Json<rmail_core::RuntimeStatistics>> {
    let auth = token(&headers)?;
    work(move || Ok(Json(core.runtime_statistics(&auth)?))).await
}
#[derive(serde::Serialize)]
struct DashboardOverview {
    #[serde(flatten)]
    server_overview: rmail_core::Overview,
    dashboard_tls: Option<rmail_tls::CertificateValidity>,
    acme: Option<ManagedTls>,
    enrollment_available: bool,
    encrypted_export_enabled: bool,
    backup_activity: Option<rmail_core::BackupActivity>,
}

#[derive(serde::Serialize)]
struct ManagedTls {
    #[serde(flatten)]
    config: rmail_tls::AcmeConfig,
    renewal: rmail_tls::RenewalState,
}

async fn overview<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    axum::Extension(certificate): axum::Extension<rmail_tls::Certificate>,
    axum::Extension(clients): axum::Extension<ClientListeners>,
) -> Api<Json<DashboardOverview>> {
    let session = token(&headers)?;
    work(move || {
        let server_overview = core.overview(&session)?;
        Ok(Json(DashboardOverview {
            server_overview,
            encrypted_export_enabled: clients.encrypted_export.is_some(),
            backup_activity: clients.backup_activity.map(|feed| *feed.borrow()),
            dashboard_tls: certificate.validity().ok(),
            enrollment_available: clients.enroll_certificate.is_some(),
            acme: clients
                .acme
                .or_else(|| {
                    clients
                        .dashboard_acme
                        .and_then(|feed| feed.borrow().clone())
                })
                .map(|(config, feed)| ManagedTls {
                    config: (*config).clone(),
                    renewal: *feed.borrow(),
                }),
        }))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CertificateEnrollment {
    hostnames: Vec<String>,
    http_challenge_address: SocketAddr,
    staging: bool,
    agree_tos: bool,
}

async fn enroll_certificate<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    axum::Extension(clients): axum::Extension<ClientListeners>,
    body: Payload<CertificateEnrollment>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    work(move || {
        rmail_core::require(core.is_server_admin(&session)?)?;
        let request = payload(body)?;
        if !request.agree_tos {
            return Err(Error::Invalid.into());
        }
        let enroll = clients.enroll_certificate.ok_or(Error::Conflict)?;
        core.request_certificate_enrollment(&session, request.staging)?;
        enroll(
            request.hostnames,
            request.http_challenge_address,
            request.staging,
        )?;
        Ok(StatusCode::ACCEPTED)
    })
    .await
}

async fn statistics<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<Json<rmail_core::ServerStatistics>> {
    let session = token(&headers)?;
    work(move || Ok(Json(core.server_statistics(&session)?))).await
}
async fn session<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<Json<rmail_core::AdminRoles>> {
    let token = token(&headers)?;
    work(move || Ok(Json(core.admin_roles(&token)?))).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordChange {
    current_password: String,
    new_password: String,
}
async fn change_password<S: Store>(
    State(core): State<MailCore<S>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    data: Payload<PasswordChange>,
) -> Api<Response> {
    let session = token(&headers)?;
    let change = payload(data)?;
    work(move || {
        rmail_net::password_attempt(peer.ip(), || {
            core.change_password(&session, &change.current_password, &change.new_password)
        })
        .map_err(|error| match error {
            rmail_net::PasswordAttemptError::Throttled => {
                ApiError(StatusCode::TOO_MANY_REQUESTS, "login_throttled")
            }
            rmail_net::PasswordAttemptError::Core(Error::Denied) => {
                ApiError(StatusCode::FORBIDDEN, "incorrect_password")
            }
            rmail_net::PasswordAttemptError::Core(other) => other.into(),
        })
    })
    .await?;
    Ok(expire_session_cookie())
}
async fn logout<S: Store>(State(core): State<MailCore<S>>, headers: HeaderMap) -> Api<Response> {
    let token = token(&headers)?;
    work(move || {
        core.logout(&token)?;
        Ok(())
    })
    .await?;
    Ok(expire_session_cookie())
}
fn expire_session_cookie() -> Response {
    (
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            format!("{COOKIE}=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict"),
        )],
    )
        .into_response()
}
pub async fn serve<S: Store>(
    listener: TcpListener,
    core: MailCore<S>,
    cert: rmail_tls::Certificate,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    serve_with_access(listener, core, cert, SetupAccess::local(), stop).await
}

pub async fn serve_with_access<S: Store>(
    listener: TcpListener,
    core: MailCore<S>,
    cert: rmail_tls::Certificate,
    access: SetupAccess,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    serve_configured(
        listener,
        core,
        cert,
        access,
        ClientListeners::default(),
        stop,
    )
    .await
}

pub async fn serve_configured<S: Store>(
    listener: TcpListener,
    core: MailCore<S>,
    cert: rmail_tls::Certificate,
    access: SetupAccess,
    clients: ClientListeners,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    if !listener.local_addr()?.ip().is_loopback() && !access.is_remote() {
        return Err(io::Error::other(
            "Local administration requires a loopback address",
        ));
    }
    let app = Router::new()
        .route("/api/health", get(health::<S>))
        .route("/api/setup", get(status::<S>).post(bootstrap::<S>))
        .route(
            "/api/session",
            get(session::<S>).post(login::<S>).delete(logout::<S>),
        )
        .route(
            "/api/preferences/password",
            axum::routing::put(change_password::<S>),
        )
        .route("/api/statistics/runtime", get(runtime_statistics::<S>))
        .route("/api/statistics", get(statistics::<S>))
        .route(
            "/api/tls/enrollment",
            axum::routing::put(enroll_certificate::<S>),
        )
        .route("/api/statistics/overview", get(overview::<S>))
        .merge(sessions::routes::<S>())
        .route(
            "/api/mail/client-settings",
            get(client_settings::settings::<S>),
        )
        .layer(axum::Extension(cert.clone()))
        .merge(mailbox::routes::<S>())
        .merge(drafts::routes::<S>())
        .merge(assets::routes())
        .merge(aliases::routes::<S>())
        .merge(catch_all::routes::<S>())
        .merge(spam::routes::<S>())
        .merge(forwarding::routes::<S>())
        .merge(dns::routes::<S>())
        .merge(domain_test::routes::<S>())
        .route(
            "/api/backups/schedule",
            get(backups::schedule::<S>).put(backups::set_schedule::<S>),
        )
        .route(backups::EXPORT, get(backups::export::<S>))
        .layer(axum::Extension(clients))
        .merge(directory::routes::<S>())
        .merge(queue::routes::<S>())
        .merge(audit::routes::<S>())
        .route("/api/backups", get(backups::list::<S>))
        .route(backups::RESTORE, axum::routing::post(backups::restore::<S>))
        .route(backups::VERIFY, axum::routing::post(backups::verify::<S>))
        .route(backups::PATH, axum::routing::put(backups::create::<S>))
        .merge(language::routes::<S>())
        .fallback(|| async { ApiError(StatusCode::NOT_FOUND, "not_found") })
        .method_not_allowed_fallback(|| async {
            ApiError(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed")
        })
        .layer(axum::Extension(access))
        .layer(DefaultBodyLimit::max(8192))
        .layer(middleware::from_fn(guard))
        .with_state(core);
    let config = axum_server::tls_rustls::RustlsConfig::from_config(cert.server_config());
    let handle = axum_server::Handle::new();
    let mut listener = axum_server::from_tcp_rustls(listener.into_std()?, config)?
        .http1_only()
        .first_request_timeout(Duration::from_secs(15))
        .handle(handle.clone());
    listener
        .http_builder()
        .http1()
        .header_read_timeout(Duration::from_secs(15))
        .max_headers(48);
    let server = listener.serve(app.into_make_service_with_connect_info::<SocketAddr>());
    tokio::pin!(server);
    tokio::select! {result=&mut server=>result,_=stop=>{handle.graceful_shutdown(Some(Duration::from_secs(5)));server.await}}
}

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn capacity_errors_are_distinct_from_mailbox_quota_and_storage_faults() {
        for (error, status, code) in [
            (
                Error::StorageFull,
                StatusCode::INSUFFICIENT_STORAGE,
                "storage_full",
            ),
            (Error::Quota, StatusCode::CONFLICT, "quota_exceeded"),
            (
                Error::Integrity,
                StatusCode::INTERNAL_SERVER_ERROR,
                "storage_error",
            ),
            (
                Error::Storage,
                StatusCode::INTERNAL_SERVER_ERROR,
                "storage_error",
            ),
        ] {
            let ApiError(actual_status, actual_code) = error.into();
            assert_eq!((actual_status, actual_code), (status, code));
        }
    }
}
