use super::{
    Api, Payload, payload,
    request::{Pagination, page},
    token, work,
};
use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rmail_core::{AdminEvent, AuditFilter, DirectoryPage, MailCore, Store};

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route("/api/audit/search", post(search::<S>))
        .route("/api/audit/export", get(export::<S>))
}

async fn search<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    pagination: Pagination,
    data: Payload<AuditFilter>,
) -> Api<Json<DirectoryPage<AdminEvent>>> {
    let auth = token(&headers)?;
    let query = page(pagination)?;
    let filter = payload(data)?;
    work(move || {
        Ok(Json(core.audit_events(
            &auth,
            query.after,
            query.limit,
            filter,
        )?))
    })
    .await
}

async fn export<S: Store>(State(core): State<MailCore<S>>, headers: HeaderMap) -> Api<Response> {
    const BATCH: u16 = 100;
    let auth = token(&headers)?;
    let (core, auth, first) = work(move || {
        let first = core.audit_events(&auth, 0, BATCH, AuditFilter::default())?;
        Ok((core, auth, first))
    })
    .await?;
    // A page ends at an immutable event ID. New events cannot enter a running
    // download, and each subsequent page checks the session again.
    let stream = futures_util::stream::try_unfold(
        (core, auth, Some(first), None),
        |(core, auth, first, cursor)| async move {
            let (core, auth, batch) = if let Some(batch) = first {
                (core, auth, batch)
            } else if let Some(after) = cursor {
                work(move || {
                    let batch = core.audit_events(&auth, after, BATCH, AuditFilter::default())?;
                    Ok((core, auth, batch))
                })
                .await
                .map_err(|_| std::io::Error::other("Audit export interrupted"))?
            } else {
                return Ok::<_, std::io::Error>(None);
            };
            let mut bytes = Vec::new();
            for event in batch.items {
                serde_json::to_writer(&mut bytes, &event)?;
                bytes.push(b'\n')
            }
            Ok(Some((bytes, (core, auth, None, batch.next))))
        },
    );
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"rmail-audit.ndjson\"",
            ),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}
