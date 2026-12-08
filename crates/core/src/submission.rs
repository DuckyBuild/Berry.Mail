use super::*;
use mail_parser::{HeaderName, MessageParser};
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Seek, SeekFrom},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    #[default]
    DirectMx,
    Relay,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct DeliveryModes {
    pub default_delivery: DeliveryMode,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub domain_delivery: std::collections::BTreeMap<String, DeliveryMode>,
}

impl DeliveryModes {
    pub fn for_domain(&self, domain: &str) -> DeliveryMode {
        self.domain_delivery
            .get(domain)
            .copied()
            .unwrap_or(self.default_delivery)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuePolicy {
    pub initial_minutes: u32,
    pub maximum_minutes: u32,
    pub lifetime_days: u32,
}

impl Default for QueuePolicy {
    fn default() -> Self {
        Self {
            initial_minutes: 30,
            maximum_minutes: 240,
            lifetime_days: 5,
        }
    }
}

impl QueuePolicy {
    pub fn validate(self) -> Result<Self> {
        if !(1..=30).contains(&self.lifetime_days)
            || self.initial_minutes == 0
            || self.maximum_minutes < self.initial_minutes
            || self.maximum_minutes > self.lifetime_days * 1440
        {
            return Err(Error::Invalid);
        }
        Ok(self)
    }

    pub fn delay_seconds(self, attempt: u32) -> i64 {
        let minutes = i64::from(self.initial_minutes) << attempt.saturating_sub(1).min(16);
        60 * minutes.min(i64::from(self.maximum_minutes))
    }
}

#[derive(Clone, Debug)]
pub struct DeliveryJob {
    pub id: Id,
    pub original: String,
    pub sender: String,
    pub recipient: String,
    pub attempt: u32,
    pub original_sender: Option<String>,
}
#[derive(Debug, serde::Serialize)]
pub struct QueueEntry {
    pub id: Id,
    pub sender: String,
    pub recipient: String,
    pub state: String,
    pub attempts: u32,
    pub created: i64,
    pub last_attempt_at: Option<i64>,
    pub due: i64,
    pub last_code: Option<u16>,
    pub failure_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_temporary_status: Option<String>,
    pub expires: i64,
    pub failure_notice: Option<FailureNoticeStatus>,
}

/// Narrows the delivery queue. Values are already validated and normalized.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct QueueFilter {
    pub state: Option<String>,
    pub recipient: Option<String>,
    /// Hosted domain name the sender address must end in.
    pub sender_domain: Option<String>,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum FailureNoticeStatus {
    Pending,
    Deferred { retry_at: i64 },
    Delivered,
}
pub struct FailureNotice {
    pub arrived_at: i64,
    pub last_attempt_at: Option<i64>,
    pub job: Id,
    pub attempt: u32,
    pub original: String,
    pub inbox: Id,
    pub sender: String,
    pub recipient: String,
    pub code: Option<u16>,
    pub status: String,
    pub last_temporary_status: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub enum DeliveryOutcome {
    Delivered(u16),
    Temporary(Option<u16>),
    TemporaryWithStatus {
        code: u16,
        subject: u8,
        detail: u8,
    },
    Permanent(u16),
    PermanentWithStatus {
        code: Option<u16>,
        subject: u8,
        detail: u8,
    },
}

pub(super) fn owned_sender(db: &dyn Records, principal: Id, sender: &str) -> Result<()> {
    let mailbox = db
        .local_inbox(&sender.to_ascii_lowercase(), InboxLookup::Sender)
        .map_err(|e| {
            if matches!(e, Error::Missing) {
                Error::Denied
            } else {
                e
            }
        })?;
    require(db.mailbox_owner(mailbox)? == principal)
}

fn recipient_route(db: &dyn Records, recipient: &str) -> Result<Option<Id>> {
    let (_, domain) = recipient.rsplit_once('@').ok_or(Error::Invalid)?;
    if db.hosted_domain(domain)? {
        return db
            .local_inbox(&recipient.to_ascii_lowercase(), InboxLookup::Recipient)
            .map(Some);
    }
    Ok(None)
}

/// Split a draft's bare mailbox list without changing the SMTP envelope spelling.
fn draft_recipients(field: &str) -> Result<Vec<String>> {
    if field.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut recipients = Vec::new();
    let mut start = 0;
    let mut closing = None;
    let mut bytes = field.bytes().enumerate();
    while let Some((index, byte)) = bytes.next() {
        match (closing, byte) {
            (Some(b'"'), b'\\') => {
                bytes.next();
            }
            (Some(end), ch) if end == ch => closing = None,
            (None, b'"') => closing = Some(b'"'),
            (None, b'[') => closing = Some(b']'),
            (None, b',') => {
                recipients.push(normalize_recipient(field[start..index].trim())?);
                start = index + 1;
            }
            _ => {}
        }
    }
    if closing.is_some() {
        return Err(Error::Invalid);
    }
    recipients.push(normalize_recipient(field[start..].trim())?);
    Ok(recipients)
}

/// Keep body data streaming while parsing a bounded header block for author authorization.
fn read_headers(input: &mut impl BufRead) -> Result<(Vec<u8>, BTreeSet<String>)> {
    const LIMIT: usize = 128 * 1024;
    let mut headers = Vec::new();
    loop {
        let start = headers.len();
        let read = input
            .take((LIMIT - start + 1) as u64)
            .read_until(b'\n', &mut headers)
            .map_err(|_| Error::Storage)?;
        if headers.len() > LIMIT {
            return Err(Error::Size);
        }
        if read == 0 || !headers[start..].ends_with(b"\r\n") {
            return Err(Error::Invalid);
        }
        let line = &headers[start..headers.len() - 2];
        if line.is_empty() {
            break;
        }
        if line.len() > 998 || line.iter().any(|b| b.is_ascii_control() && *b != b'\t') {
            return Err(Error::Invalid);
        }
        if line.starts_with(b" ") || line.starts_with(b"\t") {
            if start == 0 {
                return Err(Error::Invalid);
            }
        } else {
            let end = line.iter().position(|b| *b == b':').ok_or(Error::Invalid)?;
            if end == 0 || !line[..end].iter().all(u8::is_ascii_graphic) {
                return Err(Error::Invalid);
            }
        }
    }
    let message = MessageParser::default()
        .parse_headers(&headers)
        .ok_or(Error::Invalid)?;
    if message.header_values(HeaderName::From).count() != 1
        || message.header_values(HeaderName::Sender).count() > 1
        || message
            .header_values(HeaderName::ReturnPath)
            .next()
            .is_some()
    {
        return Err(Error::Invalid);
    }
    let mut authors = BTreeSet::new();
    for name in [
        HeaderName::From,
        HeaderName::Sender,
        HeaderName::ResentFrom,
        HeaderName::ResentSender,
    ] {
        for value in message.header_values(name) {
            let addresses = value.as_address().ok_or(Error::Invalid)?;
            let mut iter = addresses.iter().peekable();
            if iter.peek().is_none() {
                return Err(Error::Invalid);
            }
            for address in iter {
                authors.insert(
                    address
                        .address()
                        .ok_or(Error::Invalid)?
                        .to_ascii_lowercase(),
                );
            }
        }
    }
    Ok((headers, authors))
}

#[derive(Clone, Copy)]
enum SubmissionSource {
    Smtp,
    Draft(Id, i64),
    AdminAccount(Id),
}
impl SubmissionSource {
    fn principal(self, db: &dyn Records, actor: Id) -> Result<Id> {
        if let Self::AdminAccount(account) = self {
            require(db.server_admin(actor)?)?;
            db.account_owner(account)
        } else {
            Ok(actor)
        }
    }
}

impl<S: Store> MailCore<S> {
    pub fn check_sender(&self, session: &SessionToken, sender: &str) -> Result<()> {
        let sender = sender.to_owned();
        self.authorized(session, move |db, p| owned_sender(db, p, &sender))
    }

    pub fn check_submission_recipient(
        &self,
        session: &SessionToken,
        recipient: &str,
    ) -> Result<()> {
        let address = normalize_recipient(recipient)?;
        self.authorized(session, move |db, _| {
            recipient_route(db, &address).map(|_| ())
        })
    }

    pub fn submit(
        &self,
        session: &SessionToken,
        sender: &str,
        recipients: Vec<String>,
        stream: impl Read,
    ) -> Result<()> {
        self.submit_message(session, sender, recipients, stream, SubmissionSource::Smtp)
    }

    pub fn admin_send_markdown(
        &self,
        session: &SessionToken,
        account: Id,
        to: String,
        subject: String,
        markdown: String,
        html: Option<String>,
    ) -> Result<()> {
        let sender = self.authorized(session, move |db, actor| {
            require(db.server_admin(actor)?)?;
            let address = db.primary_address(account)?;
            owned_sender(db, db.account_owner(account)?, &address)?;
            Ok(address)
        })?;
        let content = DraftContent {
            to,
            subject,
            markdown,
            ..Default::default()
        };
        content.validate()?;
        if html
            .as_ref()
            .is_some_and(|h| h.len() > super::drafts::MAX_DRAFT_BYTES)
        {
            return Err(Error::Size);
        }
        let recipients = draft_recipients(&content.to)?;
        if recipients.is_empty() || recipients.len() > 100 {
            return Err(Error::Invalid);
        }
        let mut file = tempfile::tempfile().map_err(|_| Error::Storage)?;
        let body = rmail_markdown::OutgoingMessage {
            source: &content.markdown,
            plain_text: false,
            sender: &sender,
            to: recipients.clone(),
            cc: Vec::new(),
            subject: &content.subject,
            references: &[],
        };
        let output = std::io::BufWriter::new(&mut file);
        match html {
            Some(html) => rmail_markdown::MessageWriter::begin_document(output, body, &html),
            None => rmail_markdown::MessageWriter::begin(output, body, false),
        }
        .and_then(|writer| writer.finish())
        .map_err(|_| Error::Storage)?;
        file.rewind().map_err(|_| Error::Storage)?;
        self.submit_message(
            session,
            &sender,
            recipients,
            file,
            SubmissionSource::AdminAccount(account),
        )
    }

    fn draft_for_mime(
        &self,
        session: &SessionToken,
        id: Id,
        revision: i64,
    ) -> Result<(String, Draft)> {
        if revision <= 0 {
            return Err(Error::Invalid);
        }
        self.authorized(session, move |db, p| {
            let account = db.owned_account(p)?;
            let draft = db.draft(account, id)?;
            if draft.revision != revision {
                return Err(Error::Conflict);
            }
            let sender = if draft.content.from.is_empty() {
                db.primary_address(account)?
            } else {
                draft.content.from.clone()
            };
            Ok((sender, draft))
        })
    }

    pub fn send_draft(&self, session: &SessionToken, id: Id, revision: i64) -> Result<()> {
        let (sender, draft) = self.draft_for_mime(session, id, revision)?;
        self.check_sender(session, &sender)?;
        let content = &draft.content;
        let to = draft_recipients(&content.to)?;
        let cc = draft_recipients(&content.cc)?;
        let mut recipients = draft_recipients(&content.bcc)?;
        recipients.extend(to.iter().chain(&cc).cloned());
        if recipients.is_empty() || recipients.len() > 100 {
            return Err(Error::Invalid);
        }
        let message = self.draft_file(session, &draft, &sender, to, cc, None)?;
        self.submit_message(
            session,
            &sender,
            recipients,
            message,
            SubmissionSource::Draft(id, revision),
        )
    }

    pub fn draft_mime(&self, session: &SessionToken, id: Id, revision: i64) -> Result<File> {
        let (sender, draft) = self.draft_for_mime(session, id, revision)?;
        let mut unfinished = Vec::new();
        let mut parse = |name, value: &String| match draft_recipients(value) {
            Ok(addresses) => addresses,
            Err(_) => {
                unfinished.push((name, value.clone()));
                Vec::new()
            }
        };
        let content = &draft.content;
        let to = parse("To", &content.to);
        let cc = parse("Cc", &content.cc);
        let bcc = parse("Bcc", &content.bcc);
        self.draft_file(
            session,
            &draft,
            &sender,
            to,
            cc,
            Some(rmail_markdown::DraftHeaders { bcc, unfinished }),
        )
    }

    fn draft_file(
        &self,
        session: &SessionToken,
        draft: &Draft,
        sender: &str,
        to: Vec<String>,
        cc: Vec<String>,
        private: Option<rmail_markdown::DraftHeaders>,
    ) -> Result<File> {
        let content = &draft.content;
        let id = draft.id;
        let revision = draft.revision;
        let mut message = tempfile::tempfile().map_err(|_| Error::Storage)?;
        let output = std::io::BufWriter::new(&mut message);
        let body = rmail_markdown::OutgoingMessage {
            source: &content.markdown,
            plain_text: content.plain_text,
            sender,
            to,
            cc,
            subject: &content.subject,
            references: &content.references,
        };
        let has_files = !draft.attachments.is_empty();
        let mut writer = match private {
            Some(headers) => {
                rmail_markdown::MessageWriter::begin_draft(output, body, has_files, headers)
            }
            None => rmail_markdown::MessageWriter::begin(output, body, has_files),
        }
        .map_err(|_| Error::Storage)?;
        for attachment in &draft.attachments {
            let file_id = attachment.id;
            let bytes = self.authorized(session, move |db, p| {
                db.attachment_bytes(db.owned_account(p)?, id, revision, file_id)
            })?;
            writer
                .attach(&attachment.name, &bytes)
                .map_err(|_| Error::Storage)?;
        }
        writer.finish().map_err(|_| Error::Storage)?;
        message.rewind().map_err(|_| Error::Storage)?;
        Ok(message)
    }

    fn submit_message(
        &self,
        session: &SessionToken,
        sender: &str,
        recipients: Vec<String>,
        stream: impl Read,
        source: SubmissionSource,
    ) -> Result<()> {
        let from = sender.to_owned();
        self.authorized(session, move |db, actor| {
            owned_sender(db, source.principal(db, actor)?, &from)
        })?;
        if recipients.is_empty() || recipients.len() > 100 {
            return Err(Error::Invalid);
        }
        let recipients = recipients
            .iter()
            .map(|r| normalize_recipient(r))
            .collect::<Result<BTreeSet<_>>>()?;
        let sender = sender.to_ascii_lowercase();
        let digest = session.digest();
        let mut input = BufReader::new(stream);
        let (headers, mut authors) = read_headers(&mut input)?;
        let forwardable = forwarding::can_forward(&headers);
        let policy = self.2;
        authors.insert(sender.clone());
        let return_path = format!("Return-Path: <{sender}>\r\n");
        let staged = self
            .0
            .stage(return_path.as_bytes().chain(&headers[..]).chain(input))?;
        self.0.publish(staged, move |db, original, bytes| {
            let principal = source.principal(db, db.principal(&digest)?)?;
            for author in authors {
                owned_sender(db, principal, &author)?;
            }
            if let SubmissionSource::Draft(id, revision) = source {
                let account = db.owned_account(principal)?;
                db.mark_reply_answered(account, id)?;
                db.discard_draft(account, id, revision)?;
            }
            if !matches!(source, SubmissionSource::Smtp) {
                let account = db.owned_account(principal)?;
                let mailbox = db.ensure_folder(account, "Sent")?;
                db.append_entry(mailbox, original, bytes, 1, None)?;
            }
            db.charge_submission(principal, recipients.len() as i64)?;
            let mut local = forwarding::LocalDelivery::new(policy, &sender, forwardable, None, 0);
            let mut inboxes = Vec::new();
            for address in recipients {
                if let Some(inbox) = recipient_route(db, &address)? {
                    inboxes.push(inbox);
                } else {
                    local.enqueue_direct(db, principal, original, address)?;
                }
            }
            for inbox in inboxes {
                local.append(db, inbox, original, bytes)?;
            }
            let (_, domain) = sender.rsplit_once('@').ok_or(Error::Integrity)?;
            db.count_message(super::MailTraffic::Submitted, &[domain])
        })
    }

    pub fn queue_entries(
        &self,
        session: &SessionToken,
        after: Id,
        limit: u16,
    ) -> Result<Vec<QueueEntry>> {
        if after < 0 || !(1..=500).contains(&limit) {
            return Err(Error::Invalid);
        }
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            db.queue_entries(after, limit, &QueueFilter::default())
        })
    }
    pub fn queue_page(
        &self,
        session: &SessionToken,
        after: Id,
        limit: u16,
    ) -> Result<DirectoryPage<QueueEntry>> {
        self.filtered_queue_page(session, after, limit, None, None, None)
    }

    pub fn filtered_queue_page(
        &self,
        session: &SessionToken,
        after: Id,
        limit: u16,
        state: Option<String>,
        recipient: Option<String>,
        domain: Option<Id>,
    ) -> Result<DirectoryPage<QueueEntry>> {
        directory::validate(after, limit)?;
        if state.as_deref().is_some_and(|s| {
            !matches!(
                s,
                "pending" | "sending" | "delivered" | "failed" | "cancelled" | "active"
            )
        }) {
            return Err(Error::Invalid);
        }
        let rows = self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            let mut filter = queue_filter(db, recipient.as_deref(), domain)?;
            filter.state = state;
            db.queue_entries(after, limit + 1, &filter)
        })?;
        Ok(directory::page(rows, limit, |entry| entry.id))
    }
    /// Per-state totals for the queue tabs, under the same recipient and domain filter as the list.
    pub fn queue_counts(
        &self,
        session: &SessionToken,
        recipient: Option<String>,
        domain: Option<Id>,
    ) -> Result<QueueCounts> {
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            db.queue_counts(&queue_filter(db, recipient.as_deref(), domain)?)
        })
    }
    pub fn queue_policy(&self, session: &SessionToken) -> Result<QueuePolicy> {
        self.authorized(session, |db, p| {
            require(db.server_admin(p)?)?;
            db.queue_policy()
        })
    }
    pub fn set_queue_policy(&self, session: &SessionToken, policy: QueuePolicy) -> Result<()> {
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            policy.validate()?;
            if db.queue_policy()? != policy {
                db.set_queue_policy(policy)?;
                db.record_change(p, AdminChange::QueuePolicyChanged(policy))?;
            }
            Ok(())
        })
    }
    pub fn retry_delivery(&self, session: &SessionToken, id: Id) -> Result<()> {
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            db.retry_delivery(id)?;
            db.record_change(p, AdminChange::DeliveryRetryRequested(id))
        })
    }
    pub fn cancel_delivery(&self, session: &SessionToken, id: Id) -> Result<()> {
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            db.cancel_delivery(id)?;
            db.record_change(p, AdminChange::DeliveryCancelled(id))
        })
    }

    /// Trusted queue-worker interface. The attempt number fences stale completions.
    pub fn claim_delivery(&self) -> Result<Option<DeliveryJob>> {
        self.0.transaction(|db| db.claim_delivery())
    }
    pub fn prepare_delivery(&self, job: &DeliveryJob) -> Result<(File, String)> {
        let mut file = self.delivery_body(job)?;
        if job.original_sender.is_some() {
            // Preserve the original author's signatures on externally supplied mail.
            return Ok((file, String::from("X-RMail-Forwarded: yes\r\n")));
        }
        let header = match job.sender.rsplit_once('@') {
            Some((_, domain)) => self
                .0
                .sign_delivery(&domain.to_ascii_lowercase(), &mut file)?,
            None => String::new(),
        };
        Ok((file, header))
    }
    pub fn delivery_body(&self, job: &DeliveryJob) -> Result<File> {
        let mut reader = BufReader::new(self.0.open_verified_original(&job.original)?);
        let mut first = Vec::new();
        (&mut reader)
            .take(512)
            .read_until(b'\n', &mut first)
            .map_err(|_| Error::Storage)?;
        if first
            != format!(
                "Return-Path: <{}>\r\n",
                job.original_sender.as_ref().unwrap_or(&job.sender)
            )
            .as_bytes()
        {
            return Err(Error::Integrity);
        }
        let offset = reader.stream_position().map_err(|_| Error::Storage)?;
        let mut file = reader.into_inner();
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| Error::Storage)?;
        Ok(file)
    }
    /// Store the notice and mark it delivered together so restart cannot duplicate it.
    pub fn report_delivery_failure(&self, hostname: &str) -> Result<()> {
        if !valid_hostname(hostname) {
            return Err(Error::Invalid);
        }
        let Some(notice) = self.0.transaction(|db| db.pending_notice())? else {
            return Ok(());
        };
        let date = httpdate::fmt_http_date(std::time::SystemTime::now()).replace("GMT", "+0000");
        let arrival_date = mail_parser::DateTime::from_timestamp(notice.arrived_at).to_rfc822();
        let id = notice.job;
        let attempt = notice.attempt;
        let boundary = format!("rmail-{id}-{}", notice.original);
        let recipient = &notice.recipient;
        let sender = &notice.sender;
        let status = &notice.status;
        // Correlation is optional: a missing original must not suppress the notice.
        let headers = self
            .0
            .open_original(&notice.original)
            .ok()
            .and_then(|file| read_header_block(file).ok().flatten());
        let parsed = headers
            .as_deref()
            .and_then(|raw| MessageParser::default().parse_headers(raw));
        let parent = parsed
            .as_ref()
            .and_then(|message| message.message_id())
            .filter(|id| drafts::valid_message_id(id));
        let thread_headers = parent
            .map(|id| format!("In-Reply-To: <{id}>\r\nReferences: <{id}>\r\n"))
            .unwrap_or_default();
        let reason = match status.as_str() {
            "5.1.1" => "The destination mailbox does not exist.",
            "5.1.2" => "The destination domain is invalid or does not exist.",
            "5.1.3" => "The recipient address has invalid syntax.",
            "5.1.10" => "The destination domain does not accept email.",
            "5.4.6" => "A mail routing loop was detected.",
            "5.2.2" => "The destination mailbox is full.",
            "5.2.3" => "The message exceeds the size limit for the destination mailbox.",
            "5.3.4" => "The message is too large for the destination mail system.",
            "5.6.0" => "The message content could not be delivered in its current format.",
            "5.7.1" => {
                "The destination refused delivery under its security or authorization policy."
            }
            "5.4.7" => "The delivery retry period expired.",
            _ => "The delivery attempt ended in a permanent failure.",
        };
        let reply = notice.code.map(|code| match &notice.last_temporary_status {
            Some(status) => format!("{code} {status}"),
            None => code.to_string(),
        });
        let last_code = reply
            .as_ref()
            .map(|code| format!("Last delivery code: {code}\r\n"))
            .unwrap_or_default();
        let diagnostic = reply
            .as_ref()
            .map(|code| format!("Diagnostic-Code: smtp; {code}\r\n"))
            .unwrap_or_default();
        let (attempt_text, attempt_field) = notice
            .last_attempt_at
            .map(|timestamp| {
                let date = mail_parser::DateTime::from_timestamp(timestamp).to_rfc822();
                (
                    format!("Last delivery attempt: {date}\r\n"),
                    format!("Last-Attempt-Date: {date}\r\n"),
                )
            })
            .unwrap_or_default();
        let report = format!(
            concat!(
                "Return-Path: <>\r\nFrom: Mail Delivery System <mailer-daemon@{hostname}>\r\nTo: <{sender}>\r\n",
                "Date: {date}\r\nMessage-ID: <{boundary}.{attempt}@{hostname}>\r\nSubject: Delivery failed\r\n",
                "{thread_headers}Auto-Submitted: auto-generated\r\nMIME-Version: 1.0\r\n",
                "Content-Type: multipart/report; report-type=delivery-status; boundary=\"{boundary}\"\r\n\r\n",
                "--{boundary}\r\nContent-Type: text/plain; charset=us-ascii\r\n\r\n",
                "Delivery to {recipient} failed.\r\n{reason}\r\n{last_code}Accepted for delivery: {arrival_date}\r\n{attempt_text}",
                "--{boundary}\r\nContent-Type: message/delivery-status\r\n\r\nReporting-MTA: dns; {hostname}\r\nArrival-Date: {arrival_date}\r\n\r\n",
                "Final-Recipient: rfc822; {recipient}\r\nAction: failed\r\nStatus: {status}\r\n{diagnostic}{attempt_field}",
                "\r\n--{boundary}--\r\n"
            ),
            hostname = hostname,
            sender = sender,
            date = date,
            boundary = boundary,
            attempt = attempt,
            recipient = recipient,
            status = status,
            arrival_date = arrival_date,
            attempt_text = attempt_text,
            attempt_field = attempt_field,
            reason = reason,
            last_code = last_code,
            thread_headers = thread_headers,
            diagnostic = diagnostic
        );
        let staged = self.0.stage(report.as_bytes())?;
        let result = match self.0.publish(staged, move |db, original, bytes| {
            db.record_notice(id, attempt, true)?;
            db.append(notice.inbox, original, bytes)?;
            Ok(())
        }) {
            Err(Error::Quota) => self
                .0
                .transaction(move |db| db.record_notice(id, attempt, false)),
            other => other,
        };
        // An administrator can retry the job while the notice is being staged.
        match result {
            Err(Error::Missing) => Ok(()),
            other => other,
        }
    }

    pub fn finish_delivery(&self, job: DeliveryJob, outcome: DeliveryOutcome) -> Result<()> {
        self.0
            .transaction(move |db| db.finish_delivery(&job, outcome))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_recipient_lists_validate_every_address() {
        assert!(draft_recipients("  ").unwrap().is_empty());
        for field in [
            ",one@example.org",
            "one@example.org,",
            "one@example.org, ,two@example.org",
            r#"one@example.org, "unfinished,two@example.org"#,
            r#""one,two"@example.org, missing-domain"#,
        ] {
            assert!(
                matches!(draft_recipients(field), Err(Error::Invalid)),
                "{field}"
            );
        }
        assert_eq!(
            draft_recipients(r#""one,two"@EXAMPLE.ORG, next@[IPv6:::1]"#).unwrap(),
            [r#""one,two"@example.org"#, "next@[ipv6:::1]"]
        );
    }
}

/// Validates the queue list's recipient and sender-domain filter. The domain must be hosted here.
fn queue_filter(
    db: &dyn Records,
    recipient: Option<&str>,
    domain: Option<Id>,
) -> Result<QueueFilter> {
    Ok(QueueFilter {
        state: None,
        recipient: recipient.map(normalize_recipient).transpose()?,
        sender_domain: domain
            .map(|id| db.domain_name(id).map(|name| name.to_ascii_lowercase()))
            .transpose()?,
    })
}
