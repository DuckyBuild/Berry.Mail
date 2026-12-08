use super::{Api, ApiError};
use axum::{
    extract::{Query, rejection::QueryRejection},
    http::StatusCode,
};
use rmail_core::Id;
use serde::Deserialize;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page<Cursor = Id> {
    #[serde(default)]
    pub after: Cursor,
    #[serde(default = "default_limit")]
    pub limit: u16,
}
pub(super) fn default_limit() -> u16 {
    50
}
pub(super) type Pagination<Cursor = Id> = Result<Query<Page<Cursor>>, QueryRejection>;
pub(super) fn page<T>(q: Result<Query<T>, QueryRejection>) -> Api<T> {
    q.map(|Query(p)| p)
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_page"))
}
pub(super) fn id(raw: &str, error: &'static str) -> Api<Id> {
    raw.parse::<Id>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or(ApiError(StatusCode::BAD_REQUEST, error))
}
