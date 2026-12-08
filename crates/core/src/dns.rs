use super::{Error, Id, MailCore, Result, SessionToken, Store, manage, valid_hostname};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsSettings {
    pub hostname: String,
    pub ipv4: Option<Ipv4Addr>,
    pub ipv6: Option<Ipv6Addr>,
    #[serde(default)]
    pub ipv6_confirmed: bool,
}
impl DnsSettings {
    pub fn published_addresses(&self) -> impl Iterator<Item = IpAddr> {
        self.ipv4
            .filter(|ip| public_v4(*ip))
            .map(IpAddr::V4)
            .into_iter()
            .chain(
                self.ipv6
                    .filter(|ip| self.ipv6_confirmed && public_v6(*ip))
                    .map(IpAddr::V6),
            )
    }

    fn normalize(&mut self) -> Result<()> {
        let host = self.hostname.trim();
        self.hostname = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
        if !valid_hostname(&self.hostname)
            || !self.hostname.contains('.')
            || self
                .hostname
                .rsplit('.')
                .next()
                .unwrap_or("")
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            return Err(Error::InvalidMailHostname);
        }
        if self.ipv4.is_some_and(|ip| !public_v4(ip)) {
            return Err(Error::InvalidPublicIpv4);
        }
        if self.ipv6.is_some_and(|ip| !public_v6(ip)) {
            return Err(Error::InvalidPublicIpv6);
        }
        if self.ipv6_confirmed && self.ipv6.is_none() {
            return Err(Error::MissingConfirmedIpv6);
        }
        Ok(())
    }
}

// Only ordinary unicast addresses are suitable for the operator's mail host.
pub fn public_mail_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !ip.is_private()
        && !ip.is_documentation()
        && !ip.is_link_local()
        && !matches!(a, 0 | 127 | 224..=255)
        && !matches!(
            (a, b, c),
            (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
        )
}
fn public_v6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    (0x2000..0x4000).contains(&a)
        && !matches!(
            (a, b),
            (0x2001, 0..=0x1ff | 0xdb8) | (0x2002 | 0x3ffe, _) | (0x3fff, 0..=0xfff)
        )
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    Verified,
    Warning,
    Missing,
    Invalid,
    Unreachable,
    Unsupported,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecordConflict {
    AdditionalAddress,
    MultipleTxt,
    NullMx,
    MxTargetAddress,
    MxNonPublicAddress,
    MxMixedAddresses,
    PreferredMx,
    SharedMx,
    Cname,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct RecordCheck {
    pub status: VerificationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<RecordConflict>,
}

impl From<VerificationStatus> for RecordCheck {
    fn from(status: VerificationStatus) -> Self {
        Self {
            status,
            conflict: None,
        }
    }
}

impl From<RecordConflict> for RecordCheck {
    fn from(conflict: RecordConflict) -> Self {
        Self {
            status: match conflict {
                RecordConflict::AdditionalAddress
                | RecordConflict::MxMixedAddresses
                | RecordConflict::PreferredMx
                | RecordConflict::SharedMx => VerificationStatus::Warning,
                _ => VerificationStatus::Invalid,
            },
            conflict: Some(conflict),
        }
    }
}

#[derive(Serialize)]
pub struct DnsVerification {
    pub checked_at: i64,
    pub results: Vec<RecordCheck>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DnsRecord {
    pub kind: &'static str,
    pub fqdn: String,
    pub relative_name: Option<String>,
    pub value: String,
    pub priority: Option<u16>,
}
impl DnsRecord {
    pub fn address(host: &str, ip: IpAddr, relative: Option<&str>) -> Self {
        Self {
            kind: if ip.is_ipv4() { "A" } else { "AAAA" },
            fqdn: format!("{host}."),
            relative_name: relative.map(str::to_owned),
            value: ip.to_string(),
            priority: None,
        }
    }
}
#[derive(Serialize)]
pub struct OwnershipChallenge {
    pub record: DnsRecord,
    /// Most recent successful check. This timestamp does not assert current ownership.
    pub verified_at: Option<i64>,
}

/// The domain proof requirement evaluated by the forwarding path at checked_at.
#[derive(Serialize)]
pub struct ForwardingOwnership {
    pub permitted: bool,
    pub checked_at: i64,
    pub recheck: OwnershipRecheck,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OwnershipRecheck {
    Unscheduled,
    Due,
    Checking,
    Scheduled { at: i64 },
}

#[derive(Serialize)]
pub struct DnsPlan {
    /// Suggested publication TTL for the generated mail records.
    pub ttl_seconds: u32,
    pub domain: String,
    pub active: bool,
    pub settings: Option<DnsSettings>,
    pub records: Vec<DnsRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ownership: Option<OwnershipChallenge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forwarding_ownership: Option<ForwardingOwnership>,
    pub verification: Option<DnsVerification>,
}
impl DnsPlan {
    /// Load the current expected records using a caller-owned database snapshot.
    pub fn from_records(db: &dyn super::Records, domain: Id) -> Result<Self> {
        let (name, active, mut config) = db.dns_settings(domain)?;
        if let Some(settings) = &mut config
            && settings.ipv6.is_some_and(|ip| !public_v6(ip))
        {
            // Keep the saved value editable but suppress obsolete AAAA guidance.
            settings.ipv6_confirmed = false;
        }
        Ok(Self::new(
            name,
            active,
            config,
            db.dkim_record(domain, false)?,
            db.saved_ownership_challenge(domain)?,
        ))
    }

    fn new(
        domain: String,
        active: bool,
        settings: Option<DnsSettings>,
        dkim: Option<DnsRecord>,
        ownership: Option<OwnershipChallenge>,
    ) -> Self {
        let mut records = Vec::new();
        if let Some(s) = &settings {
            let target = format!("{}.", s.hostname);
            let relative = if s.hostname == domain {
                Some("@")
            } else {
                s.hostname
                    .strip_suffix(&domain)
                    .and_then(|prefix| prefix.strip_suffix('.'))
            };
            for ip in s.published_addresses() {
                records.push(DnsRecord::address(&s.hostname, ip, relative));
            }
            records.push(DnsRecord {
                kind: "MX",
                fqdn: format!("{domain}."),
                relative_name: Some("@".into()),
                value: target,
                priority: Some(10),
            });
        }
        records.extend(dkim);
        Self {
            ttl_seconds: 3600,
            domain,
            active,
            settings,
            records,
            ownership,
            forwarding_ownership: None,
            verification: None,
        }
    }
    fn load_verification(
        mut self,
        db: &dyn super::Records,
        domain: Id,
        hosted: bool,
    ) -> Result<Self> {
        if hosted {
            self.forwarding_ownership = Some(db.forwarding_ownership(domain)?);
        }
        self.verification = db.dns_verification(domain, &self.records)?;
        Ok(self)
    }
    pub fn zone_file(&self) -> Result<String> {
        if self.settings.is_none() {
            return Err(Error::Missing);
        }
        let mut zone = format!("$ORIGIN {}.\n$TTL {}\n", self.domain, self.ttl_seconds);
        for record in self
            .records
            .iter()
            .chain(self.ownership.iter().map(|proof| &proof.record))
        {
            if let Some(name) = &record.relative_name {
                zone.push_str(name);
            } else {
                zone.push_str("; Publish in host zone: ");
                zone.push_str(&record.fqdn);
            }
            zone.push_str(" IN ");
            zone.push_str(record.kind);
            zone.push(' ');
            if let Some(priority) = record.priority {
                zone.push_str(&format!("{priority} "));
            }
            if record.kind == "TXT" {
                append_zone_txt(&mut zone, &record.value)?;
            } else {
                zone.push_str(&record.value);
            }
            zone.push('\n');
        }
        Ok(zone)
    }
}

// Each wire-format character string has a one-octet length prefix.
fn append_zone_txt(zone: &mut String, value: &str) -> Result<()> {
    use std::fmt::Write;
    let segments = value.len().div_ceil(255).max(1);
    if value.len().saturating_add(segments) > u16::MAX as usize {
        return Err(Error::Size);
    }
    zone.push('"');
    for (index, &byte) in value.as_bytes().iter().enumerate() {
        if index != 0 && index % 255 == 0 {
            zone.push_str("\" \"");
        }
        match byte {
            b'"' | b'\\' => {
                zone.push('\\');
                zone.push(char::from(byte));
            }
            b' '..=b'~' => zone.push(char::from(byte)),
            _ => write!(zone, "\\{byte:03}").expect("writing to String is infallible"),
        }
    }
    zone.push('"');
    Ok(())
}

pub struct DnsCheckLease {
    pub domain: Id,
    pub token: String,
}

fn save_results(
    db: &dyn super::Records,
    domain: Id,
    checked: &[DnsRecord],
    results: &[RecordCheck],
) -> Result<i64> {
    let plan = DnsPlan::from_records(db, domain)?;
    if plan.settings.is_none() || checked != plan.records || checked.len() != results.len() {
        return Err(Error::Conflict);
    }
    db.save_dns_verification(domain, checked, results)
}

impl<S: Store> MailCore<S> {
    pub fn next_dns_check(&self) -> Result<Option<(DnsCheckLease, Vec<DnsRecord>)>> {
        // Commit the lease before loading keys so a damaged domain cannot starve its peers.
        let Some(lease) = self.0.transaction(|db| db.claim_dns_check())? else {
            return Ok(None);
        };
        self.0.transaction(move |db| {
            let plan = DnsPlan::from_records(db, lease.domain)?;
            Ok(Some((lease, plan.records)))
        })
    }

    pub fn finish_dns_check(
        &self,
        lease: DnsCheckLease,
        checked: Vec<DnsRecord>,
        results: Vec<RecordCheck>,
    ) -> Result<()> {
        self.0.transaction(move |db| {
            if db.dns_lease_current(&lease)? {
                save_results(db, lease.domain, &checked, &results)?;
            }
            Ok(())
        })
    }

    pub fn ownership_challenge(
        &self,
        session: &SessionToken,
        domain: Id,
    ) -> Result<OwnershipChallenge> {
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            db.domain_exists(domain)?;
            db.ownership_challenge(domain)
        })
    }

    pub fn schedules_ownership_checks(&self) -> bool {
        self.2.require_domain_proof
    }

    pub fn next_ownership_check(&self) -> Result<Option<(DnsCheckLease, OwnershipChallenge)>> {
        if !self.schedules_ownership_checks() {
            return Ok(None);
        }
        self.0.transaction(|db| db.claim_ownership_check(None))
    }

    pub fn begin_ownership_check(
        &self,
        session: &SessionToken,
        domain: Id,
    ) -> Result<(DnsCheckLease, OwnershipChallenge)> {
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            db.domain_exists(domain)?;
            db.ownership_challenge(domain)?;
            db.claim_ownership_check(Some(domain))?
                .ok_or(Error::Missing)
        })
    }

    pub fn finish_ownership_check(
        &self,
        session: Option<&SessionToken>,
        lease: DnsCheckLease,
        status: VerificationStatus,
    ) -> Result<Option<i64>> {
        if let Some(session) = session {
            self.authorized(session, move |db, actor| {
                manage(db, actor, lease.domain)?;
                db.finish_ownership_check(&lease, status)
            })
        } else {
            self.0
                .transaction(move |db| db.finish_ownership_check(&lease, status))
        }
    }

    /// Called by the DNS verifier only after observing the expected record.
    pub fn confirm_ownership(
        &self,
        session: &SessionToken,
        domain: Id,
        value: String,
    ) -> Result<i64> {
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            let (lease, proof) = db
                .claim_ownership_check(Some(domain))?
                .ok_or(Error::Missing)?;
            if proof.record.value != value {
                return Err(Error::Conflict);
            }
            db.finish_ownership_check(&lease, VerificationStatus::Verified)?
                .ok_or(Error::Integrity)
        })
    }

    pub fn dns_plan(&self, session: &SessionToken, domain: Id) -> Result<DnsPlan> {
        let hosted = self.schedules_ownership_checks();
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            DnsPlan::from_records(db, domain)?.load_verification(db, domain, hosted)
        })
    }
    pub fn save_dns_verification(
        &self,
        session: &SessionToken,
        domain: Id,
        checked: Vec<DnsRecord>,
        results: Vec<RecordCheck>,
    ) -> Result<i64> {
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            save_results(db, domain, &checked, &results)
        })
    }
    pub fn set_dns_settings(
        &self,
        session: &SessionToken,
        domain: Id,
        mut config: DnsSettings,
    ) -> Result<DnsPlan> {
        let hosted = self.schedules_ownership_checks();
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            config.normalize()?;
            let (name, active, _) = db.dns_settings(domain)?;
            db.set_dns_settings(domain, &config)?;
            DnsPlan::new(
                name,
                active,
                Some(config),
                db.dkim_record(domain, true)?,
                db.saved_ownership_challenge(domain)?,
            )
            .load_verification(db, domain, hosted)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_addresses_require_public_ips_even_with_saved_confirmation() {
        let mut settings = DnsSettings {
            hostname: "mail.example.org".into(),
            ipv4: Some("100.64.0.31".parse().unwrap()),
            ipv6: None,
            ipv6_confirmed: true,
        };
        for ip in ["fd7a:115c:a1e0::1", "::1", "fe80::1", "3ffe::1"] {
            settings.ipv6 = Some(ip.parse().unwrap());
            assert_eq!(settings.published_addresses().count(), 0, "{ip}");
        }
        settings.ipv6 = Some("2606:4700::1".parse().unwrap());
        assert_eq!(settings.published_addresses().count(), 1);
        settings.ipv6_confirmed = false;
        assert_eq!(settings.published_addresses().count(), 0);
    }

    #[test]
    fn exported_records_round_trip_through_a_zone_parser() {
        use hickory_proto::{rr::RData, serialize::txt::Parser};

        let domain = "example.org";
        let value = format!("v=DKIM1; k=rsa; p={}", "A".repeat(392));
        let key = DnsRecord {
            kind: "TXT",
            fqdn: format!("mail._domainkey.{domain}."),
            relative_name: Some("mail._domainkey".into()),
            value: value.clone(),
            priority: None,
        };
        for (hostname, shared) in [
            ("mx.example.org", false),
            ("example.org", false),
            ("mx.eu.example.org", false),
            ("mx.example.net", true),
            ("mx.notexample.org", true),
        ] {
            let settings = DnsSettings {
                hostname: hostname.into(),
                ipv4: Some("8.8.8.8".parse().unwrap()),
                ipv6: Some("2606:4700::1".parse().unwrap()),
                ipv6_confirmed: true,
            };
            let plan = DnsPlan::new(domain.into(), true, Some(settings), Some(key.clone()), None);
            let zone = plan.zone_file().unwrap();
            if let Some(unbound) = std::env::var_os("RMAIL_TEST_UNBOUND") {
                use std::{
                    io::Write,
                    process::{Command, Stdio},
                };
                let mut check = Command::new(if cfg!(windows) { "python" } else { "python3" })
                    .arg(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../tests/dns_zone.py"
                    ))
                    .arg(serde_json::to_string(&plan).unwrap())
                    .arg(unbound)
                    .stdin(Stdio::piped())
                    .spawn()
                    .unwrap();
                check
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(zone.as_bytes())
                    .unwrap();
                assert!(check.wait().unwrap().success());
            }
            let (origin, sets) = Parser::new(zone, None, None).parse().unwrap();
            assert_eq!(origin.to_ascii(), "example.org.");
            assert_eq!(sets.len(), if shared { 2 } else { 4 });
            for set in sets.values() {
                let record = set.records_without_rrsigs().next().unwrap();
                assert_eq!(record.ttl(), plan.ttl_seconds);
                match record.data() {
                    RData::MX(mx) => {
                        assert_eq!(record.name(), &origin);
                        assert_eq!(mx.preference(), 10);
                        assert_eq!(mx.exchange().to_ascii(), format!("{hostname}."));
                    }
                    RData::TXT(txt) => {
                        assert_eq!(record.name().to_ascii(), key.fqdn);
                        assert_eq!(txt.txt_data().len(), 2);
                        assert_eq!(txt.txt_data().concat(), value.as_bytes());
                    }
                    RData::A(_) | RData::AAAA(_) => {
                        assert!(!shared);
                        assert_eq!(record.name().to_ascii(), format!("{hostname}."));
                        assert!(matches!(
                            record.data().to_string().as_str(),
                            "8.8.8.8" | "2606:4700::1"
                        ));
                    }
                    other => panic!("Unexpected exported record: {other}"),
                }
            }
        }
    }

    #[test]
    fn zone_export_preserves_txt_octets_in_a_single_record() {
        let mut plan = DnsPlan::new(
            "example.com".into(),
            true,
            Some(DnsSettings {
                hostname: "mx.example.com".into(),
                ipv4: None,
                ipv6: None,
                ipv6_confirmed: false,
            }),
            None,
            None,
        );
        let prefix = "x".repeat(254);
        for (value, expected) in [
            (String::new(), String::from(r#""""#)),
            ("x".repeat(255), format!("\"{}x\"", prefix)),
            (
                format!("{prefix}é\"\\\n"),
                format!(r#""{prefix}\195" "\169\"\\\010""#),
            ),
        ] {
            plan.records = vec![DnsRecord {
                kind: "TXT",
                fqdn: "key.example.com.".into(),
                relative_name: Some("key".into()),
                value,
                priority: None,
            }];
            assert_eq!(
                plan.zone_file().unwrap(),
                format!("$ORIGIN example.com.\n$TTL 3600\nkey IN TXT {expected}\n")
            );
        }
        // 65,279 content octets and 256 length octets fill the RDATA field.
        plan.records[0].value = "a".repeat(65_279);
        assert!(plan.zone_file().is_ok());
        plan.records[0].value.push('a');
        assert!(matches!(plan.zone_file(), Err(Error::Size)));
    }
}
