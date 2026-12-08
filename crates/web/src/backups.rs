use super::{Api, ApiError, token, work};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use rmail_core::{MailCore, Store};
use tokio::sync::Semaphore;

pub(super) const EXPORT: &str = "/api/backups/download";
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExportQuery {
    domain: Option<String>,
    account: Option<String>,
}
pub(super) async fn export<S: Store>(
    State(core): State<MailCore<S>>,
    axum::Extension(clients): axum::Extension<super::ClientListeners>,
    query: Result<axum::extract::Query<ExportQuery>, axum::extract::rejection::QueryRejection>,
    method: axum::http::Method,
    headers: HeaderMap,
) -> Api<impl axum::response::IntoResponse> {
    let session = token(&headers)?;
    if method != axum::http::Method::GET {
        return Err(ApiError(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
        ));
    }
    if headers
        .get("sec-fetch-site")
        .is_none_or(|v| v != "same-origin")
        && headers.get("x-rmail-request").is_none_or(|v| v != "1")
    {
        return Err(ApiError(StatusCode::FORBIDDEN, "origin_denied"));
    }
    work(move || {
        rmail_core::require(core.is_server_admin(&session)?)?;
        let axum::extract::Query(query) = query.map_err(|_| rmail_core::Error::Invalid)?;
        let (scope, name) = match (query.domain.as_deref(), query.account.as_deref()) {
            (None, None) => (None, "rmail-backup.tar.age"),
            (Some(domain), None) if !domain.is_empty() => (
                Some(rmail_core::BackupScope::Domain(domain)),
                "rmail-domain.tar.age",
            ),
            (None, Some(account)) if !account.is_empty() => (
                Some(rmail_core::BackupScope::Account(account)),
                "rmail-account.tar.age",
            ),
            _ => return Err(rmail_core::Error::Invalid.into()),
        };
        let create = clients
            .encrypted_export
            .ok_or(ApiError(StatusCode::NOT_FOUND, "not_found"))?;
        let permit = BACKUP
            .try_acquire()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
        let file = super::mailbox::full_download(create(scope)?)?;
        core.record_encrypted_backup(&session, scope)?;
        Ok(super::mailbox::download(
            file,
            format!("attachment; filename=\"{name}\""),
            Some(permit),
        ))
    })
    .await
}

pub(super) const PATH: &str = "/api/backups/{id}";
pub(super) const VERIFY: &str = "/api/backups/{name}/verify";
pub(super) const RESTORE: &str = "/api/backups/{name}/restore";
static BACKUP: Semaphore = Semaphore::const_new(1);

pub(super) async fn create<S: Store>(
    State(core): State<MailCore<S>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    operation(core, &headers, move |core, session| {
        core.create_server_backup(session, &id)
    })
    .await
}

pub(super) async fn restore<S: Store>(
    State(core): State<MailCore<S>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    operation(core, &headers, move |core, session| {
        core.restore_server_backup(session, &name)
    })
    .await
}

pub(super) async fn verify<S: Store>(
    State(core): State<MailCore<S>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    operation(core, &headers, move |core, session| {
        core.verify_server_backup(session, &name)
    })
    .await
}

async fn operation<S: Store>(
    core: MailCore<S>,
    headers: &HeaderMap,
    run: impl FnOnce(&MailCore<S>, &rmail_core::SessionToken) -> rmail_core::Result<()> + Send + 'static,
) -> Api<StatusCode> {
    let session = token(headers)?;
    work(move || {
        rmail_core::require(core.is_server_admin(&session)?)?;
        let _permit = BACKUP
            .try_acquire()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
        run(&core, &session).map_err(|error| match error {
            rmail_core::Error::Integrity => ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "backup_verification_failed",
            ),
            error => error.into(),
        })?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub(super) async fn list<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    query: super::request::Pagination<String>,
) -> Api<axum::Json<rmail_core::DirectoryPage<String, String>>> {
    let session = token(&headers)?;
    let page = super::request::page(query)?;
    work(move || {
        Ok(axum::Json(core.server_backups(
            &session,
            &page.after,
            page.limit,
        )?))
    })
    .await
}

#[derive(serde::Serialize)]
pub(super) struct ScheduleView {
    schedule: Option<rmail_core::BackupSchedule>,
    managed_by_cli: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipient: Option<String>,
}

pub(super) async fn schedule<S: Store>(
    State(core): State<MailCore<S>>,
    axum::Extension(clients): axum::Extension<super::ClientListeners>,
    headers: HeaderMap,
) -> Api<axum::Json<ScheduleView>> {
    let session = token(&headers)?;
    work(move || {
        let stored = core.admin_backup_schedule(&session)?;
        Ok(axum::Json(ScheduleView {
            schedule: clients.cli_backup_schedule.or(stored),
            recipient: clients.scheduled_backup_recipient,
            managed_by_cli: clients.cli_backup_schedule.is_some(),
        }))
    })
    .await
}

pub(super) async fn set_schedule<S: Store>(
    State(core): State<MailCore<S>>,
    axum::Extension(clients): axum::Extension<super::ClientListeners>,
    headers: HeaderMap,
    data: super::Payload<Option<rmail_core::BackupSchedule>>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let schedule = super::payload(data)?;
    work(move || {
        if clients.cli_backup_schedule.is_some() {
            rmail_core::require(core.is_server_admin(&session)?)?;
            return Err(ApiError(StatusCode::CONFLICT, "backupScheduleCli"));
        }
        core.set_backup_schedule(&session, schedule)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
