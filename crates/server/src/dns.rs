use clap::Subcommand;
use rmail_core::{DnsRecord, RecordCheck, VerificationStatus};
use serde::Serialize;
use std::{path::PathBuf, process::ExitCode};

#[derive(Subcommand)]
pub enum Action {
    /// Look up the saved ownership TXT challenge without changing domain settings.
    Ownership { domain: String },
    /// Print the saved mail records for one DNS zone in BIND format.
    Export { domain: String },
    /// Check published DNS against local settings for one domain or all active domains.
    Check {
        domain: Option<String>,
        /// List published MX priorities and hosts, including before local setup.
        #[arg(long)]
        mx: bool,
        /// Also inspect published SPF and DMARC policies.
        #[arg(long)]
        policies: bool,
        /// Check PTR and forward-confirm the configured public addresses.
        #[arg(long)]
        reverse: bool,
    },
}

pub async fn ownership(
    data: PathBuf,
    domain: String,
) -> Result<ExitCode, Box<dyn std::error::Error + Send + Sync>> {
    let proof = tokio::task::spawn_blocking(move || {
        rmail_storage::operator_ownership_challenge(&data, &domain)
    })
    .await??;
    let Some(proof) = proof else {
        println!("{}", serde_json::json!({"status":"not_requested"}));
        return Ok(ExitCode::from(3));
    };
    let status = rmail_dns::check_ownership(rmail_dns::verification_resolver().await, &proof).await;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "record": proof.record, "status": status, "verified_at": proof.verified_at
        }))?
    );
    Ok(if status == VerificationStatus::Verified {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    })
}

pub fn export(
    data: &std::path::Path,
    domain: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use std::io::Write;
    let plan = rmail_storage::operator_dns_plans(data, Some(domain))?
        .pop()
        .ok_or("Unknown local mail domain")?;
    if plan.settings.is_none() {
        return Err("DNS settings have not been saved for this domain".into());
    }
    std::io::stdout()
        .lock()
        .write_all(plan.zone_file()?.as_bytes())?;
    Ok(())
}

#[derive(Serialize)]
#[serde(untagged)]
enum DomainReport {
    Checked {
        domain: String,
        active: bool,
        configured: bool,
        records: Vec<CheckedRecord>,
        #[serde(skip_serializing_if = "Option::is_none")]
        mx: Option<rmail_dns::PublishedMx>,
        #[serde(skip_serializing_if = "Option::is_none")]
        policies: Option<Policies>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reverse: Option<Vec<rmail_dns::ReverseCheck>>,
    },
    Unavailable {
        domain: String,
        error: &'static str,
    },
}

#[derive(Serialize)]
struct Policies {
    spf: rmail_dns::PolicyInspection,
    dmarc: rmail_dns::DmarcInspection,
}

#[derive(Serialize)]
struct CheckedRecord {
    record: DnsRecord,
    #[serde(flatten)]
    check: RecordCheck,
}

pub async fn check(
    data: PathBuf,
    domain: Option<String>,
    inspect_mx: bool,
    inspect_policies: bool,
    inspect_reverse: bool,
) -> Result<ExitCode, Box<dyn std::error::Error + Send + Sync>> {
    let plans = tokio::task::spawn_blocking(move || {
        rmail_storage::operator_dns_reports(&data, domain.as_deref())
    })
    .await??;
    let mut reports = Vec::new();
    let mut verified = !plans.is_empty();
    let mut local_error = false;
    for (domain, plan) in plans {
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                eprintln!("Could not load DNS configuration for {domain}: {error}");
                reports.push(DomainReport::Unavailable {
                    domain,
                    error: "dns_configuration_unavailable",
                });
                local_error = true;
                continue;
            }
        };
        let configured = plan.settings.is_some();
        let resolver = if configured || inspect_policies || inspect_mx {
            rmail_dns::verification_resolver().await
        } else {
            None
        };
        let mx = if inspect_mx {
            let result = rmail_dns::inspect_mx(resolver, &plan.domain).await;
            verified &= matches!(result, rmail_dns::PublishedMx::Published { .. });
            Some(result)
        } else {
            None
        };
        let policies = if inspect_policies {
            let (spf, dmarc) = tokio::join!(
                rmail_dns::check_spf(resolver, &plan.domain, &[]),
                rmail_dns::check_dmarc(resolver, &plan.domain),
            );
            verified &= spf.state == rmail_dns::PolicyState::Published
                && dmarc.state == rmail_dns::PolicyState::Published;
            Some(Policies { spf, dmarc })
        } else {
            None
        };
        let reverse = if inspect_reverse {
            let checks = match &plan.settings {
                Some(settings) => rmail_dns::check_reverse(resolver, settings).await,
                None => Vec::new(),
            };
            verified &= !checks.is_empty()
                && checks.iter().all(|check| {
                    check.ptr == VerificationStatus::Verified
                        && check.forward_confirmation == Some(VerificationStatus::Verified)
                });
            Some(checks)
        } else {
            None
        };
        let results = if configured {
            rmail_dns::check_records(resolver, &plan.records).await
        } else {
            Vec::new()
        };
        verified &= configured
            && !results.is_empty()
            && results
                .iter()
                .all(|r| r.status == VerificationStatus::Verified);
        reports.push(DomainReport::Checked {
            domain: plan.domain,
            active: plan.active,
            configured,
            mx,
            policies,
            reverse,
            records: plan
                .records
                .into_iter()
                .zip(results)
                .map(|(record, check)| CheckedRecord { record, check })
                .collect(),
        });
    }
    println!("{}", serde_json::to_string_pretty(&reports)?);
    Ok(if local_error {
        ExitCode::FAILURE
    } else if verified {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    })
}
