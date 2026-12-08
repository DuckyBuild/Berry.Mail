use super::{
    Api, Payload, payload,
    request::{default_limit, id, page},
    token, work,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use rmail_core::{DirectoryPage, Id, MailCore, QueueCounts, QueueEntry, QueuePolicy, Store};

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route("/api/queue/policy", get(policy::<S>).put(set_policy::<S>))
        .route("/api/queue", get(entries::<S>))
        .route("/api/queue/counts", get(counts::<S>))
        .route("/api/queue/{entry}/retry", post(retry::<S>))
        .route("/api/queue/{entry}/cancel", post(cancel::<S>))
}

async fn policy<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<Json<QueuePolicy>> {
    let session = token(&headers)?;
    work(move || Ok(Json(core.queue_policy(&session)?))).await
}
async fn set_policy<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<QueuePolicy>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let policy = payload(data)?;
    work(move || {
        core.set_queue_policy(&session, policy)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueQuery {
    #[serde(default)]
    after: rmail_core::Id,
    #[serde(default = "default_limit")]
    limit: u16,
    state: Option<String>,
    recipient: Option<String>,
    domain: Option<Id>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CountsQuery {
    recipient: Option<String>,
    domain: Option<Id>,
}

async fn entries<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    query: Result<Query<QueueQuery>, QueryRejection>,
) -> Api<Json<DirectoryPage<QueueEntry>>> {
    let session = token(&headers)?;
    let page = page(query)?;
    work(move || {
        Ok(Json(core.filtered_queue_page(
            &session,
            page.after,
            page.limit,
            page.state,
            page.recipient,
            page.domain,
        )?))
    })
    .await
}

async fn counts<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    query: Result<Query<CountsQuery>, QueryRejection>,
) -> Api<Json<QueueCounts>> {
    let session = token(&headers)?;
    let query = page(query)?;
    work(move || {
        Ok(Json(core.queue_counts(
            &session,
            query.recipient,
            query.domain,
        )?))
    })
    .await
}

async fn retry<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let entry = id(&raw, "invalid_queue_id")?;
    work(move || {
        core.retry_delivery(&session, entry)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn cancel<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let entry = id(&raw, "invalid_queue_id")?;
    work(move || {
        core.cancel_delivery(&session, entry)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
