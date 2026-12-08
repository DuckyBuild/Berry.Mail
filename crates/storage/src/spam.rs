use super::{Db, DbResult};
use rmail_core::{Id, Result, RuleOwner, SenderRule, SpamRecords};
use rusqlite::{OptionalExtension, params};

fn relation(owner: RuleOwner) -> (&'static str, &'static str, Id) {
    match owner {
        RuleOwner::Server => ("server_sender_rules", "server", 1),
        RuleOwner::Domain(id) => ("sender_rules", "domain", id),
        RuleOwner::Account(id) => ("account_sender_rules", "account", id),
    }
}

fn policy_relation(owner: RuleOwner) -> Result<(&'static str, &'static str, Id)> {
    match owner {
        RuleOwner::Account(id) => Ok(("account_content_policy", "account", id)),
        RuleOwner::Domain(id) => Ok(("domain_content_policy", "domain", id)),
        RuleOwner::Server => Err(rmail_core::Error::Invalid),
    }
}

impl SpamRecords for Db<'_> {
    fn content_threshold(&self) -> Result<u8> {
        self.0
            .query_row(
                "SELECT threshold FROM spam_content_policy WHERE id=1",
                [],
                |r| r.get(0),
            )
            .db()
    }
    fn set_content_threshold(&self, threshold: u8) -> Result<()> {
        self.0
            .execute(
                "UPDATE spam_content_policy SET threshold=? WHERE id=1",
                [threshold],
            )
            .db()?;
        Ok(())
    }

    fn threshold_override(&self, owner: RuleOwner) -> Result<Option<u8>> {
        let (table, key, id) = policy_relation(owner)?;
        self.0
            .query_row(
                &format!("SELECT threshold FROM {table} WHERE {key}=?"),
                [id],
                |r| r.get(0),
            )
            .optional()
            .db()
    }
    fn update_threshold_override(&self, owner: RuleOwner, threshold: Option<u8>) -> Result<()> {
        let (table, key, id) = policy_relation(owner)?;
        if let Some(value) = threshold {
            self.0.execute(&format!("INSERT INTO {table}({key},threshold) VALUES(?,?) ON CONFLICT({key}) DO UPDATE SET threshold=excluded.threshold"), params![id,value]).db()?;
        } else {
            self.0
                .execute(&format!("DELETE FROM {table} WHERE {key}=?"), [id])
                .db()?;
        }
        Ok(())
    }

    fn sender_rules(&self, owner: RuleOwner, after: &str, limit: u16) -> Result<Vec<SenderRule>> {
        let (table, key, id) = relation(owner);
        let mut statement = self
            .0
            .prepare(&format!(
                "SELECT sender,spam FROM {table} WHERE {key}=? AND sender>? ORDER BY sender LIMIT ?"
            ))
            .db()?;
        let rows = statement
            .query_map(params![id, after, limit], |row| {
                Ok(SenderRule {
                    sender: row.get(0)?,
                    spam: row.get(1)?,
                })
            })
            .db()?;
        rows.collect::<rusqlite::Result<_>>().db()
    }
    fn update_sender_rule(
        &self,
        owner: RuleOwner,
        sender: &str,
        spam: Option<bool>,
    ) -> Result<bool> {
        let (table, key, id) = relation(owner);
        let changed = if let Some(spam) = spam {
            self.0
                .execute(
                    &format!(
                        "INSERT INTO {table}({key},sender,spam) VALUES(?,?,?)
                 ON CONFLICT({key},sender) DO UPDATE SET spam=excluded.spam WHERE spam<>excluded.spam"
                    ),
                    params![id, sender, spam],
                )
                .db()?
        } else {
            self.0
                .execute(
                    &format!("DELETE FROM {table} WHERE {key}=? AND sender=?"),
                    params![id, sender],
                )
                .db()?
        };
        Ok(changed > 0)
    }
    fn count_spam_delivery(&self, inbox: Id) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO daily_spam_deliveries(utc_day, deliveries) VALUES(unixepoch()/86400,1)
             ON CONFLICT(utc_day) DO UPDATE SET deliveries=deliveries+1",
                [],
            )
            .db()?;
        let domain = self
            .0
            .query_row(
                "SELECT a.domain FROM mailboxes m JOIN accounts a ON a.id=m.account WHERE m.id=?",
                [inbox],
                |r| r.get(0),
            )
            .db()?;
        self.increment_domain_traffic(domain, 0, 0, 1)
    }
    fn filter_inbox(
        &self,
        inbox: Id,
        sender: &str,
        quarantine: bool,
        content_score: u8,
    ) -> Result<Id> {
        let envelope = sender.rsplit_once('@');
        if envelope.is_none() && !quarantine && content_score == 0 {
            return Ok(inbox);
        }
        let account: Option<Id> = self
            .0
            .query_row(
                "SELECT a.id FROM mailboxes m JOIN accounts a ON a.id=m.account
             WHERE m.id=?1 AND (?4 OR coalesce(
               (SELECT spam FROM account_sender_rules WHERE account=a.id AND sender IN (?2,?3)
                ORDER BY (sender=?2) DESC LIMIT 1),
               (SELECT spam FROM sender_rules WHERE domain=a.domain AND sender IN (?2,?3)
                ORDER BY (sender=?2) DESC LIMIT 1),
               (SELECT spam FROM server_sender_rules WHERE server=1 AND sender IN (?2,?3)
                ORDER BY (sender=?2) DESC LIMIT 1),
               CASE WHEN ?5=0 THEN 0 ELSE ?5 >= coalesce(
                   (SELECT threshold FROM account_content_policy WHERE account=a.id),
                   (SELECT threshold FROM domain_content_policy WHERE domain=a.domain),
                   (SELECT threshold FROM spam_content_policy WHERE id=1)) END))",
                params![
                    inbox,
                    sender,
                    envelope.map(|(_, domain)| domain),
                    quarantine,
                    content_score
                ],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        let Some(account) = account else {
            return Ok(inbox);
        };
        // IMAP clients may have renamed or deleted this folder since provisioning.
        rmail_core::MailboxRecords::ensure_folder(self, account, "Spam")
    }
}
