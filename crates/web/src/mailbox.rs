use super::{
    Api, ApiError, Payload, payload,
    request::{Pagination, id, page},
    token, work,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use futures_util::StreamExt;
use std::io::Read;
use tokio::io::AsyncReadExt;
use tokio::sync::{Semaphore, SemaphorePermit};

// A slow download retains its decoded temporary file until the HTTP body drops.
pub(super) static ATTACHMENT_DOWNLOADS: Semaphore = Semaphore::const_new(4);

use rmail_core::{DirectoryPage, FlagChange, FolderSummary, MailCore, MessageSummary, Store};

#[derive(Clone, Copy)]
enum Filing {
    Trash,
    Archive,
}

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route(
            "/api/mail/folders",
            get(folders::<S>).post(create_folder::<S>),
        )
        .route(
            "/api/mail/folders/{folder}",
            put(rename_folder::<S>).delete(retire_folder::<S>),
        )
        .route("/api/mail/folders/{folder}/messages", get(messages::<S>))
        .route(
            "/api/mail/folders/{folder}/messages/search",
            post(search::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}",
            get(preview::<S>).delete(delete_trashed::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/image-view",
            get(image_view::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/draft-copy",
            post(copy_imap_draft::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/forward",
            post(forward::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/reply",
            post(reply::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/classification",
            post(classify::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/trash",
            post(file_message::<S>).layer(axum::Extension(Filing::Trash)),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/archive",
            post(file_message::<S>).layer(axum::Extension(Filing::Archive)),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/transfer",
            post(transfer::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/attachments",
            get(attachments::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/attachments/{part}",
            get(attachment::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/original",
            get(original::<S>),
        )
        .route(
            "/api/mail/folders/{folder}/messages/{uid}/flags",
            put(set_flag::<S>),
        )
}

async fn folders<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<Json<Vec<FolderSummary>>> {
    let session = token(&headers)?;
    work(move || Ok(Json(core.folders(&session)?))).await
}

async fn messages<S: Store>(
    State(core): State<MailCore<S>>,
    Path(folder): Path<String>,
    headers: HeaderMap,
    query: Pagination<u32>,
) -> Api<Json<DirectoryPage<MessageSummary, u32>>> {
    let session = token(&headers)?;
    let folder = id(&folder, "invalid_folder_id")?;
    let page = page(query)?;
    work(move || {
        Ok(Json(
            core.message_list(&session, folder, page.after, page.limit)?,
        ))
    })
    .await
}

async fn search<S: Store>(
    State(core): State<MailCore<S>>,
    Path(folder): Path<String>,
    headers: HeaderMap,
    pagination: Pagination<u32>,
    data: Payload<rmail_core::MessageSearch>,
) -> Api<Json<DirectoryPage<MessageSummary, u32>>> {
    let session = token(&headers)?;
    let folder = id(&folder, "invalid_folder_id")?;
    let page = page(pagination)?;
    let request = payload(data)?;
    work(move || {
        Ok(Json(core.filtered_messages(
            &session, folder, page.after, page.limit, request,
        )?))
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Flag {
    Read,
    Flagged,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FlagUpdate {
    flag: Flag,
    enabled: bool,
}

async fn set_flag<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
    data: Payload<FlagUpdate>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    let flag = payload(data)?;
    let bits = match flag.flag {
        Flag::Read => 1,
        Flag::Flagged => 4,
    };
    work(move || {
        core.change_flags(
            &session,
            folder,
            uid,
            if flag.enabled {
                FlagChange::Add(bits)
            } else {
                FlagChange::Remove(bits)
            },
        )?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

fn message_id(folder: &str, uid: &str) -> Api<(rmail_core::Id, u32)> {
    let folder = id(folder, "invalid_folder_id")?;
    let uid = uid
        .parse::<u32>()
        .ok()
        .filter(|u| *u > 0)
        .ok_or(ApiError(StatusCode::BAD_REQUEST, "invalid_uid"))?;
    Ok((folder, uid))
}

async fn original<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<impl IntoResponse> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    let file = work(move || full_download(core.open(&session, folder, uid)?)).await?;
    Ok(download(
        file,
        "attachment; filename=message.eml".into(),
        None,
    ))
}

async fn attachments<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<Json<Vec<rmail_core::Attachment>>> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    work(move || Ok(Json(core.attachments(&session, folder, uid)?))).await
}

async fn attachment<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid, part)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Api<impl IntoResponse> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    let part = part.parse().map_err(|_| rmail_core::Error::Invalid)?;
    let permit = ATTACHMENT_DOWNLOADS
        .try_acquire()
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
    let ((name, file), permit) =
        work(move || Ok((core.attachment_reader(&session, folder, uid, part)?, permit))).await?;
    let encoded = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC);
    Ok(download(
        file,
        format!("attachment; filename=attachment.bin; filename*=UTF-8''{encoded}"),
        Some(permit),
    ))
}

pub(super) fn full_download(file: std::fs::File) -> Api<std::io::Take<std::fs::File>> {
    let size = file
        .metadata()
        .map_err(|_| rmail_core::Error::Storage)?
        .len();
    Ok(file.take(size))
}

pub(super) fn download(
    file: std::io::Take<std::fs::File>,
    disposition: String,
    permit: Option<SemaphorePermit<'static>>,
) -> impl IntoResponse {
    let size = file.limit();
    let file = tokio::fs::File::from_std(file.into_inner()).take(size);
    let stream = tokio_util::io::ReaderStream::new(file);
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CONTENT_LENGTH, size.to_string()),
            (
                header::CONTENT_SECURITY_POLICY,
                "sandbox; default-src 'none'".to_owned(),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        Body::from_stream(stream.inspect(move |_| {
            let _ = &permit;
        })),
    )
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FolderName {
    name: String,
}

async fn create_folder<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<FolderName>,
) -> Api<impl IntoResponse> {
    let session = token(&headers)?;
    let name = payload(data)?.name;
    work(move || {
        let account = core.own_account(&session)?;
        let id = core.create_folder(&session, account, &name)?;
        Ok((StatusCode::CREATED, Json(serde_json::json!({"id":id}))))
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FolderRename {
    previous: String,
    name: String,
}

async fn rename_folder<S: Store>(
    State(core): State<MailCore<S>>,
    Path(folder): Path<String>,
    headers: HeaderMap,
    data: Payload<FolderRename>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let folder = id(&folder, "invalid_folder_id")?;
    let change = payload(data)?;
    work(move || {
        core.rename_custom_folder(&session, folder, &change.previous, &change.name)
            .map_err(|e| match e {
                rmail_core::Error::Conflict => {
                    ApiError(StatusCode::CONFLICT, "folder_rename_conflict")
                }
                other => other.into(),
            })?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn retire_folder<S: Store>(
    State(core): State<MailCore<S>>,
    Path(folder): Path<String>,
    headers: HeaderMap,
    data: Payload<FolderName>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let folder = id(&folder, "invalid_folder_id")?;
    let expected = payload(data)?.name;
    work(move || {
        core.retire_custom_folder(&session, folder, &expected)
            .map_err(|e| match e {
                rmail_core::Error::Conflict => {
                    ApiError(StatusCode::CONFLICT, "folder_delete_conflict")
                }
                other => other.into(),
            })?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TransferRequest {
    destination: rmail_core::Id,
    operation: rmail_core::Transfer,
}

async fn transfer<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
    data: Payload<TransferRequest>,
) -> Api<Json<rmail_core::UidMapping>> {
    let session = token(&headers)?;
    let (source, uid) = message_id(&folder, &uid)?;
    let request = payload(data)?;
    if request.destination <= 0 || request.destination == source {
        return Err(rmail_core::Error::Invalid.into());
    }
    work(move || {
        let mut mappings = core.transfer(
            &session,
            source,
            request.destination,
            vec![uid],
            request.operation,
        )?;
        Ok(Json(mappings.pop().ok_or(rmail_core::Error::Missing)?))
    })
    .await
}

async fn delete_trashed<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    work(move || {
        core.delete_trashed_message(&session, folder, uid)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyRequest {
    all: bool,
}

async fn copy_imap_draft<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<(StatusCode, Json<rmail_core::Draft>)> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    work(move || {
        Ok((
            StatusCode::CREATED,
            Json(core.copy_imap_draft(&session, folder, uid)?),
        ))
    })
    .await
}

async fn reply<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
    data: Payload<ReplyRequest>,
) -> Api<(StatusCode, Json<rmail_core::Draft>)> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    let all = payload(data)?.all;
    work(move || {
        Ok((
            StatusCode::CREATED,
            Json(core.reply(&session, folder, uid, all)?),
        ))
    })
    .await
}

#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ForwardOptions {
    #[serde(default)]
    attachments: bool,
}
async fn forward<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
    query: Result<axum::extract::Query<ForwardOptions>, axum::extract::rejection::QueryRejection>,
) -> Api<(StatusCode, Json<rmail_core::Draft>)> {
    let session = token(&headers)?;
    let options = query
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_input"))?
        .0;
    let (folder, uid) = message_id(&folder, &uid)?;
    work(move || {
        Ok((
            StatusCode::CREATED,
            Json(core.forward(&session, folder, uid, options.attachments)?),
        ))
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Classification {
    spam: bool,
}
async fn classify<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
    data: Payload<Classification>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    let spam = payload(data)?.spam;
    work(move || {
        core.classify_message(&session, folder, uid, spam)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn file_message<S: Store>(
    axum::Extension(filing): axum::Extension<Filing>,
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    work(move || {
        match filing {
            Filing::Trash => core.trash_message(&session, folder, uid)?,
            Filing::Archive => core.archive_message(&session, folder, uid)?,
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn preview<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<Json<rmail_core::MessagePreview>> {
    let session = token(&headers)?;
    let (folder, uid) = message_id(&folder, &uid)?;
    work(move || Ok(Json(core.message_preview(&session, folder, uid)?))).await
}

async fn image_view<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<Response> {
    let session = token(&headers)?;
    if headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) != Some("same-origin")
        || headers.get("sec-fetch-dest").and_then(|v| v.to_str().ok()) != Some("iframe")
    {
        return Err(ApiError(StatusCode::FORBIDDEN, "origin_denied"));
    }
    let (folder, uid) = message_id(&folder, &uid)?;
    let html = work(move || Ok(core.message_with_images(&session, folder, uid)?)).await?;
    let nonce = rmail_core::SessionToken::generate();
    let nonce = nonce.bearer();
    let policy = format!("sandbox allow-scripts; default-src 'none'; script-src 'nonce-{nonce}'; style-src 'self'; img-src https:; form-action 'none'; base-uri 'none'; frame-ancestors 'self'");
    let document = format!(r#"<meta name="color-scheme" content="light dark"><link rel="stylesheet" href="/assets/mail-frame.css"><main>{html}</main><script nonce="{nonce}" src="/assets/mail-frame-size.js"></script>"#);
    Ok(([
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CONTENT_SECURITY_POLICY, policy.as_str()),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::HeaderName::from_static("cross-origin-embedder-policy"), "credentialless"),
    ], document).into_response())
}
