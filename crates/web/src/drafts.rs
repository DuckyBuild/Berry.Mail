use super::{
    Api, ApiError, Payload, payload,
    request::{Pagination, id, page},
    token, work,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use rmail_core::{DirectoryPage, Draft, DraftContent, DraftSummary, Error, MailCore, Store};
use serde::Deserialize;

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route("/api/mail/senders", get(senders::<S>))
        .route("/api/mail/drafts", get(list::<S>).post(create::<S>))
        .route(
            "/api/mail/drafts/{draft}",
            get(read::<S>).put(update::<S>).delete(discard::<S>),
        )
        .route(
            "/api/mail/drafts/{draft}/send",
            axum::routing::post(send::<S>),
        )
        .route(
            "/api/mail/drafts/{draft}/attachments",
            axum::routing::post(attach::<S>),
        )
        .route(
            "/api/mail/drafts/{draft}/attachments/{file}",
            axum::routing::delete(detach::<S>),
        )
        .route(
            "/api/mail/drafts/{draft}/copy",
            axum::routing::post(copy::<S>),
        )
        .route("/api/mail/drafts/{draft}/original", get(original::<S>))
        .route("/api/mail/preview", axum::routing::post(preview::<S>))
        .route("/api/mail/compose", axum::routing::post(compose::<S>))
        .route(
            "/api/preferences/signature",
            get(signature::<S>).put(set_signature::<S>),
        )
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
}

async fn original<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
    query: Result<axum::extract::Query<Revision>, axum::extract::rejection::QueryRejection>,
) -> Api<impl axum::response::IntoResponse> {
    let session = token(&headers)?;
    let draft = id(&raw, "invalid_draft_id")?;
    let revision = query
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_input"))?
        .revision;
    let permit = super::mailbox::ATTACHMENT_DOWNLOADS
        .try_acquire()
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
    let file = work(move || {
        super::mailbox::full_download(
            core.draft_mime(&session, draft, revision)
                .map_err(draft_error)?,
        )
    })
    .await?;
    Ok(super::mailbox::download(
        file,
        "attachment; filename=draft.eml".into(),
        Some(permit),
    ))
}

async fn senders<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    query: Pagination<String>,
) -> Api<Json<rmail_core::SenderIdentities>> {
    let auth = token(&headers)?;
    let page = page(query)?;
    work(move || {
        Ok(Json(core.sender_identities(
            &auth,
            &page.after,
            page.limit,
        )?))
    })
    .await
}
async fn list<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    query: Pagination,
) -> Api<Json<DirectoryPage<DraftSummary>>> {
    let session = token(&headers)?;
    let page = page(query)?;
    work(move || Ok(Json(core.drafts(&session, page.after, page.limit)?))).await
}
async fn read<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
) -> Api<Json<Draft>> {
    let session = token(&headers)?;
    let draft = id(&raw, "invalid_draft_id")?;
    work(move || Ok(Json(core.draft(&session, draft)?))).await
}
async fn create<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<DraftContent>,
) -> Api<(StatusCode, Json<Draft>)> {
    let session = token(&headers)?;
    let content = payload(data)?;
    work(move || {
        Ok((
            StatusCode::CREATED,
            Json(core.save_draft(&session, None, content)?),
        ))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    revision: i64,
    content: DraftContent,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    revision: i64,
}

fn draft_error(e: Error) -> ApiError {
    if matches!(e, Error::Conflict) {
        ApiError(StatusCode::CONFLICT, "draft_conflict")
    } else {
        e.into()
    }
}
async fn update<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
    data: Payload<Update>,
) -> Api<Json<Draft>> {
    let session = token(&headers)?;
    let draft = id(&raw, "invalid_draft_id")?;
    let update = payload(data)?;
    work(move || {
        Ok(Json(
            core.save_draft(&session, Some((draft, update.revision)), update.content)
                .map_err(draft_error)?,
        ))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftCopy {
    content: DraftContent,
    attachments: Vec<rmail_core::Id>,
}

async fn copy<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
    data: Payload<DraftCopy>,
) -> Api<(StatusCode, Json<Draft>)> {
    let session = token(&headers)?;
    let source = id(&raw, "invalid_draft_id")?;
    let data = payload(data)?;
    work(move || {
        Ok((
            StatusCode::CREATED,
            Json(
                core.copy_draft(&session, source, data.content, data.attachments)
                    .map_err(draft_error)?,
            ),
        ))
    })
    .await
}

async fn discard<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
    data: Payload<Revision>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let draft = id(&raw, "invalid_draft_id")?;
    let revision = payload(data)?.revision;
    work(move || {
        core.discard_draft(&session, draft, revision)
            .map_err(draft_error)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn send<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
    data: Payload<Revision>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let draft = id(&raw, "invalid_draft_id")?;
    let revision = payload(data)?.revision;
    work(move || {
        core.send_draft(&session, draft, revision)
            .map_err(draft_error)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Markdown {
    markdown: String,
}

async fn preview<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<Markdown>,
) -> Api<Json<serde_json::Value>> {
    let session = token(&headers)?;
    let markdown = payload(data)?.markdown;
    work(move || {
        let (text, html) = core.preview_markdown(&session, &markdown)?;
        Ok(Json(serde_json::json!({"text":text,"html":html})))
    })
    .await
}

async fn compose<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<(StatusCode, Json<Draft>)> {
    let session = token(&headers)?;
    work(move || Ok((StatusCode::CREATED, Json(core.compose(&session)?)))).await
}
async fn signature<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<Json<serde_json::Value>> {
    let session = token(&headers)?;
    work(move || {
        Ok(Json(
            serde_json::json!({"markdown":core.signature(&session)?}),
        ))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignatureUpdate {
    previous: String,
    markdown: String,
}
async fn set_signature<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<SignatureUpdate>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let update = payload(data)?;
    work(move || {
        core.set_signature(&session, update.previous, update.markdown)
            .map_err(|e| match e {
                Error::Conflict => ApiError(StatusCode::CONFLICT, "signature_conflict"),
                other => other.into(),
            })?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    revision: i64,
    name: String,
}

async fn attach<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
    query: Result<axum::extract::Query<Upload>, axum::extract::rejection::QueryRejection>,
    request: axum::extract::Request,
) -> Api<Json<Draft>> {
    let session = token(&headers)?;
    let draft = id(&raw, "invalid_draft_id")?;
    let axum::extract::Query(upload) =
        query.map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_input"))?;
    let check = core.clone();
    let session = work(move || {
        if check.draft(&session, draft)?.revision != upload.revision {
            return Err(draft_error(Error::Conflict));
        }
        Ok(session)
    })
    .await?;
    static UPLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let _permit = UPLOADS
        .try_acquire()
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
    let body = axum::body::to_bytes(request.into_body(), rmail_core::MAX_ATTACHMENT_BYTES)
        .await
        .map_err(|_| ApiError(StatusCode::PAYLOAD_TOO_LARGE, "size_limit"))?;
    work(move || {
        Ok(Json(
            core.attach_file(&session, draft, upload.revision, upload.name, body.to_vec())
                .map_err(draft_error)?,
        ))
    })
    .await
}

async fn detach<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path((raw, file)): Path<(String, String)>,
    data: Payload<Revision>,
) -> Api<Json<Draft>> {
    let session = token(&headers)?;
    let draft = id(&raw, "invalid_draft_id")?;
    let attachment = id(&file, "invalid_attachment_id")?;
    let revision = payload(data)?.revision;
    work(move || {
        Ok(Json(
            core.detach_file(&session, draft, revision, attachment)
                .map_err(draft_error)?,
        ))
    })
    .await
}
