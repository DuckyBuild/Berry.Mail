//! Local operator diagnostics, usable alongside the active server or offline.
use super::{Db, StartupResult};
use rmail_core::{DnsPlan, Id, Records};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::Path;

fn database(root: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        root.join("database/mailserver.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
}

fn normalized_name(domain: &str) -> String {
    domain.trim().trim_end_matches('.').to_ascii_lowercase()
}

pub fn operator_ownership_challenge(
    root: &Path,
    domain: &str,
) -> StartupResult<Option<rmail_core::OwnershipChallenge>> {
    let mut db = database(root)?;
    let tx = db.transaction()?;
    let id = tx
        .query_row(
            "SELECT id FROM domains WHERE name=?",
            [normalized_name(domain)],
            |r| r.get(0),
        )
        .optional()?
        .ok_or("Unknown local mail domain")?;
    Ok(Db(&tx, root).saved_ownership_challenge(id)?)
}

pub fn operator_dns_plans(root: &Path, domain: Option<&str>) -> StartupResult<Vec<DnsPlan>> {
    operator_dns_reports(root, domain)?
        .into_iter()
        .map(|(_, plan)| Ok(plan?))
        .collect()
}

pub fn operator_dns_reports(
    root: &Path,
    domain: Option<&str>,
) -> StartupResult<Vec<(String, rmail_core::Result<DnsPlan>)>> {
    let mut db = database(root)?;
    let tx = db.transaction()?;
    let name = domain.map(normalized_name);
    let mut stmt = tx.prepare(
        "SELECT id,name FROM domains WHERE (?1 IS NULL AND active=1) OR name=?1 ORDER BY name",
    )?;
    let domains = stmt.query_map([&name], |r| {
        Ok((r.get::<_, Id>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut plans = Vec::new();
    for domain in domains {
        let (id, name) = domain?;
        plans.push((name, DnsPlan::from_records(&Db(&tx, root), id)));
    }
    if name.is_some() && plans.is_empty() {
        return Err("Unknown local mail domain".into());
    }
    Ok(plans)
}
