use crate::{MailDns, no_data};
use hickory_resolver::proto::rr::{RData, RecordType};
use rmail_core::DnsRecord;
pub use rmail_core::{RecordCheck, RecordConflict, VerificationStatus};

#[derive(serde::Serialize)]
pub struct ReverseCheck {
    pub hostname: String,
    pub address: std::net::IpAddr,
    pub ptr: VerificationStatus,
    pub forward_confirmation: Option<VerificationStatus>,
}

pub async fn check_ownership(
    resolver: Option<&MailDns>,
    proof: &rmail_core::OwnershipChallenge,
) -> VerificationStatus {
    match resolver {
        Some(dns) => bounded_check(dns.check_ownership(proof)).await,
        None => VerificationStatus::Unreachable,
    }
}

pub async fn check_reverse(
    resolver: Option<&MailDns>,
    settings: &rmail_core::DnsSettings,
) -> Vec<ReverseCheck> {
    let mut checked = Vec::new();
    for address in settings.published_addresses() {
        let ptr = match resolver {
            Some(dns) => bounded_check(dns.verify_ptr(address, &settings.hostname)).await,
            None => VerificationStatus::Unreachable,
        };
        let forward_confirmation = match resolver {
            Some(dns) if ptr == VerificationStatus::Verified => {
                Some(bounded_check(dns.verify_forward(&settings.hostname, address)).await)
            }
            _ => None,
        };
        checked.push(ReverseCheck {
            hostname: settings.hostname.clone(),
            address,
            ptr,
            forward_confirmation,
        });
    }
    checked
}

fn lookup_failure(error: &hickory_resolver::ResolveError) -> VerificationStatus {
    if error.is_nx_domain() || no_data(error) {
        VerificationStatus::Missing
    } else {
        VerificationStatus::Unreachable
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TxtMatch {
    OnlyRecord,
    AnyRecord,
}

impl MailDns {
    /// Match a configured host against every name returned for the address.
    pub async fn verify_ptr(
        &self,
        address: std::net::IpAddr,
        hostname: &str,
    ) -> VerificationStatus {
        let lookup = match self.0.reverse_lookup(address).await {
            Ok(lookup) => lookup,
            Err(error) => return lookup_failure(&error),
        };
        if lookup.iter().any(|ptr| {
            ptr.to_ascii()
                .trim_end_matches('.')
                .eq_ignore_ascii_case(hostname.trim_end_matches('.'))
        }) {
            VerificationStatus::Verified
        } else {
            VerificationStatus::Invalid
        }
    }

    /// Forward-confirm a PTR when its hostname resolves back to the original address.
    pub async fn verify_forward(
        &self,
        hostname: &str,
        address: std::net::IpAddr,
    ) -> VerificationStatus {
        let record = DnsRecord::address(hostname, address, None);
        let result = self.check_record(&record).await;
        if result.conflict == Some(RecordConflict::AdditionalAddress) {
            VerificationStatus::Verified
        } else {
            result.status
        }
    }

    async fn mx_address(&self, hostname: &str, kind: RecordType) -> RecordCheck {
        let lookup = match self.0.lookup(hostname, kind).await {
            Ok(lookup) => lookup,
            Err(error) => return lookup_failure(&error).into(),
        };
        let mut public = false;
        let mut non_public = false;
        for record in lookup.record_iter() {
            if !record.name().to_ascii().eq_ignore_ascii_case(hostname) {
                continue;
            }
            let address = match (kind, record.data()) {
                (RecordType::A, RData::A(ip)) => ip.0.into(),
                (RecordType::AAAA, RData::AAAA(ip)) => ip.0.into(),
                _ => continue,
            };
            if rmail_core::public_mail_address(address) {
                public = true;
            } else {
                non_public = true;
            }
        }
        if public && non_public {
            RecordConflict::MxMixedAddresses.into()
        } else if public {
            VerificationStatus::Verified.into()
        } else if non_public {
            RecordConflict::MxNonPublicAddress.into()
        } else {
            // An address reached through a CNAME does not belong to the exchange.
            RecordConflict::MxTargetAddress.into()
        }
    }

    async fn check_mx_target(&self, hostname: &str) -> RecordCheck {
        use VerificationStatus::*;
        let ipv4 = self.mx_address(hostname, RecordType::A);
        let ipv6 = self.mx_address(hostname, RecordType::AAAA);
        let (v4, v6) = tokio::join!(ipv4, ipv6);
        let conflicts = [v4.conflict, v6.conflict];
        let public = v4.status == Verified || v6.status == Verified;
        let non_public = conflicts.contains(&Some(RecordConflict::MxNonPublicAddress));
        if conflicts.contains(&Some(RecordConflict::MxMixedAddresses)) || (public && non_public) {
            return RecordConflict::MxMixedAddresses.into();
        }
        if v4.status == Unreachable || v6.status == Unreachable {
            return Unreachable.into();
        }
        if public {
            return Verified.into();
        }
        if non_public {
            return RecordConflict::MxNonPublicAddress.into();
        }
        RecordConflict::MxTargetAddress.into()
    }

    pub async fn check_ownership(
        &self,
        proof: &rmail_core::OwnershipChallenge,
    ) -> VerificationStatus {
        if proof.record.kind != "TXT" {
            return VerificationStatus::Invalid;
        }
        self.compare_record(&proof.record, TxtMatch::AnyRecord)
            .await
            .status
    }

    pub async fn check_record(&self, record: &DnsRecord) -> RecordCheck {
        self.compare_record(record, TxtMatch::OnlyRecord).await
    }

    async fn compare_record(&self, record: &DnsRecord, txt_match: TxtMatch) -> RecordCheck {
        use VerificationStatus::*;
        let kind = match record.kind {
            "A" => RecordType::A,
            "AAAA" => RecordType::AAAA,
            "MX" => RecordType::MX,
            "TXT" => RecordType::TXT,
            _ => return Unsupported.into(),
        };
        let lookup = match self.0.lookup(record.fqdn.as_str(), kind).await {
            Ok(lookup) => lookup,
            Err(error) => return lookup_failure(&error).into(),
        };
        let mut matched = false;
        let mut target_priority = None::<u16>;
        let mut other_priority = None::<u16>;
        let mut additional_address = false;
        let mut txt_seen = false;
        let mut saw_owner = false;
        for rr in lookup.record_iter() {
            if !rr.name().to_ascii().eq_ignore_ascii_case(&record.fqdn) {
                continue;
            }
            saw_owner = true;
            match rr.data() {
                RData::CNAME(_) => return RecordConflict::Cname.into(),
                RData::TXT(data) if kind == RecordType::TXT => {
                    if txt_seen && txt_match == TxtMatch::OnlyRecord {
                        return RecordConflict::MultipleTxt.into();
                    }
                    txt_seen = true;
                    matched |= data
                        .txt_data()
                        .iter()
                        .flat_map(|part| part.iter().copied())
                        .eq(record.value.bytes());
                }
                data if matches!(kind, RecordType::A | RecordType::AAAA)
                    && data.record_type() == kind =>
                {
                    let same = data.to_string() == record.value;
                    matched |= same;
                    additional_address |= !same;
                }
                RData::MX(mx) if kind == RecordType::MX => {
                    if mx.exchange().is_root() {
                        return RecordConflict::NullMx.into();
                    }
                    let priority = mx.preference();
                    let best = if mx.exchange().to_ascii().eq_ignore_ascii_case(&record.value) {
                        matched |= Some(priority) == record.priority;
                        &mut target_priority
                    } else {
                        &mut other_priority
                    };
                    *best = Some(best.unwrap_or(priority).min(priority));
                }
                _ => {}
            }
        }
        // A resolver may return only the terminal record after following an alias.
        if !saw_owner {
            match self.0.lookup(record.fqdn.as_str(), RecordType::CNAME).await {
                Ok(aliases)
                    if aliases.record_iter().any(|rr| {
                        rr.name().to_ascii().eq_ignore_ascii_case(&record.fqdn)
                            && matches!(rr.data(), RData::CNAME(_))
                    }) =>
                {
                    return RecordConflict::Cname.into();
                }
                Err(error) if lookup_failure(&error) == Unreachable => return Unreachable.into(),
                _ => {}
            }
        }
        if matched && kind == RecordType::MX {
            let target = self.check_mx_target(&record.value).await;
            if target.status != Verified {
                return target;
            }
        }
        if matched && additional_address {
            return RecordConflict::AdditionalAddress.into();
        }
        if matched && let (Some(target), Some(other)) = (target_priority, other_priority) {
            match other.cmp(&target) {
                std::cmp::Ordering::Less => return RecordConflict::PreferredMx.into(),
                std::cmp::Ordering::Equal => return RecordConflict::SharedMx.into(),
                std::cmp::Ordering::Greater => {}
            }
        }
        (if matched { Verified } else { Invalid }).into()
    }
}

pub async fn verification_resolver() -> Option<&'static MailDns> {
    static DNS: tokio::sync::OnceCell<MailDns> = tokio::sync::OnceCell::const_new();
    DNS.get_or_try_init(|| async { tokio::task::spawn_blocking(MailDns::system).await? })
        .await
        .ok()
}

pub async fn bounded_check<T: From<VerificationStatus>>(
    check: impl std::future::Future<Output = T>,
) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(5), check)
        .await
        .unwrap_or_else(|_| VerificationStatus::Unreachable.into())
}

pub async fn check_records(resolver: Option<&MailDns>, records: &[DnsRecord]) -> Vec<RecordCheck> {
    let mut results = Vec::with_capacity(records.len());
    for record in records {
        results.push(match resolver {
            Some(dns) => bounded_check(dns.check_record(record)).await,
            None => VerificationStatus::Unreachable.into(),
        });
    }
    results
}
