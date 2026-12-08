use super::{Db, DbResult};
use rmail_core::{Destination, DestinationRecords, Error, Id, Result};
use rusqlite::{OptionalExtension, params};

// A quoted local part may contain @, so compare the complete domain suffix.
pub(super) fn revoke_destinations_in_domain(
    db: &rusqlite::Connection,
    domain: &str,
) -> rusqlite::Result<()> {
    let suffix = format!("@{domain}");
    db.execute(
        "DELETE FROM forward_routes WHERE substr(destination,-length(?1))=?1",
        [&suffix],
    )?;
    db.execute(
        "UPDATE forward_destinations SET verified=NULL WHERE substr(verified,-length(?1))=?1",
        [&suffix],
    )?;
    db.execute("UPDATE forward_destinations SET pending=NULL,digest=NULL WHERE substr(pending,-length(?1))=?1", [&suffix])?;
    Ok(())
}

pub(super) fn revoke_existing_local_destinations(
    db: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    let mut statement = db.prepare(
        "SELECT verified FROM forward_destinations WHERE verified IS NOT NULL
        UNION SELECT pending FROM forward_destinations WHERE pending IS NOT NULL",
    )?;
    let mut domains = std::collections::BTreeSet::new();
    for address in statement.query_map([], |row| row.get::<_, String>(0))? {
        if let Some((_, domain)) = address?.rsplit_once('@') {
            domains.insert(domain.to_owned());
        }
    }
    for domain in domains {
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM domains WHERE name=?)",
            [&domain],
            |row| row.get::<_, bool>(0),
        )? {
            revoke_destinations_in_domain(db, &domain)?;
        }
    }
    Ok(())
}

impl DestinationRecords for Db<'_> {
    fn set_forward_route(&self, account: Id, destination: Option<&str>) -> Result<()> {
        self.0
            .execute("DELETE FROM forward_routes WHERE account=?", [account])
            .db()?;
        if let Some(address) = destination {
            let count = self.0.execute("INSERT INTO forward_routes SELECT account,verified FROM forward_destinations WHERE account=? AND verified=?", params![account,address]).db()?;
            if count != 1 {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }

    fn mark_forwarded(&self, original: &str, recipient: &str, sender: &str) -> Result<()> {
        let count = self.0.execute("INSERT INTO forwarded_jobs SELECT id,? FROM delivery_queue WHERE original=? AND recipient=?", params![sender,original,recipient]).db()?;
        if count != 1 {
            return Err(Error::Integrity);
        }
        Ok(())
    }

    fn destination(&self, account: Id) -> Result<Destination> {
        self.0.query_row("SELECT verified, CASE WHEN requested_at+1800>unixepoch() THEN pending END,
            CASE WHEN pending IS NOT NULL AND requested_at+1800>unixepoch() THEN requested_at+1800 END, EXISTS(SELECT 1 FROM forward_routes r WHERE r.account=forward_destinations.account AND r.destination=verified)
            FROM forward_destinations WHERE account=?", [account], |r| Ok(Destination {
            domain_verification_required: false, enabled: r.get(3)?, verified: r.get(0)?, pending: r.get(1)?, expires_at: r.get(2)?,
        })).optional().db().map(Option::unwrap_or_default)
    }

    fn request_destination(&self, account: Id, address: &str, digest: &[u8]) -> Result<()> {
        let changed = self
            .0
            .execute(
                "INSERT INTO forward_destinations(account,pending,digest,requested_at)
            VALUES(?,?,?,unixepoch()) ON CONFLICT(account) DO UPDATE SET pending=excluded.pending,
            digest=excluded.digest,requested_at=excluded.requested_at
            WHERE requested_at<=unixepoch()-60 AND verified IS NOT excluded.pending",
                params![account, address, digest],
            )
            .db()?;
        if changed == 0 {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn cancel_destination_request(&self, account: Id, address: &str) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE forward_destinations SET pending=NULL,digest=NULL WHERE account=? AND pending=?",
            params![account,address],
        ).db()?;
        if changed == 0 {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn clear_destination(&self, account: Id) -> Result<()> {
        self.set_forward_route(account, None)?;
        // Retain the request timestamp so clearing cannot bypass the resend cooldown.
        self.0.execute("UPDATE forward_destinations SET verified=NULL,pending=NULL,digest=NULL WHERE account=?", [account]).db()?;
        Ok(())
    }

    fn confirm_destination(&self, account: Id, digest: &[u8]) -> Result<()> {
        let changed = self
            .0
            .execute(
                "UPDATE forward_destinations SET verified=pending,pending=NULL,digest=NULL
            WHERE account=? AND digest=? AND requested_at+1800>unixepoch()",
                params![account, digest],
            )
            .db()?;
        if changed == 0 {
            return Err(Error::Invalid);
        }
        self.set_forward_route(account, None)
    }
}
