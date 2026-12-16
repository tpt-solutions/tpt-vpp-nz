// SPDX-License-Identifier: MIT OR Apache-2.0
//! SQLite backend. Uses the bundled SQLite build, so no system library is needed.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension, Params};
use serde::de::DeserializeOwned;
use serde::Serialize;
use uuid::Uuid;

use vpp_core::audit::AuditEvent;
use vpp_core::device::{Device, DeviceState};
use vpp_core::policy::Policy;
use vpp_core::rate::FullyLoadedRate;
use vpp_core::units::Icp;
use vpp_core::user::User;

use crate::{chain_hash, ChainedEntry, Store, StoreError, StoreResult, GENESIS_HASH};

/// Ordered, append-only migrations. Never edit a shipped entry; add a new one.
const MIGRATIONS: &[(i64, &str)] = &[
    (
        1,
        "
        CREATE TABLE devices (
            device_id TEXT PRIMARY KEY,
            json      TEXT NOT NULL
        );
        CREATE TABLE telemetry (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            device_id   TEXT NOT NULL,
            observed_at TEXT NOT NULL,
            json        TEXT NOT NULL
        );
        CREATE INDEX telemetry_device_time ON telemetry (device_id, observed_at);
        CREATE TABLE rates (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            icp         TEXT NOT NULL,
            observed_at TEXT NOT NULL,
            json        TEXT NOT NULL
        );
        CREATE INDEX rates_icp_time ON rates (icp, observed_at);
        CREATE TABLE policies (
            policy_id TEXT PRIMARY KEY,
            json      TEXT NOT NULL
        );
        CREATE TABLE users (
            user_id  TEXT PRIMARY KEY,
            username TEXT NOT NULL UNIQUE,
            json     TEXT NOT NULL
        );
        CREATE TABLE audit_events (
            id        INTEGER PRIMARY KEY AUTOINCREMENT,
            event_id  TEXT NOT NULL UNIQUE,
            device_id TEXT NOT NULL,
            ts        TEXT NOT NULL,
            json      TEXT NOT NULL
        );
        CREATE INDEX audit_device_time ON audit_events (device_id, ts);
        CREATE TRIGGER audit_events_no_update BEFORE UPDATE ON audit_events
        BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
        CREATE TRIGGER audit_events_no_delete BEFORE DELETE ON audit_events
        BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
        ",
    ),
    (
        2,
        // Hash chain and replay inputs. Written before any audit event is
        // stored, so existing rows never need back-filling.
        "
        ALTER TABLE audit_events ADD COLUMN prev_hash TEXT NOT NULL DEFAULT '';
        ALTER TABLE audit_events ADD COLUMN hash TEXT NOT NULL DEFAULT '';
        ALTER TABLE audit_events ADD COLUMN inputs_json TEXT;
        ",
    ),
    (
        3,
        // Policy history. `policies` keeps the current version of each policy.
        "
        CREATE TABLE policy_versions (
            policy_id TEXT NOT NULL,
            version   INTEGER NOT NULL,
            json      TEXT NOT NULL,
            PRIMARY KEY (policy_id, version)
        );
        INSERT INTO policy_versions (policy_id, version, json)
            SELECT policy_id, json_extract(json, '$.version'), json FROM policies;
        ",
    ),
];

pub struct SqliteStore {
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for SqliteStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteStore").finish_non_exhaustive()
    }
}

impl SqliteStore {
    /// Opens (creating if needed) a database file and applies pending migrations.
    pub fn open(path: impl AsRef<Path>) -> StoreResult<Self> {
        Self::init(Connection::open(path)?)
    }

    /// A private in-memory database, for tests.
    pub fn open_in_memory() -> StoreResult<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> StoreResult<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // WAL is not supported for in-memory databases; the call is harmless there.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> StoreResult<MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| StoreError::Poisoned)
    }
}

fn migrate(conn: &mut Connection) -> StoreResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version    INTEGER PRIMARY KEY,
             applied_at TEXT NOT NULL
         );",
    )?;
    let current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    for (version, sql) in MIGRATIONS {
        if *version <= current {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql)
            .map_err(|e| StoreError::Migration(format!("version {version}: {e}")))?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            params![version, timestamp(Utc::now())],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// Fixed-width UTC text, so lexicographic order equals time order.
fn timestamp(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(SecondsFormat::Micros, true)
}

fn to_json<T: Serialize>(value: &T) -> StoreResult<String> {
    Ok(serde_json::to_string(value)?)
}

/// Runs a query whose first column is a JSON document and decodes each row.
fn query_json<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> StoreResult<Vec<T>> {
    let mut stmt = conn.prepare(sql)?;
    let texts = stmt
        .query_map(params, |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    texts
        .iter()
        .map(|text| serde_json::from_str(text).map_err(StoreError::from))
        .collect()
}

/// Runs an audit query selecting `id, json, prev_hash, hash, inputs_json`.
fn query_entries(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> StoreResult<Vec<ChainedEntry>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt
        .query_map(params, |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(seq, json, prev_hash, hash, inputs_json)| {
            Ok(ChainedEntry {
                seq,
                event: serde_json::from_str(&json)?,
                inputs_json,
                prev_hash,
                hash,
            })
        })
        .collect()
}

const ENTRY_COLUMNS: &str = "SELECT id, json, prev_hash, hash, inputs_json FROM audit_events";

impl Store for SqliteStore {
    fn upsert_device(&self, device: &Device) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO devices (device_id, json) VALUES (?1, ?2)
             ON CONFLICT (device_id) DO UPDATE SET json = excluded.json",
            params![device.device_id.to_string(), to_json(device)?],
        )?;
        Ok(())
    }

    fn list_devices(&self) -> StoreResult<Vec<Device>> {
        query_json(
            &*self.lock()?,
            "SELECT json FROM devices ORDER BY device_id",
            [],
        )
    }

    fn record_telemetry(&self, state: &DeviceState) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO telemetry (device_id, observed_at, json) VALUES (?1, ?2, ?3)",
            params![
                state.device_id.to_string(),
                timestamp(state.observed_at),
                to_json(state)?
            ],
        )?;
        Ok(())
    }

    fn latest_telemetry(&self, device_id: Uuid) -> StoreResult<Option<DeviceState>> {
        let rows: Vec<DeviceState> = query_json(
            &*self.lock()?,
            "SELECT json FROM telemetry WHERE device_id = ?1
             ORDER BY observed_at DESC, id DESC LIMIT 1",
            params![device_id.to_string()],
        )?;
        Ok(rows.into_iter().next())
    }

    fn record_rate(&self, rate: &FullyLoadedRate) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO rates (icp, observed_at, json) VALUES (?1, ?2, ?3)",
            params![rate.icp.as_str(), timestamp(rate.timestamp), to_json(rate)?],
        )?;
        Ok(())
    }

    fn latest_rate(&self, icp: &Icp) -> StoreResult<Option<FullyLoadedRate>> {
        let rows: Vec<FullyLoadedRate> = query_json(
            &*self.lock()?,
            "SELECT json FROM rates WHERE icp = ?1 ORDER BY observed_at DESC, id DESC LIMIT 1",
            params![icp.as_str()],
        )?;
        Ok(rows.into_iter().next())
    }

    fn rate_history(&self, icp: &Icp, since: DateTime<Utc>) -> StoreResult<Vec<FullyLoadedRate>> {
        query_json(
            &*self.lock()?,
            "SELECT json FROM rates WHERE icp = ?1 AND observed_at >= ?2
             ORDER BY observed_at ASC, id ASC",
            params![icp.as_str(), timestamp(since)],
        )
    }

    fn save_policy(&self, policy: &Policy) -> StoreResult<()> {
        policy.validate()?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let current: i64 = tx.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM policy_versions WHERE policy_id = ?1",
            params![policy.policy_id],
            |row| row.get(0),
        )?;
        if i64::from(policy.version) <= current {
            return Err(StoreError::Conflict(format!(
                "policy '{}' is at version {current}; a saved version must be higher",
                policy.policy_id
            )));
        }
        let json = to_json(policy)?;
        tx.execute(
            "INSERT INTO policy_versions (policy_id, version, json) VALUES (?1, ?2, ?3)",
            params![policy.policy_id, i64::from(policy.version), json],
        )?;
        tx.execute(
            "INSERT INTO policies (policy_id, json) VALUES (?1, ?2)
             ON CONFLICT (policy_id) DO UPDATE SET json = excluded.json",
            params![policy.policy_id, json],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn list_policies(&self) -> StoreResult<Vec<Policy>> {
        query_json(
            &*self.lock()?,
            "SELECT json FROM policies ORDER BY policy_id",
            [],
        )
    }

    fn policy_history(&self, policy_id: &str) -> StoreResult<Vec<Policy>> {
        query_json(
            &*self.lock()?,
            "SELECT json FROM policy_versions WHERE policy_id = ?1 ORDER BY version ASC",
            params![policy_id],
        )
    }

    fn upsert_user(&self, user: &User) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO users (user_id, username, json) VALUES (?1, ?2, ?3)
             ON CONFLICT (user_id) DO UPDATE SET username = excluded.username, json = excluded.json",
            params![user.user_id.to_string(), user.username, to_json(user)?],
        )?;
        Ok(())
    }

    fn list_users(&self) -> StoreResult<Vec<User>> {
        query_json(
            &*self.lock()?,
            "SELECT json FROM users ORDER BY username",
            [],
        )
    }

    fn append_audit(
        &self,
        event: &AuditEvent,
        inputs_json: Option<&str>,
    ) -> StoreResult<ChainedEntry> {
        let mut conn = self.lock()?;
        // The read of the previous hash and the insert share one transaction,
        // so two writers cannot fork the chain.
        let tx = conn.transaction()?;
        let prev_hash: String = tx
            .query_row(
                "SELECT hash FROM audit_events ORDER BY id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_else(|| GENESIS_HASH.to_owned());
        let hash = chain_hash(&prev_hash, event)?;
        tx.execute(
            "INSERT INTO audit_events (event_id, device_id, ts, json, prev_hash, hash, inputs_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event.event_id.to_string(),
                event.device_id.to_string(),
                timestamp(event.ts),
                to_json(event)?,
                prev_hash,
                hash,
                inputs_json,
            ],
        )?;
        let seq = tx.last_insert_rowid();
        tx.commit()?;
        Ok(ChainedEntry {
            seq,
            event: event.clone(),
            inputs_json: inputs_json.map(str::to_owned),
            prev_hash,
            hash,
        })
    }

    fn audit_for_device(&self, device_id: Uuid, limit: u32) -> StoreResult<Vec<ChainedEntry>> {
        query_entries(
            &*self.lock()?,
            &format!("{ENTRY_COLUMNS} WHERE device_id = ?1 ORDER BY ts DESC, id DESC LIMIT ?2"),
            params![device_id.to_string(), i64::from(limit)],
        )
    }

    fn audit_entry(&self, event_id: Uuid) -> StoreResult<Option<ChainedEntry>> {
        Ok(query_entries(
            &*self.lock()?,
            &format!("{ENTRY_COLUMNS} WHERE event_id = ?1"),
            params![event_id.to_string()],
        )?
        .into_iter()
        .next())
    }

    fn export_audit(&self) -> StoreResult<Vec<ChainedEntry>> {
        query_entries(
            &*self.lock()?,
            &format!("{ENTRY_COLUMNS} ORDER BY id ASC"),
            [],
        )
    }

    fn backup_to(&self, path: &Path) -> StoreResult<()> {
        if path.exists() {
            return Err(StoreError::Conflict(format!(
                "{} already exists",
                path.display()
            )));
        }
        // VACUUM INTO takes a string literal; double any single quote in the path.
        let literal = path.to_string_lossy().replace('\'', "''");
        self.lock()?
            .execute_batch(&format!("VACUUM INTO '{literal}'"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use vpp_core::clock::{Clock, FixedClock};
    use vpp_core::decision::Action;
    use vpp_core::device::Vendor;
    use vpp_core::fixtures;
    use vpp_core::units::{Kw, SocPercent};

    use crate::{ChainReport, GENESIS_HASH};

    use super::*;

    fn store() -> SqliteStore {
        SqliteStore::open_in_memory().expect("in-memory store")
    }

    fn event(n: u128, kw: f64) -> AuditEvent {
        AuditEvent {
            schema_version: vpp_core::SCHEMA_VERSION.to_owned(),
            event_id: Uuid::from_u128(n),
            ts: FixedClock(fixtures::now()).now()
                + chrono::Duration::minutes(i64::try_from(n).unwrap()),
            device_id: fixtures::device_id(),
            rate_snapshot: None,
            policy_id: "charge-when-cheap".to_owned(),
            preconditions_proven: vec!["rate_fresh".to_owned()],
            action_taken: Action::SetChargeRate {
                kw: Kw::new(kw).unwrap(),
            },
            reasons: vec!["test".to_owned()],
        }
    }

    #[test]
    fn device_upsert_and_list() {
        let s = store();
        let mut d = fixtures::device_record();
        s.upsert_device(&d).unwrap();
        d.name = "Renamed".to_owned();
        s.upsert_device(&d).unwrap();
        assert_eq!(s.list_devices().unwrap(), vec![d]);
    }

    #[test]
    fn latest_telemetry_is_the_newest_observation() {
        let s = store();
        let mut older = fixtures::battery();
        older.soc_percent = SocPercent::new(30.0).unwrap();
        let mut newer = fixtures::battery();
        newer.observed_at = older.observed_at + chrono::Duration::minutes(5);
        s.record_telemetry(&newer).unwrap();
        s.record_telemetry(&older).unwrap();
        assert_eq!(
            s.latest_telemetry(fixtures::device_id()).unwrap(),
            Some(newer)
        );
        assert_eq!(s.latest_telemetry(Uuid::nil()).unwrap(), None);
    }

    #[test]
    fn rate_history_is_filtered_and_ordered() {
        let s = store();
        let t0 = fixtures::now();
        for (minutes, total) in [(0, 3.0), (5, 4.0), (10, 5.0)] {
            s.record_rate(&fixtures::rate_at(
                t0 + chrono::Duration::minutes(minutes),
                total,
            ))
            .unwrap();
        }
        let hist = s
            .rate_history(&fixtures::icp(), t0 + chrono::Duration::minutes(5))
            .unwrap();
        assert_eq!(hist.len(), 2);
        assert!(hist[0].timestamp < hist[1].timestamp);
        assert_eq!(
            s.latest_rate(&fixtures::icp())
                .unwrap()
                .unwrap()
                .total_cents
                .get(),
            5.0
        );
    }

    #[test]
    fn policy_versions_must_increase_and_roll_back() {
        let s = store();
        let v1 = fixtures::policy();
        s.save_policy(&v1).unwrap();
        let mut v2 = v1.clone();
        v2.version = 2;
        v2.max_price_cents = vpp_core::units::CentsPerKwh::new(20.0).unwrap();
        s.save_policy(&v2).unwrap();
        assert!(
            matches!(s.save_policy(&v1), Err(StoreError::Conflict(_))),
            "old version rejected"
        );
        assert_eq!(s.list_policies().unwrap(), vec![v2.clone()]);
        assert_eq!(
            s.policy_history("charge-when-cheap").unwrap(),
            vec![v1.clone(), v2.clone()]
        );

        let restored = s.rollback_policy("charge-when-cheap", 1).unwrap();
        assert_eq!(restored.version, 3);
        assert_eq!(restored.max_price_cents, v1.max_price_cents);
        assert_eq!(s.list_policies().unwrap(), vec![restored]);
        assert_eq!(s.policy_history("charge-when-cheap").unwrap().len(), 3);
    }

    #[test]
    fn invalid_policies_are_not_saved() {
        let s = store();
        let mut bad = fixtures::policy();
        bad.reserve_floor_percent = SocPercent::new(95.0).unwrap();
        assert!(matches!(s.save_policy(&bad), Err(StoreError::Invalid(_))));
        assert!(s.list_policies().unwrap().is_empty());
    }

    #[test]
    fn usernames_are_unique() {
        let s = store();
        let user = User {
            user_id: Uuid::from_u128(7),
            username: "phillip".to_owned(),
            created_at: fixtures::now(),
        };
        s.upsert_user(&user).unwrap();
        let clash = User {
            user_id: Uuid::from_u128(8),
            ..user.clone()
        };
        assert!(s.upsert_user(&clash).is_err());
        assert_eq!(s.list_users().unwrap(), vec![user]);
    }

    #[test]
    fn audit_chain_links_and_verifies() {
        let s = store();
        let a = s.append_audit(&event(1, 1.0), Some("{\"x\":1}")).unwrap();
        let b = s.append_audit(&event(2, 2.0), None).unwrap();
        assert_eq!(a.prev_hash, GENESIS_HASH);
        assert_eq!(b.prev_hash, a.hash);
        assert_eq!(a.inputs_json.as_deref(), Some("{\"x\":1}"));
        assert_eq!(s.audit_entry(Uuid::from_u128(2)).unwrap(), Some(b.clone()));
        assert_eq!(
            s.audit_for_device(fixtures::device_id(), 10).unwrap(),
            vec![b, a]
        );
        assert_eq!(
            s.verify_audit_chain().unwrap(),
            ChainReport {
                entries: 2,
                first_broken_seq: None
            }
        );
    }

    #[test]
    fn duplicate_event_ids_are_rejected() {
        let s = store();
        s.append_audit(&event(1, 1.0), None).unwrap();
        assert!(s.append_audit(&event(1, 1.0), None).is_err());
    }

    #[test]
    fn audit_rows_cannot_be_updated_or_deleted() {
        let s = store();
        s.append_audit(&event(1, 1.0), None).unwrap();
        let conn = s.lock().unwrap();
        assert!(conn.execute("DELETE FROM audit_events", []).is_err());
        assert!(conn.execute("UPDATE audit_events SET ts = ts", []).is_err());
    }

    #[test]
    fn tampering_is_detected_by_verification() {
        let s = store();
        for n in 1..=3 {
            s.append_audit(&event(n, n as f64), None).unwrap();
        }
        {
            // Simulate an attacker who bypasses the append-only triggers.
            let conn = s.lock().unwrap();
            conn.execute_batch("DROP TRIGGER audit_events_no_update")
                .unwrap();
            let forged = serde_json::to_string(&event(2, 4.5)).unwrap();
            conn.execute(
                "UPDATE audit_events SET json = ?1 WHERE event_id = ?2",
                params![forged, Uuid::from_u128(2).to_string()],
            )
            .unwrap();
        }
        let report = s.verify_audit_chain().unwrap();
        assert_eq!(report.entries, 3);
        assert_eq!(report.first_broken_seq, Some(2));
        assert!(!report.is_intact());
    }

    #[test]
    fn backup_restores_data_and_chain() {
        let dir = std::env::temp_dir().join(format!("tpt-vpp-backup-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("live.sqlite3");
        let copy = dir.join("backup.sqlite3");
        let s = SqliteStore::open(&src).unwrap();
        s.upsert_device(&fixtures::device_record()).unwrap();
        s.append_audit(&event(1, 1.0), Some("{}")).unwrap();
        s.backup_to(&copy).unwrap();
        assert!(s.backup_to(&copy).is_err(), "backup must not overwrite");
        drop(s);

        let restored = SqliteStore::open(&copy).unwrap();
        assert_eq!(restored.list_devices().unwrap().len(), 1);
        assert_eq!(restored.verify_audit_chain().unwrap().entries, 1);
        assert_eq!(
            restored
                .audit_entry(Uuid::from_u128(1))
                .unwrap()
                .unwrap()
                .inputs_json
                .as_deref(),
            Some("{}")
        );
        drop(restored);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrations_are_idempotent_on_disk() {
        let path = std::env::temp_dir().join(format!("tpt-vpp-test-{}.sqlite3", Uuid::new_v4()));
        {
            let s = SqliteStore::open(&path).unwrap();
            s.upsert_device(&fixtures::device_record()).unwrap();
        }
        let reopened = SqliteStore::open(&path).unwrap();
        assert_eq!(reopened.list_devices().unwrap().len(), 1);
        let version: i64 = reopened
            .lock()
            .unwrap()
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(version, 3);
        drop(reopened);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn vendor_survives_round_trip() {
        let s = store();
        s.upsert_device(&fixtures::device_record()).unwrap();
        assert_eq!(s.list_devices().unwrap()[0].vendor, Vendor::TeslaPowerwall);
    }
}
