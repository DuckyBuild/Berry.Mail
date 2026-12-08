use super::{Api, Payload, payload, request::id, token, work};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use rmail_core::{Id, MailCore, Store};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct Target {
    account: Option<Id>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnabledTarget {
    account: Id,
}

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new().route(
        "/api/domains/{domain}/catch-all",
        get(read::<S>).put(enable::<S>).delete(disable::<S>),
    )
}
async fn read<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<Target>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    work(move || {
        Ok(Json(Target {
            account: core.catch_all(&session, domain)?,
        }))
    })
    .await
}
async fn enable<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<EnabledTarget>,
) -> Api<StatusCode> {
    update(core, raw, headers, Some(payload(data)?.account)).await
}
async fn disable<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    update(core, raw, headers, None).await
}
async fn update<S: Store>(
    core: MailCore<S>,
    raw: String,
    headers: HeaderMap,
    account: Option<Id>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    work(move || {
        core.set_catch_all(&session, domain, account)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
