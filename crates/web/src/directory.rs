use super::request::{Pagination, id, page};
use super::{Api, Payload, payload, token, work};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch, put},
};
use rmail_core::{AccountSummary, DirectoryPage, DomainSummary, MailCore, QuotaTarget, Store};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route(
            "/api/domain-favicon/{name}",
            get(super::favicon::preview::<S>),
        )
        .route(
            "/api/domains/{domain}/favicon",
            get(super::favicon::saved::<S>),
        )
        .route(
            "/api/admin/mailbox/{folder}/{uid}/preview",
            get(admin_preview::<S>),
        )
        .route(
            "/api/admin/mailbox/{folder}/{uid}/reply-target",
            get(admin_reply_target::<S>),
        )
        .route(
            "/api/admin/mailbox/{folder}/{uid}/remove",
            axum::routing::post(admin_remove::<S>),
        )
        .route(
            "/api/admin/mailbox/compose",
            axum::routing::post(admin_send::<S>),
        )
        .route(
            "/api/admin/mailbox/{folder}/{uid}/restore",
            axum::routing::post(admin_restore::<S>),
        )
        .route("/api/admin/mailbox", get(admin_mailbox::<S>))
        .route("/api/domains", get(domains::<S>).post(domain::<S>))
        .route(
            "/api/domains/{domain}/forwarding-usage",
            get(monthly_forwarding::<S>),
        )
        .route("/api/domains/{domain}/traffic", get(domain_traffic::<S>))
        .route(
            "/api/domains/{domain}",
            patch(domain_state::<S>).delete(delete_domain::<S>),
        )
        .route(
            "/api/domains/{domain}/accounts",
            get(accounts::<S>).post(account::<S>),
        )
        .route(
            "/api/domains/{domain}/administrators",
            get(administrators::<S>).post(grant_by_address::<S>),
        )
        .route(
            "/api/domains/{domain}/quota",
            get(read_domain_quota::<S>).put(domain_quota::<S>),
        )
        .route(
            "/api/accounts/{account}/quota",
            get(read_account_quota::<S>).put(account_quota::<S>),
        )
        .route(
            "/api/accounts/{account}/deletion-preview",
            get(account_deletion_preview::<S>),
        )
        .route(
            "/api/accounts/{account}",
            patch(account_state::<S>).delete(delete_account::<S>),
        )
        .route(
            "/api/accounts/{account}/password",
            put(reset_account_password::<S>),
        )
        .route(
            "/api/domains/{domain}/administrators/{account}",
            put(grant::<S>).delete(revoke::<S>),
        )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ComposeMail {
    account: rmail_core::Id,
    to: String,
    subject: String,
    markdown: String,
    html: Option<String>,
}
async fn admin_send<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<ComposeMail>,
) -> Api<StatusCode> {
    let admin = token(&headers)?;
    let mail = payload(data)?;
    work(move || {
        core.admin_send_markdown(
            &admin,
            mail.account,
            mail.to,
            mail.subject,
            mail.markdown,
            mail.html,
        )?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn admin_reply_target<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(rmail_core::Id, u32)>,
    headers: HeaderMap,
) -> Api<Json<Value>> {
    let admin = token(&headers)?;
    work(move || {
        let (to, subject) = core.admin_reply_target(&admin, folder, uid)?;
        Ok(Json(json!({"to":to,"subject":subject})))
    })
    .await
}
#[derive(Deserialize)]
struct RemoveMail {
    permanent: bool,
}
async fn admin_remove<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(rmail_core::Id, u32)>,
    headers: HeaderMap,
    data: Payload<RemoveMail>,
) -> Api<StatusCode> {
    let admin = token(&headers)?;
    let request = payload(data)?;
    work(move || {
        core.admin_remove_message(&admin, folder, uid, request.permanent)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn admin_restore<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(rmail_core::Id, u32)>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    let admin = token(&headers)?;
    work(move || {
        core.admin_restore_message(&admin, folder, uid)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn admin_preview<S: Store>(
    State(core): State<MailCore<S>>,
    Path((folder, uid)): Path<(rmail_core::Id, u32)>,
    headers: HeaderMap,
) -> Api<Json<rmail_core::MessagePreview>> {
    let admin = token(&headers)?;
    work(move || Ok(Json(core.admin_message_preview(&admin, folder, uid)?))).await
}

#[derive(Deserialize)]
struct MailFilter {
    domain: Option<rmail_core::Id>,
    folder: String,
    #[serde(default)]
    offset: u32,
}
async fn admin_mailbox<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    query: Result<axum::extract::Query<MailFilter>, axum::extract::rejection::QueryRejection>,
) -> Api<Json<Value>> {
    let auth = token(&headers)?;
    let filter = page(query)?;
    work(move || {
        let mut items =
            core.admin_mail_entries(&auth, filter.domain, filter.folder, filter.offset)?;
        let page_size = rmail_core::AdminMailEntry::PAGE_SIZE;
        let more = items.len() > page_size;
        items.truncate(page_size);
        Ok(Json(
            json!({"items":items,"more":more,"page_size":page_size}),
        ))
    })
    .await
}
async fn domains<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    q: Pagination,
) -> Api<Json<DirectoryPage<DomainSummary>>> {
    let auth = token(&headers)?;
    let page = page(q)?;
    work(move || Ok(Json(core.managed_domains(&auth, page.after, page.limit)?))).await
}
async fn monthly_forwarding<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<Vec<rmail_core::MonthlyForwarding>>> {
    let auth = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    work(move || Ok(Json(core.monthly_forwarding(&auth, domain)?))).await
}
async fn domain_traffic<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<Vec<rmail_core::DailyTraffic>>> {
    let auth = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    work(move || Ok(Json(core.domain_traffic(&auth, domain)?))).await
}
async fn accounts<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    q: Pagination,
) -> Api<Json<DirectoryPage<AccountSummary>>> {
    let auth = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let page = page(q)?;
    work(move || {
        Ok(Json(
            core.domain_accounts(&auth, domain, page.after, page.limit)?,
        ))
    })
    .await
}
async fn read_domain_quota<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<Value>> {
    read_quota(
        core,
        headers,
        QuotaTarget::Domain(id(&raw, "invalid_domain_id")?),
    )
    .await
}
async fn read_account_quota<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<Value>> {
    read_quota(
        core,
        headers,
        QuotaTarget::Account(id(&raw, "invalid_account_id")?),
    )
    .await
}
async fn read_quota<S: Store>(
    core: MailCore<S>,
    headers: HeaderMap,
    target: QuotaTarget,
) -> Api<Json<Value>> {
    let session = token(&headers)?;
    work(move||{
        let usage=core.quota_usage(&session,target)?;
        Ok(Json(json!({"quota":usage.quota.to_string(),"used":usage.used.to_string(),"daily_limit":usage.daily_limit.to_string(),"sent_today":usage.sent_today.to_string()})))
    }).await
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Limit {
    Integer(i64),
    Decimal(String),
}
impl Limit {
    fn value(self) -> Result<i64, rmail_core::Error> {
        match self {
            Self::Integer(v) => Ok(v),
            Self::Decimal(s) if s.bytes().all(|c| c.is_ascii_digit()) => {
                s.parse().map_err(|_| rmail_core::Error::Invalid)
            }
            _ => Err(rmail_core::Error::Invalid),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Quota {
    quota: Option<Limit>,
    daily_limit: Option<Limit>,
}
async fn domain_quota<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<Quota>,
) -> Api<StatusCode> {
    set_quota(
        core,
        headers,
        QuotaTarget::Domain(id(&raw, "invalid_domain_id")?),
        data,
    )
    .await
}
async fn account_quota<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<Quota>,
) -> Api<StatusCode> {
    set_quota(
        core,
        headers,
        QuotaTarget::Account(id(&raw, "invalid_account_id")?),
        data,
    )
    .await
}
async fn set_quota<S: Store>(
    core: MailCore<S>,
    headers: HeaderMap,
    target: QuotaTarget,
    data: Payload<Quota>,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let limits = payload(data)?;
    work(move || {
        core.set_quota(
            &auth,
            target,
            limits.quota.map(Limit::value).transpose()?,
            limits.daily_limit.map(Limit::value).transpose()?,
        )?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordReset {
    new_password: String,
}

async fn reset_account_password<S: Store>(
    State(core): State<MailCore<S>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<PasswordReset>,
) -> Api<StatusCode> {
    let session = token(&headers)?;
    let account = id(&raw, "invalid_account_id")?;
    let reset = payload(data)?;
    work(move || {
        let actor = rmail_net::password_attempt(peer.ip(), || {
            core.reset_account_password(&session, account, &reset.new_password)
        }).map_err(|error| match error {
            rmail_net::PasswordAttemptError::Throttled => super::ApiError(StatusCode::TOO_MANY_REQUESTS,"login_throttled"),
            rmail_net::PasswordAttemptError::Core(other) => other.into(),
        })?;
        tracing::info!(target: "rmail.audit", actor, account, "Administrator reset mail account password");
        Ok(StatusCode::NO_CONTENT)
    }).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Activation {
    active: bool,
}
async fn domain_state<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<Activation>,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let active = payload(data)?.active;
    work(move || {
        core.set_domain_active(&auth, domain, active)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn account_deletion_preview<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<rmail_core::AccountDeletionPreview>> {
    let auth = token(&headers)?;
    let account = id(&raw, "invalid_account_id")?;
    work(move || Ok(Json(core.account_deletion_preview(&auth, account)?))).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteDomain {
    name: String,
    membership: Option<String>,
}

async fn delete_domain<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<DeleteDomain>,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let confirmation = payload(data)?;
    work(move || {
        core.delete_domain_if_unchanged(
            &auth,
            domain,
            &confirmation.name,
            confirmation.membership,
        )?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteAccount {
    address: String,
}

async fn delete_account<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<DeleteAccount>,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let account = id(&raw, "invalid_account_id")?;
    let confirmation = payload(data)?.address;
    work(move || {
        core.delete_account(&auth, account, &confirmation)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn account_state<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<Activation>,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let account = id(&raw, "invalid_account_id")?;
    let active = payload(data)?.active;
    work(move || {
        core.set_account_active(&auth, account, active)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn administrators<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    q: Pagination,
) -> Api<Json<DirectoryPage<rmail_core::Administrator>>> {
    let auth = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let page = page(q)?;
    work(move || {
        Ok(Json(core.domain_administrators(
            &auth, domain, page.after, page.limit,
        )?))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantAddress {
    address: String,
}
async fn grant_by_address<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    data: Payload<GrantAddress>,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let address = payload(data)?.address;
    work(move || {
        core.grant_domain_admin_by_address(&auth, domain, &address)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn grant<S: Store>(
    State(core): State<MailCore<S>>,
    Path((d, a)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let domain = id(&d, "invalid_domain_id")?;
    let account = id(&a, "invalid_account_id")?;
    work(move || {
        core.grant_domain_admin(&auth, domain, account)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
async fn revoke<S: Store>(
    State(core): State<MailCore<S>>,
    Path((d, a)): Path<(String, String)>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    let auth = token(&headers)?;
    let domain = id(&d, "invalid_domain_id")?;
    let account = id(&a, "invalid_account_id")?;
    work(move || {
        core.revoke_domain_admin(&auth, domain, account)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Domain {
    name: String,
    #[serde(default)]
    quota: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    local: String,
    password: String,
    #[serde(default)]
    quota: i64,
}
async fn domain<S: Store>(
    State(core): State<MailCore<S>>,
    headers: HeaderMap,
    data: Payload<Domain>,
) -> Api<(StatusCode, Json<Value>)> {
    let token = token(&headers)?;
    let d = payload(data)?;
    work(move || {
        Ok((
            StatusCode::CREATED,
            Json(json!({"id":core.create_domain(&token,&d.name,d.quota)?})),
        ))
    })
    .await
}
async fn account<S: Store>(
    State(core): State<MailCore<S>>,
    Path(domain): Path<String>,
    headers: HeaderMap,
    data: Payload<Account>,
) -> Api<(StatusCode, Json<Value>)> {
    let token = token(&headers)?;
    let domain = id(&domain, "invalid_domain_id")?;
    let a = payload(data)?;
    work(move || {
        Ok((
            StatusCode::CREATED,
            Json(json!({"id":core.create_account(&token,domain,&a.local,&a.password,a.quota)?})),
        ))
    })
    .await
}
