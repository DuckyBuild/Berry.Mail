use super::{Api, ApiError, Payload, payload, request::id, token, work};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, header},
    response::IntoResponse,
    routing::{get, post},
};
use rmail_core::{DnsPlan, DnsSettings, MailCore, Store};

pub(super) const RELAY_TEST_PATH: &str = "/api/domains/{domain}/relay-test";

pub fn routes<S: Store>() -> Router<MailCore<S>> {
    Router::new()
        .route(
            "/api/system/public-addresses",
            post(super::public_addresses::detect::<S>),
        )
        .route("/api/domains/{domain}/dns", get(read::<S>).put(save::<S>))
        .route("/api/domains/{domain}/dns/ownership", post(challenge::<S>))
        .route(
            "/api/domains/{domain}/dns/ownership/verify",
            post(verify_ownership::<S>),
        )
        .route("/api/domains/{domain}/dns/verify", post(verify::<S>))
        .route("/api/domains/{domain}/dns/mx", post(mx::<S>))
        .route(RELAY_TEST_PATH, post(test_relay::<S>))
        .route("/api/domains/{domain}/dns/spf", post(spf::<S>))
        .route("/api/domains/{domain}/dns/dmarc", post(dmarc::<S>))
        .route("/api/domains/{domain}/dns/reverse", post(reverse::<S>))
        .route(
            "/api/domains/{domain}/dns/zone",
            get(export::<S>).post(export_checked::<S>),
        )
}
async fn test_relay<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    axum::Extension(clients): axum::Extension<super::ClientListeners>,
) -> Api<axum::http::StatusCode> {
    use axum::http::StatusCode;
    static PROBES: Semaphore = Semaphore::const_new(2);
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let name = work(move || Ok(core.request_relay_test(&session, domain)?)).await?;
    if clients.delivery.for_domain(&name) != rmail_core::DeliveryMode::Relay {
        return Err(ApiError(StatusCode::CONFLICT, "relay_not_configured"));
    }
    let routes = clients.outbound.ok_or(ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "relay_not_configured",
    ))?;
    let _permit = PROBES
        .try_acquire()
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
    routes.test_relay(Some(&name)).await.map_err(|error| {
        tracing::warn!(domain=%name, %error, "Configured SMTP relay test failed");
        if error.kind() == std::io::ErrorKind::TimedOut {
            ApiError(StatusCode::GATEWAY_TIMEOUT, "relay_test_timeout")
        } else {
            ApiError(StatusCode::BAD_GATEWAY, "relay_test_failed")
        }
    })?;
    Ok(StatusCode::NO_CONTENT)
}

async fn challenge<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<rmail_core::OwnershipChallenge>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    work(move || Ok(Json(core.ownership_challenge(&session, domain)?))).await
}

#[derive(serde::Serialize)]
struct OwnershipCheck {
    status: VerificationStatus,
    verified_at: Option<i64>,
}

async fn verify_ownership<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<OwnershipCheck>> {
    let domain = id(&raw, "invalid_domain_id")?;
    let session = token(&headers)?;
    let (session, lease, proof) = {
        let core = core.clone();
        work(move || {
            let (lease, proof) = core.begin_ownership_check(&session, domain)?;
            Ok((session, lease, proof))
        })
        .await?
    };
    let (_permit, resolver) = verification_resolver().await?;
    let status = rmail_dns::check_ownership(resolver, &proof).await;
    let verified_at =
        work(move || Ok(core.finish_ownership_check(Some(&session), lease, status)?)).await?;
    Ok(Json(OwnershipCheck {
        status,
        verified_at,
    }))
}

use super::mail_tls::MailTls;

#[derive(serde::Serialize)]
struct DomainPlan {
    #[serde(flatten)]
    plan: DnsPlan,
    delivery_mode: rmail_core::DeliveryMode,
    mail_tls: Option<MailTls>,
    inbound_smtp: Option<super::client_settings::BoundListener>,
    client_listeners: super::client_settings::ClientServiceStatus,
}
impl DomainPlan {
    fn new(plan: DnsPlan, listeners: &super::ClientListeners) -> Self {
        let mail_tls = plan.settings.as_ref().map(|settings| {
            MailTls::inspect(listeners.mail_certificate.as_ref(), &settings.hostname)
        });
        Self {
            inbound_smtp: listeners.inbound_smtp,
            client_listeners: listeners.client_service_status(),
            delivery_mode: listeners.delivery.for_domain(&plan.domain),
            plan,
            mail_tls,
        }
    }
}
async fn read<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    axum::Extension(listeners): axum::Extension<super::ClientListeners>,
    headers: HeaderMap,
) -> Api<Json<DomainPlan>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    work(move || {
        Ok(Json(DomainPlan::new(
            core.dns_plan(&session, domain)?,
            &listeners,
        )))
    })
    .await
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DnsSettingsInput {
    hostname: String,
    ipv4: Option<String>,
    ipv6: Option<String>,
    #[serde(default)]
    ipv6_confirmed: bool,
}

impl TryFrom<DnsSettingsInput> for DnsSettings {
    type Error = rmail_core::Error;

    fn try_from(input: DnsSettingsInput) -> Result<Self, Self::Error> {
        Ok(Self {
            hostname: input.hostname,
            ipv4: input
                .ipv4
                .map(|s| s.parse())
                .transpose()
                .map_err(|_| Self::Error::InvalidPublicIpv4)?,
            ipv6: input
                .ipv6
                .map(|s| s.parse())
                .transpose()
                .map_err(|_| Self::Error::InvalidPublicIpv6)?,
            ipv6_confirmed: input.ipv6_confirmed,
        })
    }
}

async fn save<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    axum::Extension(listeners): axum::Extension<super::ClientListeners>,
    headers: HeaderMap,
    data: Payload<DnsSettingsInput>,
) -> Api<Json<DomainPlan>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let config = DnsSettings::try_from(payload(data)?)?;
    work(move || {
        Ok(Json(DomainPlan::new(
            core.set_dns_settings(&session, domain, config)?,
            &listeners,
        )))
    })
    .await
}
async fn export<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<impl IntoResponse> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    work(move || {
        Ok((
            [
                (header::CONTENT_TYPE, "text/dns"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=mail.zone",
                ),
            ],
            core.dns_plan(&session, domain)?.zone_file()?,
        ))
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportPolicies {
    spf: Option<String>,
    dmarc: Option<String>,
}

fn export_policy(
    expected: &str,
    owner: &str,
    relative: &str,
    inspection: rmail_dns::PolicyInspection,
) -> Api<rmail_core::DnsRecord> {
    if inspection.state == rmail_dns::PolicyState::Unreachable {
        return Err(ApiError(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "zone_lookup_failed",
        ));
    }
    let Some(value) = inspection.suggestion.filter(|value| {
        inspection.owner == owner
            && inspection.state == rmail_dns::PolicyState::Missing
            && value == expected
    }) else {
        return Err(ApiError(
            axum::http::StatusCode::CONFLICT,
            "zone_policy_changed",
        ));
    };
    Ok(rmail_core::DnsRecord {
        kind: "TXT",
        fqdn: owner.to_owned(),
        relative_name: Some(relative.to_owned()),
        priority: None,
        value,
    })
}

async fn export_checked<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    axum::Extension(listeners): axum::Extension<super::ClientListeners>,
    headers: HeaderMap,
    data: Payload<ExportPolicies>,
) -> Api<Json<String>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let expected = payload(data)?;
    if expected.spf.is_none() && expected.dmarc.is_none() {
        return Err(rmail_core::Error::Invalid.into());
    }
    let (plan, session) = {
        let core = core.clone();
        work(move || Ok((core.dns_plan(&session, domain)?, session))).await?
    };
    let settings = plan.settings.as_ref().ok_or(rmail_core::Error::Missing)?;
    let addresses: Vec<_> = settings.published_addresses().collect();
    if expected.spf.is_some()
        && (addresses.is_empty()
            || listeners.delivery.for_domain(&plan.domain) == rmail_core::DeliveryMode::Relay)
    {
        return Err(ApiError(
            axum::http::StatusCode::CONFLICT,
            "zone_policy_changed",
        ));
    }
    let (_permit, resolver) = verification_resolver().await?;
    let (spf, dmarc) = tokio::try_join!(
        async {
            let Some(expected) = expected.spf else {
                return Ok(None);
            };
            let inspection = rmail_dns::check_spf(resolver, &plan.domain, &addresses).await;
            export_policy(&expected, &format!("{}.", plan.domain), "@", inspection).map(Some)
        },
        async {
            let Some(expected) = expected.dmarc else {
                return Ok(None);
            };
            let inspection = rmail_dns::check_dmarc(resolver, &plan.domain).await;
            export_policy(
                &expected,
                &format!("_dmarc.{}.", plan.domain),
                "_dmarc",
                inspection,
            )
            .map(Some)
        },
    )?;
    work(move || {
        let mut current = core.dns_plan(&session, domain)?;
        if current.records != plan.records || current.domain != plan.domain {
            return Err(ApiError(
                axum::http::StatusCode::CONFLICT,
                "zone_policy_changed",
            ));
        }
        current.records.extend(spf);
        current.records.extend(dmarc);
        Ok(Json(current.zone_file()?))
    })
    .await
}

use rmail_dns::{MailDns, VerificationStatus, check_records};
use tokio::sync::Semaphore;

#[derive(serde::Serialize)]
struct CheckedRecord {
    checked_at: i64,
    record: rmail_core::DnsRecord,
    #[serde(flatten)]
    result: rmail_dns::RecordCheck,
}

async fn verify<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<Vec<CheckedRecord>>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let (session, plan) = {
        let core = core.clone();
        work(move || {
            let plan = core.dns_plan(&session, domain)?;
            Ok((session, plan))
        })
        .await?
    };
    if plan.settings.is_none() {
        return Err(rmail_core::Error::Missing.into());
    }
    let (_permit, resolver) = verification_resolver().await?;
    let results = check_records(resolver, &plan.records).await;
    work(move || {
        let checked_at =
            core.save_dns_verification(&session, domain, plan.records.clone(), results.clone())?;
        Ok(Json(
            plan.records
                .into_iter()
                .zip(results)
                .map(|(record, result)| CheckedRecord {
                    checked_at,
                    record,
                    result,
                })
                .collect(),
        ))
    })
    .await
}

async fn verification_resolver() -> Api<(
    tokio::sync::SemaphorePermit<'static>,
    Option<&'static MailDns>,
)> {
    static CHECKS: Semaphore = Semaphore::const_new(4);
    let permit = CHECKS
        .try_acquire()
        .map_err(|_| ApiError(axum::http::StatusCode::SERVICE_UNAVAILABLE, "busy"))?;
    let resolver = rmail_dns::verification_resolver().await;
    Ok((permit, resolver))
}

async fn reverse<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<Vec<rmail_dns::ReverseCheck>>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let plan = work(move || Ok(core.dns_plan(&session, domain)?)).await?;
    let settings = plan.settings.ok_or(rmail_core::Error::Missing)?;
    let (_permit, resolver) = verification_resolver().await?;
    let checked = rmail_dns::check_reverse(resolver, &settings).await;
    Ok(Json(checked))
}

async fn mx<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<rmail_dns::PublishedMx>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let name = work(move || Ok(core.dns_plan(&session, domain)?.domain)).await?;
    let (_permit, resolver) = verification_resolver().await?;
    Ok(Json(rmail_dns::inspect_mx(resolver, &name).await))
}

async fn dmarc<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Api<Json<rmail_dns::DmarcInspection>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let name = work(move || Ok(core.dns_plan(&session, domain)?.domain)).await?;
    let (_permit, resolver) = verification_resolver().await?;
    Ok(Json(rmail_dns::check_dmarc(resolver, &name).await))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SpfRequest {
    direct_senders: Vec<std::net::IpAddr>,
}

fn checked_direct_senders(
    settings: &DnsSettings,
    requested: &[std::net::IpAddr],
) -> rmail_core::Result<Vec<std::net::IpAddr>> {
    let published: Vec<_> = settings.published_addresses().collect();
    if published.len() != requested.len() || !published.iter().all(|ip| requested.contains(ip)) {
        return Err(rmail_core::Error::Invalid);
    }
    Ok(published)
}

async fn spf<S: Store>(
    State(core): State<MailCore<S>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
    axum::Extension(listeners): axum::Extension<super::ClientListeners>,
    data: Payload<SpfRequest>,
) -> Api<Json<rmail_dns::PolicyInspection>> {
    let session = token(&headers)?;
    let domain = id(&raw, "invalid_domain_id")?;
    let requested = payload(data)?.direct_senders;
    let plan = work(move || Ok(core.dns_plan(&session, domain)?)).await?;
    let senders = if requested.is_empty() {
        requested
    } else {
        let settings = plan.settings.ok_or(rmail_core::Error::Invalid)?;
        if listeners.delivery.for_domain(&plan.domain) == rmail_core::DeliveryMode::Relay {
            return Err(rmail_core::Error::Invalid.into());
        }
        checked_direct_senders(&settings, &requested)?
    };
    let (_permit, resolver) = verification_resolver().await?;
    Ok(Json(
        rmail_dns::check_spf(resolver, &plan.domain, &senders).await,
    ))
}

#[cfg(test)]
mod export_tests {
    use super::*;
    use rmail_dns::PolicyState;

    fn check(state: PolicyState, owner: &str, value: Option<&str>) -> rmail_dns::PolicyInspection {
        rmail_dns::PolicyInspection {
            state,
            owner: owner.into(),
            values: Vec::new(),
            suggestion: value.map(str::to_owned),
        }
    }

    #[test]
    fn dual_stack_sender_confirmation_uses_zone_export_order() {
        let settings = DnsSettings {
            hostname: "mx.example.net".into(),
            ipv4: Some("8.8.8.8".parse().unwrap()),
            ipv6: Some("2606:4700:4700::1111".parse().unwrap()),
            ipv6_confirmed: true,
        };
        let expected: Vec<_> = settings.published_addresses().collect();
        let [v4, v6] = expected[..] else {
            panic!("expected dual stack")
        };
        assert_eq!(
            checked_direct_senders(&settings, &[v6, v4]).unwrap(),
            expected
        );
        for invalid in [vec![v4], vec![v6, v6], vec![v6, "1.1.1.1".parse().unwrap()]] {
            assert!(checked_direct_senders(&settings, &invalid).is_err());
        }
    }

    #[test]
    fn checked_export_serializes_missing_policies_in_the_domain_zone() {
        let mut plan = DnsPlan {
            active: true,
            domain: "example.test".into(),
            settings: Some(DnsSettings {
                hostname: "mail.example.test".into(),
                ipv4: None,
                ipv6: None,
                ipv6_confirmed: false,
            }),
            ttl_seconds: 3600,
            records: Vec::new(),
            ownership: None,
            forwarding_ownership: None,
            verification: None,
        };
        for (relative, owner, expected) in [
            ("@", "example.test.", "v=spf1 ip4:8.8.8.8 -all"),
            ("_dmarc", "_dmarc.example.test.", "v=DMARC1; p=none"),
        ] {
            let inspected = check(PolicyState::Missing, owner, Some(expected));
            plan.records.push(
                export_policy(expected, owner, relative, inspected)
                    .ok()
                    .unwrap(),
            );
        }
        assert_eq!(
            plan.zone_file().unwrap(),
            "$ORIGIN example.test.\n$TTL 3600\n@ IN TXT \"v=spf1 ip4:8.8.8.8 -all\"\n_dmarc IN TXT \"v=DMARC1; p=none\"\n"
        );
    }

    #[test]
    fn changed_inherited_or_unreachable_policies_cannot_be_exported() {
        let owner = "_dmarc.example.test.";
        let expected = "v=DMARC1; p=none";
        let conflict = |result| {
            matches!(
                export_policy(expected, owner, "_dmarc", result),
                Err(ApiError(
                    axum::http::StatusCode::CONFLICT,
                    "zone_policy_changed"
                ))
            )
        };
        for state in [
            PolicyState::Parent,
            PolicyState::Published,
            PolicyState::Review,
            PolicyState::Duplicate,
        ] {
            assert!(conflict(check(state, owner, Some(expected))));
        }
        assert!(conflict(check(
            PolicyState::Missing,
            "_dmarc.test.",
            Some(expected)
        )));
        assert!(conflict(check(
            PolicyState::Missing,
            owner,
            Some("different")
        )));
        assert!(conflict(check(PolicyState::Missing, owner, None)));
        assert!(matches!(
            export_policy(
                expected,
                owner,
                "_dmarc",
                check(PolicyState::Unreachable, owner, None)
            ),
            Err(ApiError(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "zone_lookup_failed"
            ))
        ));
    }
}
