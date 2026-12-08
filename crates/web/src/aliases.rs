use super::{
    Api, Payload, payload,
    request::{Pagination, id, page},
    token, work,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get},
};
use rmail_core::{AliasSummary, DirectoryPage, Id, MailCore, Store};
use serde::Deserialize;

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route(
            "/api/domains/{domain}/aliases",
            get(list::<S>).post(create::<S>),
        )
        .route("/api/domains/{domain}/aliases/{local}", delete(remove::<S>))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewAlias {
    local: String,
    account: Id,
}

async fn list<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    query: Pagination<String>,
) -> Api<Json<DirectoryPage<AliasSummary, String>>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let page = page(query)?;
    work(move || {
        Ok(Json(core.domain_aliases(
            &session,
            domain,
            &page.after,
            page.limit,
        )?))
    })
    .await
}

async fn create<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<NewAlias>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let alias = payload(data)?;
    work(move || {
        core.create_alias(&session, domain, &alias.local, alias.account)?;
        Ok(StatusCode::CREATED)
    })
    .await
}

async fn remove<S: Store>(
    State(core): State<MailCore<S>>,
    Path((raw, local)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    work(move || {
        core.remove_alias(&session, domain, &local)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
