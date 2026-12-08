use super::{
    Api, Payload, payload,
    request::{Pagination, id, page},
    token, work,
};
use axum::{
    Json, Router,
    extract::{MatchedPath, Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use rmail_core::{DirectoryPage, MailCore, RuleScope, SenderRule, Store};
use serde::Deserialize;

const SERVER_RULES: &str = "/api/system/sender-rules";

fn scope(route: MatchedPath, path: Option<Path<String>>) -> Api<RuleScope> {
    if route.as_str() == SERVER_RULES {
        Ok(RuleScope::Server)
    } else {
        Ok(path
            .map(|Path(raw)| id(&raw, "invalid_domain_id"))
            .transpose()?
            .into())
    }
}

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route(
            "/api/system/content-threshold",
            get(threshold::<S>).put(set_threshold::<S>),
        )
        .route(
            "/api/domains/{domain}/content-threshold",
            get(threshold_override::<S>).put(set_threshold_override::<S>),
        )
        .route(
            "/api/mail/content-threshold",
            get(threshold_override::<S>).put(set_threshold_override::<S>),
        )
        .route(
            SERVER_RULES,
            get(list::<S>).put(save::<S>).delete(remove::<S>),
        )
        .route(
            "/api/mail/sender-rules",
            get(list::<S>).put(save::<S>).delete(remove::<S>),
        )
        .route(
            "/api/domains/{domain}/sender-rules",
            get(list::<S>).put(save::<S>).delete(remove::<S>),
        )
}
async fn threshold<S: Store>(State(core): State<MailCore<S>>, headers: HeaderMap) -> Api<Json<u8>> {
    let session = token(&headers)?;
    work(move || Ok(Json(core.content_threshold(&session)?))).await
}

async fn set_threshold<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<u8>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let value = payload(data)?;
    work(move || {
        core.set_content_threshold(&session, value)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn threshold_override<S: Store>(
    State(core): State<MailCore<S>>,
    path: Option<Path<String>>,
    headers: HeaderMap,
) -> Api<Json<Option<u8>>> {
    let session = token(&headers)?;
    let domain = path
        .map(|Path(raw)| id(&raw, "invalid_domain_id"))
        .transpose()?;
    work(move || Ok(Json(core.threshold_override(&session, domain)?))).await
}

async fn set_threshold_override<S: Store>(
    State(core): State<MailCore<S>>,
    path: Option<Path<String>>,
    headers: HeaderMap,
    data: Payload<Option<u8>>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let domain = path
        .map(|Path(raw)| id(&raw, "invalid_domain_id"))
        .transpose()?;
    let value = payload(data)?;
    work(move || {
        core.update_threshold_override(&session, domain, value)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn list<S: Store>(
    State(core): State<MailCore<S>>,
    route: MatchedPath,
    path: Option<Path<String>>,
    headers: HeaderMap,
    query: Pagination<String>,
) -> Api<Json<DirectoryPage<SenderRule, String>>> {
    let session = token(&headers)?;
    let scope = scope(route, path)?;
    let page = page(query)?;
    work(move || {
        Ok(Json(core.sender_rules(
            &session,
            scope,
            &page.after,
            page.limit,
        )?))
    })
    .await
}
async fn save<S: Store>(
    State(core): State<MailCore<S>>,
    route: MatchedPath,
    path: Option<Path<String>>,
    headers: HeaderMap,
    data: Payload<SenderRule>,
) -> Api<StatusCode> {
    let rule = payload(data)?;
    update(core, route, path, headers, rule.sender, Some(rule.spam)).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    sender: String,
}
async fn remove<S: Store>(
    State(core): State<MailCore<S>>,
    route: MatchedPath,
    path: Option<Path<String>>,
    headers: HeaderMap,
    data: Payload<Remove>,
) -> Api<StatusCode> {
    update(core, route, path, headers, payload(data)?.sender, None).await
}
async fn update<S: Store>(
    core: MailCore<S>,
    route: MatchedPath,
    path: Option<Path<String>>,
    headers: HeaderMap,
    sender: String,
    spam: Option<bool>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let scope = scope(route, path)?;
    work(move || {
        core.update_sender_rule(&session, scope, &sender, spam)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
