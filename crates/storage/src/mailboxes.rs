use super::{Db, DbResult, StartupResult, original_name};
use rmail_core::{
    Error, FlagChange, Id, InternalDate, MailboxRecords, MailboxStatus, Result, Transfer,
    UidMapping,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{fs, io, path::Path, time::UNIX_EPOCH};

impl MailboxRecords for Db<'_> {
    fn subscriptions(&self, account: Id) -> Result<Vec<(String, bool)>> {
        self.0
            .prepare(
                "SELECT s.name, m.id IS NOT NULL FROM subscriptions s
                LEFT JOIN mailboxes m ON m.account=s.account AND m.name=s.name
                WHERE s.account=? ORDER BY s.name",
            )
            .db()?
            .query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()
    }
    fn set_subscription(&self, account: Id, name: &str, subscribed: bool) -> Result<()> {
        let sql = if subscribed {
            "INSERT INTO subscriptions(account,name) VALUES(?,?) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM subscriptions WHERE account=? AND name=?"
        };
        self.0.execute(sql, params![account, name]).db()?;
        Ok(())
    }
    fn append_entry(
        &self,
        mailbox: Id,
        original: &str,
        bytes: i64,
        flags: u8,
        date: Option<InternalDate>,
    ) -> Result<u32> {
        let sql = "SELECT a.id,a.domain,m.next_uid
                   FROM mailboxes m
                   JOIN accounts a ON a.id=m.account
                   WHERE m.id=?";
        let (account, domain, uid): (Id, Id, u32) = self
            .0
            .query_row(sql, [mailbox], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .db()?;
        self.charge_storage(account, domain, bytes)?;
        self.0
            .execute(
                "INSERT INTO entries(mailbox,uid,original,flags,internal_date,internal_offset_minutes) VALUES(?,?,?,?,coalesce(?,unixepoch()),?)",
                params![mailbox, uid, original,flags,date.map(|d| d.timestamp),date.map_or(0, |d| d.offset_minutes)],
            )
            .db()?;
        self.0
            .execute(
                "UPDATE mailboxes SET next_uid=next_uid+1 WHERE id=?",
                [mailbox],
            )
            .db()?;
        Ok(uid)
    }
    fn owned_account(&self, principal: Id) -> Result<Id> {
        self.0
            .query_row("SELECT id FROM accounts WHERE owner=?", [principal], |r| {
                r.get(0)
            })
            .db()
    }
    fn mailbox_status(&self, mailbox: Id) -> Result<MailboxStatus> {
        let sql = "SELECT m.id,m.next_uid,count(e.uid),count(e.uid) FILTER (WHERE e.flags & 1=0),
            m.first_recent_uid,count(e.uid) FILTER (WHERE e.uid>=m.first_recent_uid),
            count(e.uid) FILTER (WHERE e.flags & 8<>0)
          FROM mailboxes m LEFT JOIN entries e ON e.mailbox=m.id WHERE m.id=? GROUP BY m.id";
        self.0
            .query_row(sql, [mailbox], |r| {
                Ok(MailboxStatus {
                    mailbox,
                    uid_validity: r.get(0)?,
                    uid_next: r.get(1)?,
                    messages: r.get(2)?,
                    unseen: r.get(3)?,
                    first_recent_uid: r.get(4)?,
                    recent: r.get(5)?,
                    deleted: r.get(6)?,
                })
            })
            .db()
    }
    fn mailbox_storage(&self, mailbox: Id) -> Result<rmail_core::MailboxStorage> {
        self.0
            .query_row(
                "SELECT coalesce(sum(o.bytes),0), coalesce(sum(o.bytes) FILTER (WHERE (e.flags & 8)<>0),0)
                 FROM entries e JOIN originals o ON o.id=e.original WHERE e.mailbox=?",
                [mailbox],
                |r| Ok(rmail_core::MailboxStorage { bytes: r.get(0)?, deleted_bytes: r.get(1)? }),
            )
            .db()
    }
    fn consume_recent(&self, mailbox: Id) -> Result<()> {
        self.0
            .execute(
                "UPDATE mailboxes SET first_recent_uid=next_uid WHERE id=?",
                [mailbox],
            )
            .db()?;
        Ok(())
    }
    fn create_folder(&self, account: Id, name: &str) -> Result<Id> {
        self.0
            .execute(
                "INSERT INTO mailboxes(account,name) VALUES(?,?)",
                params![account, name],
            )
            .db()?;
        Ok(self.0.last_insert_rowid())
    }
    fn named_folder(&self, account: Id, name: &str) -> Result<Option<rmail_core::Mailbox>> {
        self.0
            .query_row(
                "SELECT id,name FROM mailboxes WHERE account=? AND name=?",
                params![account, name],
                Self::mailbox_row,
            )
            .optional()
            .db()
    }
    fn ensure_folder(&self, account: Id, name: &str) -> Result<Id> {
        match self.named_folder(account, name)? {
            Some(folder) => Ok(folder.id),
            None => self.create_folder(account, name),
        }
    }
    fn rename_folder(&self, mailbox: Id, new: &str, expected: Option<&str>) -> Result<()> {
        let (account, old) = self.folder_identity(mailbox)?;
        if expected.is_some_and(|name| name != old) {
            return Err(Error::Conflict);
        }
        if new == "Inbox" {
            return Err(Error::Invalid);
        }
        if old == "Inbox" {
            let dest = self.create_folder(account, new)?;
            // A fresh destination has its own UIDVALIDITY and can retain the existing UIDs.
            self.0.execute("UPDATE mailboxes SET (next_uid,first_recent_uid)=(SELECT next_uid,first_recent_uid FROM mailboxes WHERE id=?) WHERE id=?",[mailbox,dest]).db()?;
            self.0
                .execute(
                    "UPDATE entries SET mailbox=? WHERE mailbox=?",
                    [dest, mailbox],
                )
                .db()?;
        } else if old != new {
            return self.rename_hierarchy(account, &old, new);
        }
        Ok(())
    }
    fn rename_hierarchy(&self, account: Id, old: &str, new: &str) -> Result<()> {
        if new == "Inbox" || new.starts_with(&format!("{old}/")) {
            return Err(Error::Invalid);
        }
        if new.len() > old.len() {
            let added_bytes = new.len() - old.len();
            let too_long: bool = self
                .0
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM mailboxes WHERE account=?1
                    AND substr(name,1,length(?2)+1)=?2||'/' AND length(CAST(name AS BLOB))+?3>?4)",
                    params![
                        account,
                        old,
                        added_bytes as i64,
                        rmail_core::MAX_FOLDER_NAME_BYTES as i64
                    ],
                    |row| row.get(0),
                )
                .db()?;
            if too_long {
                return Err(Error::Invalid);
            }
        }
        // Stage the subtree in a reserved namespace so uniqueness does not
        // depend on row update order when renaming into an implicit parent.
        let staged = self
            .0
            .execute(
                "UPDATE mailboxes SET name=char(1)||substr(name,length(?1)+1)
            WHERE account=?2 AND (name=?1 OR substr(name,1,length(?1)+1)=?1||'/')",
                params![old, account],
            )
            .db()?;
        if staged == 0 {
            return Err(Error::Missing);
        }
        if self.named_folder(account, new)?.is_some() {
            return Err(Error::Conflict);
        }
        self.0
            .execute(
                "UPDATE mailboxes SET name=?1||substr(name,2)
            WHERE account=?2 AND substr(name,1,1)=char(1)",
                params![new, account],
            )
            .db()?;
        Ok(())
    }
    fn retire_custom_folder(&self, mailbox: Id, expected: &str) -> Result<()> {
        let (account, name) = self.folder_identity(mailbox)?;
        if name != expected {
            return Err(Error::Conflict);
        }
        let trash = self.ensure_folder(account, "Trash")?;
        if trash == mailbox {
            return Err(Error::Invalid);
        }
        let mut list = self
            .0
            .prepare("SELECT uid FROM entries WHERE mailbox=? ORDER BY uid LIMIT 256")
            .db()?;
        loop {
            let uids = list
                .query_map([mailbox], |r| r.get(0))
                .db()?
                .collect::<rusqlite::Result<Vec<u32>>>()
                .db()?;
            if uids.is_empty() {
                break;
            }
            let moved = self.transfer_entries(mailbox, trash, &uids, Transfer::Move)?;
            if moved.len() != uids.len() {
                return Err(Error::Integrity);
            }
        }
        self.delete_folder(mailbox)
    }
    fn delete_folder(&self, mailbox: Id) -> Result<()> {
        let inbox: bool = self
            .0
            .query_row(
                "SELECT name='Inbox' FROM mailboxes WHERE id=?",
                [mailbox],
                |r| r.get(0),
            )
            .db()?;
        if inbox {
            return Err(Error::Denied);
        }
        self.0
            .execute("DELETE FROM entries WHERE mailbox=?", [mailbox])
            .db()?;
        self.0
            .execute("DELETE FROM mailboxes WHERE id=?", [mailbox])
            .db()?;
        Ok(())
    }
    fn transfer_entries(
        &self,
        source: Id,
        destination: Id,
        uids: &[u32],
        kind: Transfer,
    ) -> Result<Vec<UidMapping>> {
        let mut mappings = Vec::new();
        // Ignore absent UIDs, including newly allocated destination UIDs on a same-mailbox transfer.
        let old_next = self.mailbox_status(source)?.uid_next;
        for &uid in uids.iter().take_while(|u| i64::from(**u) < old_next) {
            let entry = self
                .0
                .query_row(
                    "SELECT original, bytes, flags, internal_date, internal_offset_minutes
                 FROM entries JOIN originals ON originals.id=original WHERE mailbox=? AND uid=?",
                    params![source, uid],
                    |row| {
                        let date = InternalDate {
                            timestamp: row.get(3)?,
                            offset_minutes: row.get(4)?,
                        };
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, u8>(2)?,
                            date,
                        ))
                    },
                )
                .optional()
                .db()?;
            let Some((original, bytes, flags, date)) = entry else {
                continue;
            };
            let dest_uid = match kind {
                Transfer::Copy => {
                    self.append_entry(destination, &original, bytes, flags, Some(date))?
                }
                Transfer::Move => {
                    let next:u32=self.0.query_row("UPDATE mailboxes SET next_uid=next_uid+1 WHERE id=? RETURNING next_uid-1",[destination],|r|r.get(0)).db()?;
                    self.0
                        .execute(
                            "UPDATE entries SET mailbox=?,uid=? WHERE mailbox=? AND uid=?",
                            params![destination, next, source, uid],
                        )
                        .db()?;
                    next
                }
            };
            mappings.push(UidMapping {
                source: uid,
                destination: dest_uid,
            });
        }
        Ok(mappings)
    }
    fn delete_trashed_entry(&self, mailbox: Id, uid: u32) -> Result<()> {
        self.0
            .query_row(
                "DELETE FROM entries WHERE mailbox=?1 AND uid=?2
            AND EXISTS(SELECT 1 FROM mailboxes WHERE id=?1 AND name='Trash') RETURNING uid",
                params![mailbox, uid],
                |_| Ok(()),
            )
            .db()
    }
    fn expunge(&self, mailbox: Id) -> Result<Vec<u32>> {
        let mut removed: Vec<u32> = self
            .0
            .prepare("DELETE FROM entries WHERE mailbox=? AND flags&8!=0 RETURNING uid")
            .db()?
            .query_map([mailbox], |r| r.get(0))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()?;
        removed.sort_unstable();
        Ok(removed)
    }
    fn expunge_uids(&self, mailbox: Id, uids: &[u32]) -> Result<Vec<u32>> {
        let mut delete = self
            .0
            .prepare("DELETE FROM entries WHERE mailbox=? AND uid=? AND flags&8!=0")
            .db()?;
        let mut removed = Vec::new();
        for uid in uids {
            if delete.execute(params![mailbox, uid]).db()? != 0 {
                removed.push(*uid);
            }
        }
        Ok(removed)
    }
    fn change_flags(&self, mailbox: Id, uid: u32, change: FlagChange) -> Result<u8> {
        let (keep, add) = match change {
            FlagChange::Replace(flags) => (0, flags),
            FlagChange::Add(flags) => (31, flags),
            FlagChange::Remove(flags) => (31 & !flags, 0),
        };
        self.0
            .prepare_cached(
                "UPDATE entries SET flags=(flags&?)|? WHERE mailbox=? AND uid=? RETURNING flags",
            )
            .db()?
            .query_row(params![keep, add, mailbox, uid], |r| r.get(0))
            .db()
    }
}

pub(super) fn backfill_dates(db: &Connection, root: &Path) -> StartupResult<()> {
    let mut originals = db.prepare("SELECT id FROM originals")?;
    let mut rows = originals.query([])?;
    let mut update = db.prepare("UPDATE entries SET internal_date=? WHERE original=?")?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if !original_name(&id) {
            return Err(Error::Integrity.into());
        }
        let date = fs::metadata(root.join("messages").join(&id))?
            .modified()?
            .duration_since(UNIX_EPOCH)?
            .as_secs() as i64;
        update.execute(params![date, id])?;
    }
    Ok(())
}
pub(super) fn reclaim_files(db: &Connection, root: &Path, after: &mut i64) -> StartupResult<()> {
    let guard = super::backup::originals_lock(root)?;
    match guard.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(()),
        Err(fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    let mut pending =
        db.prepare("SELECT rowid,id FROM file_gc WHERE rowid>? ORDER BY rowid LIMIT 64")?;
    let ids = pending
        .query_map([*after], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next_cursor = ids.get(63).map_or(0, |(rowid, _)| *rowid);
    let mut removal_error = None;
    for (_, id) in ids {
        if !original_name(&id) {
            return Err(Error::Integrity.into());
        }
        let referenced: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM originals WHERE id=?)",
            [&id],
            |r| r.get(0),
        )?;
        if referenced {
            return Err(Error::Integrity.into());
        }
        match fs::remove_file(root.join("messages").join(&id)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                removal_error.get_or_insert(e);
                continue;
            }
        }
        db.execute("DELETE FROM file_gc WHERE id=?", [id])?;
    }
    *after = next_cursor;
    match removal_error {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

impl Db<'_> {
    pub(super) fn charge_storage(&self, account: Id, domain: Id, bytes: i64) -> Result<()> {
        for (sql, id) in [
            (
                "UPDATE accounts SET used=used+?1 WHERE id=?2 AND (?1<0 OR quota=0 OR ?1<=quota-used)",
                account,
            ),
            (
                "UPDATE domains SET used=used+?1 WHERE id=?2 AND (?1<0 OR quota=0 OR ?1<=quota-used)",
                domain,
            ),
        ] {
            if self.0.execute(sql, [bytes, id]).db()? == 0 {
                return Err(Error::Quota);
            }
        }
        Ok(())
    }
}

impl Db<'_> {
    fn folder_identity(&self, mailbox: Id) -> Result<(Id, String)> {
        self.0
            .query_row(
                "SELECT account,name FROM mailboxes WHERE id=?",
                [mailbox],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .db()
    }
}
