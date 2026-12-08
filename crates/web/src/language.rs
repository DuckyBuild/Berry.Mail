use super::{Api, ApiError, Payload, payload, token, work};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    routing::{get, put},
};
use rmail_core::{MailCore, Store};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(RustEmbed)]
#[folder = "../../frontend/src/locales/"]
struct Locales;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    locale: String,
}

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route("/locales/{resource}", get(resource))
        .route(
            "/api/preferences/language",
            get(personal::<S>)
                .put(set_personal::<S>)
                .delete(reset_personal::<S>),
        )
        .route("/api/settings/language", put(set_default::<S>))
}
async fn resource(
    Path(name): Path<String>,
) -> Api<([(header::HeaderName, &'static str); 1], Vec<u8>)> {
    let data = Locales::get(&name).ok_or(ApiError(StatusCode::NOT_FOUND, "not_found"))?;
    Ok((
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        data.data.into_owned(),
    ))
}
pub(super) fn supported(locale: &str) -> Api<()> {
    if !locale.contains('/') && Locales::get(&format!("{locale}.json")).is_some() {
        Ok(())
    } else {
        Err(ApiError(StatusCode::BAD_REQUEST, "unsupported_locale"))
    }
}
async fn personal<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<Json<Value>> {
    let auth = token(&headers)?;
    work(move || Ok(Json(json!({"locale":core.preferred_locale(&auth)?})))).await
}
async fn set_personal<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<Preference>,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let p = payload(data)?;
    supported(&p.locale)?;
    work(move || {
        core.set_preferred_locale(&auth, Some(&p.locale))?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn reset_personal<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    work(move || {
        core.set_preferred_locale(&auth, None)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn set_default<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<Preference>,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let p = payload(data)?;
    supported(&p.locale)?;
    work(move || {
        core.set_server_locale(&auth, &p.locale)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
