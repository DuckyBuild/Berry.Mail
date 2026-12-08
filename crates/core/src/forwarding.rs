//! Local delivery and optional forwarding to a confirmed external mailbox.
use super::{
    Error, Id, MailCore, Records, Result, SessionToken, Store, normalize_recipient, valid_hostname,
};

#[derive(Default, serde::Serialize)]
pub struct Destination {
    pub enabled: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub domain_verification_required: bool,
    pub verified: Option<String>,
    pub pending: Option<String>,
    pub expires_at: Option<i64>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ForwardingPolicy {
    pub(super) require_domain_proof: bool,
}

impl ForwardingPolicy {
    fn permits(&self, db: &dyn Records, account: Id) -> Result<bool> {
        Ok(!self.require_domain_proof
            || db
                .forwarding_ownership(db.account_domain(account)?)?
                .permitted)
    }

    fn authorize(&self, db: &dyn Records, account: Id) -> Result<()> {
        if self.permits(db, account)? {
            Ok(())
        } else {
            Err(Error::ForwardingDomainUnverified)
        }
    }
}

// Skip folding whitespace and balanced RFC 5322 comments around the keyword.
fn after_comments(mut value: &[u8]) -> Option<&[u8]> {
    loop {
        value = value.trim_ascii_start();
        let Some(comment) = value.strip_prefix(b"(") else {
            return Some(value);
        };
        let mut depth = 1;
        let mut bytes = comment.iter();
        while depth > 0 {
            match bytes.next()? {
                b'(' => depth += 1,
                b')' => depth -= 1,
                b'\\' => {
                    bytes.next()?;
                }
                _ => {}
            }
        }
        value = bytes.as_slice();
    }
}

fn submitted_manually(value: &[u8]) -> bool {
    let Some((keyword, tail)) = after_comments(value).and_then(|s| s.split_at_checked(2)) else {
        return false;
    };
    keyword.eq_ignore_ascii_case(b"no")
        && after_comments(tail).is_some_and(|rest| rest.is_empty() || rest.starts_with(b";"))
}

pub(super) fn can_forward(headers: &[u8]) -> bool {
    // A field includes continuation lines beginning with space or tab.
    let mut fields =
        headers.chunk_by(|left, right| *left != b'\n' || matches!(right, b' ' | b'\t'));
    !fields.any(|field| {
        let Some(index) = field.iter().position(|b| *b == b':') else {
            return false;
        };
        let name = field[..index].trim_ascii_end();
        if name.eq_ignore_ascii_case(b"Auto-Submitted") {
            return !submitted_manually(&field[index + 1..]);
        }
        name.eq_ignore_ascii_case(b"X-RMail-Forwarded")
    })
}

/// Track distinct local copies and remote deliveries for one SMTP envelope.
#[derive(Default)]
pub(super) struct LocalDelivery<'a> {
    policy: ForwardingPolicy,
    sender: &'a str,
    forwardable: bool,
    quarantine: bool,
    content_score: u8,
    inboxes: std::collections::BTreeSet<Id>,
    remote: std::collections::BTreeSet<String>,
}

impl<'a> LocalDelivery<'a> {
    pub(super) fn new(
        policy: ForwardingPolicy,
        sender: &'a str,
        forwardable: bool,
        dmarc: Option<&super::DmarcCheck>,
        content_score: u8,
    ) -> Self {
        Self {
            policy,
            sender,
            forwardable,
            content_score,
            quarantine: dmarc.is_some_and(|check| {
                check.status == super::DmarcStatus::Fail
                    && matches!(check.policy.as_deref(), Some("quarantine" | "reject"))
            }),
            ..Self::default()
        }
    }

    pub(super) fn enqueue_direct(
        &mut self,
        db: &dyn Records,
        principal: Id,
        original: &str,
        address: String,
    ) -> Result<()> {
        db.enqueue(principal, original, self.sender, &address)?;
        self.remote.insert(address);
        Ok(())
    }

    pub(super) fn append(
        &mut self,
        db: &dyn Records,
        inbox: Id,
        original: &str,
        bytes: i64,
    ) -> Result<()> {
        if !self.inboxes.insert(inbox) {
            return Ok(());
        }
        let sender = self.sender.to_ascii_lowercase();
        let folder = db.filter_inbox(inbox, &sender, self.quarantine, self.content_score)?;
        db.append(folder, original, bytes)?;
        if folder != inbox {
            db.count_spam_delivery(inbox)?;
            return Ok(());
        }
        if !self.forwardable {
            return Ok(());
        }
        let owner = db.mailbox_owner(inbox)?;
        let account = db.owned_account(owner)?;
        let route = db.destination(account)?;
        if let Some(target) = route.verified.filter(|_| route.enabled)
            && self.policy.permits(db, account)?
        {
            let (_, domain) = target.rsplit_once('@').ok_or(Error::Integrity)?;
            if !db.hosted_domain(domain)? && self.remote.insert(target.clone()) {
                db.charge_submission(owner, 1)?;
                db.enqueue(owner, original, &db.primary_address(account)?, &target)?;
                db.mark_forwarded(original, &target, self.sender)?;
            }
        }
        Ok(())
    }
}

pub trait DestinationRecords {
    fn set_forward_route(&self, account: Id, destination: Option<&str>) -> Result<()>;
    fn mark_forwarded(&self, original: &str, recipient: &str, sender: &str) -> Result<()>;
    fn destination(&self, account: Id) -> Result<Destination>;
    fn request_destination(&self, account: Id, address: &str, digest: &[u8]) -> Result<()>;
    fn cancel_destination_request(&self, account: Id, address: &str) -> Result<()>;
    fn clear_destination(&self, account: Id) -> Result<()>;
    fn confirm_destination(&self, account: Id, digest: &[u8]) -> Result<()>;
}

impl<S: Store> MailCore<S> {
    pub fn require_verified_forwarding_domain(mut self, required: bool) -> Self {
        self.2 = ForwardingPolicy {
            require_domain_proof: required,
        };
        self
    }

    pub fn destination(&self, session: &SessionToken) -> Result<Destination> {
        let policy = self.2;
        self.authorized(session, move |db, actor| {
            let account = db.owned_account(actor)?;
            let mut destination = db.destination(account)?;
            destination.domain_verification_required = !policy.permits(db, account)?;
            destination.enabled &= !destination.domain_verification_required;
            Ok(destination)
        })
    }

    pub fn request_destination(&self, session: &SessionToken, address: &str) -> Result<()> {
        let address = normalize_recipient(address.trim())?;
        let (_, domain) = address.rsplit_once('@').ok_or(Error::Invalid)?;
        if address.len() > 254 || !valid_hostname(domain) || !domain.contains('.') {
            return Err(Error::Invalid);
        }
        let domain = domain.to_string();
        let policy = self.2;
        let sender = self.authorized(session, move |db, actor| {
            let account = db.owned_account(actor)?;
            policy.authorize(db, account)?;
            db.primary_address(account)
        })?;
        let code = SessionToken::generate();
        let hash = code.digest();
        let date = httpdate::fmt_http_date(std::time::SystemTime::now()).replace("GMT", "+0000");
        let message = format!(
            "Return-Path: <{sender}>\r\nFrom: <{sender}>\r\nTo: <{address}>\r\nDate: {date}\r\nSubject: Confirm Blueberry Mail forwarding destination\r\nAuto-Submitted: auto-generated\r\nContent-Type: text/plain; charset=us-ascii\r\n\r\nA forwarding destination was requested for {sender}.\r\nEnter this code in that account within 30 minutes:\r\n{}\r\nIf you did not request this, you can ignore this message.\r\n",
            code.bearer()
        );
        let staged = self.0.stage(message.as_bytes())?;
        let digest = session.digest();
        self.0.publish(staged, move |db, original, _| {
            let actor = db.principal(&digest)?;
            let account = db.owned_account(actor)?;
            if db.primary_address(account)? != sender || db.hosted_domain(&domain)? {
                return Err(Error::Invalid);
            }
            policy.authorize(db, account)?;
            db.request_destination(account, &address, &hash)?;
            db.charge_submission(actor, 1)?;
            db.enqueue(actor, original, &sender, &address)
        })
    }

    pub fn set_forward_route(&self, session: &SessionToken, address: Option<String>) -> Result<()> {
        let policy = self.2;
        self.authorized(session, move |db, actor| {
            let account = db.owned_account(actor)?;
            if address.is_some() {
                policy.authorize(db, account)?;
            }
            db.set_forward_route(account, address.as_deref())
        })
    }

    pub fn cancel_destination_request(
        &self,
        session: &SessionToken,
        address: String,
    ) -> Result<()> {
        self.authorized(session, move |db, actor| {
            db.cancel_destination_request(db.owned_account(actor)?, &address)
        })
    }

    pub fn clear_destination(&self, session: &SessionToken) -> Result<()> {
        self.authorized(session, |db, actor| {
            db.clear_destination(db.owned_account(actor)?)
        })
    }

    pub fn confirm_destination(&self, session: &SessionToken, code: String) -> Result<()> {
        if code.len() != 64 || !code.bytes().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(Error::Invalid);
        }
        let digest = SessionToken::from_bearer(code).digest();
        let policy = self.2;
        self.authorized(session, move |db, actor| {
            let account = db.owned_account(actor)?;
            policy.authorize(db, account)?;
            db.confirm_destination(account, &digest)
        })
    }
}
