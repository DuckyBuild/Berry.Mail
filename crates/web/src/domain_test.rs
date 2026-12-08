//! Run a round-trip check using the mailbox owner's credentials and ordinary mail path.
use super::{Api, ApiError, Login, Payload, SignInError, payload, request::id, token, work};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use rmail_core::{
    DraftContent, Error, MailCore, MessageSearch, SessionSource, SessionToken, Store,
};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TestMail {
    address: String,
    password: String,
    code: Option<String>,
    recipient: String,
    // A supplied marker checks for a reply. Only the server generates new markers.
    marker: Option<String>,
}
#[derive(Serialize)]
struct ResultView {
    marker: String,
    received: bool,
}

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new().route("/api/domains/{domain}/mail-test", post(run::<S>))
}

async fn run<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    data: Payload<TestMail>,
) -> Api<Json<ResultView>> {
    let admin = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let input = payload(data)?;
    work(move || {
        rmail_core::require(core.is_server_admin(&admin)?)?;
        let plan = core.dns_plan(&admin, domain)?;
        let address = rmail_core::normalize_recipient(input.address.trim())?;
        let recipient = rmail_core::normalize_recipient(input.recipient.trim())?;
        if !plan.active
            || address.rsplit_once('@').map(|(_, d)| d) != Some(plan.domain.as_str())
            || recipient.rsplit_once('@').map(|(_, d)| d) == Some(plan.domain.as_str())
        {
            return Err(Error::Invalid.into());
        }
        let mut guard = Login::new(&core, None);
        guard
            .sign_in_with_code(
                &address,
                &input.password,
                peer.ip(),
                SessionSource::Web,
                input.code.as_deref(),
            )
            .map_err(|e| match e {
                SignInError::Invalid => ApiError(StatusCode::FORBIDDEN, "invalid_credentials"),
                SignInError::FactorRequired => Error::FactorRequired.into(),
                SignInError::Busy => ApiError(StatusCode::TOO_MANY_REQUESTS, "login_throttled"),
            })?;
        let session = guard.token.as_ref().ok_or(Error::Denied)?;
        if let Some(marker) = input.marker {
            if marker.len() != 32 || !marker.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::Invalid.into());
            }
            let folder = core
                .find_own_folder(session, "Inbox")?
                .ok_or(Error::Missing)?;
            let matches = core.filtered_messages(
                session,
                folder.id,
                0,
                25,
                MessageSearch {
                    query: marker.clone(),
                    sender: recipient.clone(),
                    ..Default::default()
                },
            )?;
            let received = matches.items.iter().any(|item| {
                item.from_address
                    .as_ref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&recipient))
                    && item.subject.as_ref().is_some_and(|s| s.contains(&marker))
            });
            return Ok(Json(ResultView { marker, received }));
        }
        let marker = SessionToken::generate().bearer()[..32].to_owned();
        let draft = core.save_draft(
            session,
            None,
            DraftContent {
                from: address,
                to: recipient,
                subject: format!("Blueberry Mail delivery test {marker}"),
                markdown:
                    "Please reply to this message and keep its subject to confirm inbound delivery."
                        .into(),
                plain_text: true,
                ..Default::default()
            },
        )?;
        core.send_draft(session, draft.id, draft.revision)?;
        Ok(Json(ResultView {
            marker,
            received: false,
        }))
    })
    .await
}
