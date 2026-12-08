use super::{Cmd, Failure, Result, fetch, wire};
use imap_codec::imap_types::{
    flag::{StoreResponse, StoreType},
    sequence::SequenceSet,
};
use rmail_core::{Entry, FlagChange, Id, MailCore, SessionToken, Store, Transfer};
use std::{collections::HashSet, io::Write};

pub struct Selection {
    pub id: Id,
    pub entries: Vec<Entry>,
    pub readonly: bool,
    pub membership_revision: u64,
    pub recent: HashSet<u32>,
}
impl Selection {
    pub fn refresh<S: Store>(
        &mut self,
        core: &MailCore<S>,
        token: &SessionToken,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.sync(core, token, out, true)
    }

    /// A subsequent NOOP can retry a failed snapshot. A socket failure still ends the response.
    pub fn refresh_after_commit<S: Store>(
        &mut self,
        core: &MailCore<S>,
        token: &SessionToken,
        out: &mut dyn Write,
    ) -> Result<bool> {
        match self.refresh(core, token, out) {
            Ok(()) => Ok(true),
            Err(Failure::Core(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn finish_removals<S: Store>(
        &mut self,
        core: &MailCore<S>,
        token: &SessionToken,
        out: &mut dyn Write,
        removed: impl IntoIterator<Item = u32>,
    ) -> Result<()> {
        if self.refresh_after_commit(core, token, out)? {
            return Ok(());
        }
        // The transaction's actual removals suffice to update the client's sequence numbers.
        let removed: HashSet<_> = removed.into_iter().collect();
        let recent = self.recent.len();
        for (i, entry) in self.entries.iter().enumerate().rev() {
            if removed.contains(&entry.uid) {
                write!(out, "* {} EXPUNGE\r\n", i + 1)?;
                self.recent.remove(&entry.uid);
            }
        }
        self.entries.retain(|entry| !removed.contains(&entry.uid));
        if self.recent.len() != recent {
            write!(out, "* {} RECENT\r\n", self.recent.len())?;
        }
        Ok(())
    }

    fn sync<S: Store>(
        &mut self,
        core: &MailCore<S>,
        token: &SessionToken,
        out: &mut dyn Write,
        report_flags: bool,
    ) -> Result<()> {
        // Read before the snapshot so a concurrent delivery cannot be marked observed.
        let revision = core.revision();
        if !report_flags && revision == self.membership_revision {
            return Ok(());
        }
        let (status, mut entries) = core.selection_snapshot(token, self.id, !self.readonly)?;
        let old_recent = self.recent.len();
        self.recent
            .retain(|uid| entries.binary_search_by_key(uid, |e| e.uid).is_ok());
        self.recent.extend(
            entries
                .iter()
                .rev()
                .take_while(|e| i64::from(e.uid) >= status.first_recent_uid)
                .map(|e| e.uid),
        );
        let mut kept = self.entries.len();
        for (i, entry) in self.entries.iter().enumerate().rev() {
            if entries.binary_search_by_key(&entry.uid, |e| e.uid).is_err() {
                write!(out, "* {} EXPUNGE\r\n", i + 1)?;
                kept -= 1;
            }
        }
        if entries.len() != kept {
            write!(out, "* {} EXISTS\r\n", entries.len())?;
        }
        if self.recent.len() != old_recent {
            write!(out, "* {} RECENT\r\n", self.recent.len())?;
        }
        for (i, entry) in entries.iter_mut().enumerate() {
            if let Ok(old) = self.entries.binary_search_by_key(&entry.uid, |e| e.uid)
                && self.entries[old].flags != entry.flags
            {
                if !report_flags {
                    // Keep the last flags sent. FETCH and STORE include pending changes
                    // in their own response, including concurrent changes during STORE.
                    entry.flags = self.entries[old].flags;
                    continue;
                }
                write!(
                    out,
                    "* {} FETCH (FLAGS ({}) UID {})\r\n",
                    i + 1,
                    wire::flags(entry.flags, self.recent.contains(&entry.uid)),
                    entry.uid
                )?;
            }
        }
        self.membership_revision = revision;
        self.entries = entries;
        Ok(())
    }
    fn writable(&self) -> Result<()> {
        if self.readonly {
            Err(Failure::No("[READ-ONLY] Mailbox is read-only"))
        } else {
            Ok(())
        }
    }
    fn targets(&self, set: &SequenceSet, uid: bool) -> Result<Vec<usize>> {
        if !uid {
            wire::validate_sequence_numbers(set, self.entries.len())?;
        }
        let last = if uid {
            self.entries.last().map_or(0, |e| e.uid)
        } else {
            self.entries.len() as u32
        };
        Ok(self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                wire::includes(set, if uid { e.uid } else { i as u32 + 1 }, last).then_some(i)
            })
            .collect())
    }
    pub fn expunge_uids<S: Store>(
        &mut self,
        core: &MailCore<S>,
        token: &SessionToken,
        set: &SequenceSet,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.writable()?;
        self.refresh(core, token, out)?;
        let uids = self
            .targets(set, true)?
            .into_iter()
            .map(|index| self.entries[index].uid)
            .collect();
        let removed = core.expunge_uids(token, self.id, uids)?;
        self.finish_removals(core, token, out, removed)
    }

    pub fn command<S: Store>(
        &mut self,
        core: &MailCore<S>,
        token: &SessionToken,
        body: &Cmd<'_>,
        destination: Option<rmail_core::Mailbox>,
        out: &mut dyn Write,
    ) -> Result<String> {
        if matches!(
            body,
            Cmd::Fetch { uid: true, .. }
                | Cmd::Store { uid: true, .. }
                | Cmd::Copy { uid: true, .. }
                | Cmd::Move { uid: true, .. }
        ) {
            self.sync(core, token, out, false)?;
        }
        match body {
            Cmd::Check | Cmd::Noop => self.refresh(core, token, out)?,
            Cmd::Expunge => {
                self.writable()?;
                let removed = core.expunge(token, self.id)?;
                self.finish_removals(core, token, out, removed)?;
            }
            Cmd::Copy {
                sequence_set, uid, ..
            }
            | Cmd::Move {
                sequence_set, uid, ..
            } => {
                let kind = if matches!(body, Cmd::Move { .. }) {
                    self.writable()?;
                    Transfer::Move
                } else {
                    Transfer::Copy
                };
                let uids = self
                    .targets(sequence_set, *uid)?
                    .iter()
                    .map(|&i| self.entries[i].uid)
                    .collect();
                let folder = destination.ok_or(Failure::Bad)?;
                let mapping = core.transfer(token, self.id, folder.id, uids, kind)?;
                if !mapping.is_empty() {
                    let code = super::uidplus::copied(folder.uid_validity, &mapping);
                    if matches!(kind, Transfer::Move) {
                        write!(out, "* OK {code} Moved\r\n")?;
                    } else {
                        self.refresh_after_commit(core, token, out)?;
                        return Ok(format!("{code} Copied"));
                    }
                }
                self.finish_removals(core, token, out, mapping.iter().map(|item| item.source))?;
            }
            Cmd::Store {
                sequence_set,
                uid,
                kind,
                response,
                flags,
            } => {
                self.writable()?;
                let bits = wire::bits(flags)?;
                let change = match kind {
                    StoreType::Replace => FlagChange::Replace(bits),
                    StoreType::Add => FlagChange::Add(bits),
                    StoreType::Remove => FlagChange::Remove(bits),
                };
                let targets = self.targets(sequence_set, *uid)?;
                let uids = targets.iter().map(|&i| self.entries[i].uid).collect();
                let committed = core.change_flags_batch(token, self.id, uids, change)?;
                for (i, flags) in targets.into_iter().zip(committed) {
                    let Some(flags) = flags else {
                        continue;
                    };
                    let entry = &mut self.entries[i];
                    let expected = match change {
                        FlagChange::Add(bits) => entry.flags | bits,
                        FlagChange::Remove(bits) => entry.flags & !bits,
                        FlagChange::Replace(bits) => bits,
                    };
                    entry.flags = flags;
                    if *response == StoreResponse::Answer || entry.flags != expected {
                        write!(
                            out,
                            "* {} FETCH (FLAGS ({})",
                            i + 1,
                            wire::flags(entry.flags, self.recent.contains(&entry.uid))
                        )?;
                        if *uid {
                            write!(out, " UID {}", entry.uid)?;
                        }
                        out.write_all(b")\r\n")?;
                    }
                }
            }
            Cmd::Fetch {
                sequence_set,
                uid,
                macro_or_item_names,
            } => {
                let request = fetch::Request::new(macro_or_item_names, *uid)?;
                for i in self.targets(sequence_set, *uid)? {
                    let entry = &mut self.entries[i];
                    let mut current = core.entries(token, self.id, entry.uid - 1, 1)?;
                    let Some(mut latest) = current.pop().filter(|e| e.uid == entry.uid) else {
                        continue;
                    };
                    if request.mark_seen && !self.readonly && latest.flags & 1 == 0 {
                        latest.flags =
                            core.change_flags(token, self.id, latest.uid, FlagChange::Add(1))?;
                    }
                    request.write(
                        out,
                        i + 1,
                        &latest,
                        self.recent.contains(&latest.uid),
                        entry.flags != latest.flags,
                        || core.open(token, self.id, latest.uid),
                    )?;
                    *entry = latest;
                }
            }
            Cmd::Search {
                criteria,
                uid,
                charset,
            } => {
                let decoded = super::search::decoded_criteria(
                    criteria,
                    charset.as_ref().map(|c| c.as_ref()),
                )?;
                let criteria = decoded.as_ref();
                let mut found = Vec::new();
                // UID SEARCH permits EXPUNGE and can discover newly delivered mail
                // without a separate NOOP. Ordinary SEARCH retains the client's numbering.
                let current = if *uid {
                    self.refresh(core, token, out)?;
                    None
                } else {
                    Some(core.mailbox_snapshot(token, self.id)?.1)
                };
                // Validate unsupported search keys even for an empty mailbox.
                let mut terms = super::body_search::Terms::default();
                let needs_headers =
                    super::search::requires_headers(criteria, &mut terms, self.entries.len())?;
                for (i, selected) in self.entries.iter().enumerate() {
                    let e = if let Some(entries) = &current {
                        let Ok(index) = entries.binary_search_by_key(&selected.uid, |e| e.uid)
                        else {
                            continue;
                        };
                        &entries[index]
                    } else {
                        selected
                    };
                    let number = if *uid { e.uid } else { i as u32 + 1 };
                    let evaluate = |content: Option<&super::search::Content<'_>>| {
                        super::search::matches(
                            criteria,
                            content,
                            e,
                            i + 1,
                            self.entries.len(),
                            self.entries.last().unwrap().uid,
                            self.recent.contains(&e.uid),
                        )
                    };
                    if let Some(matched) = evaluate(None) {
                        if matched {
                            found.push(number);
                        }
                        continue;
                    }
                    let mut file = match core.open(token, self.id, e.uid) {
                        Ok(file) => file,
                        Err(rmail_core::Error::Missing) => continue,
                        Err(err) => return Err(err.into()),
                    };
                    let raw = if needs_headers {
                        Some(super::headers::read(&mut file)?)
                    } else {
                        None
                    };
                    let hits = if terms.is_empty() {
                        Default::default()
                    } else {
                        terms.search(&mut file, e.bytes)?
                    };
                    let message = raw
                        .as_ref()
                        .and_then(|h| mail_parser::MessageParser::default().parse_headers(h));
                    if evaluate(Some(&super::search::Content {
                        headers: message.as_ref(),
                        hits,
                    })) == Some(true)
                    {
                        found.push(number);
                    }
                }
                out.write_all(b"* SEARCH")?;
                for n in found {
                    write!(out, " {n}")?;
                }
                out.write_all(b"\r\n")?;
            }
            _ => return Err(Failure::Bad),
        }
        Ok("Completed".into())
    }
}
