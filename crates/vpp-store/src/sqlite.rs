// SPDX-License-Identifier: MIT OR Apache-2.0
//! SQLite backend. Uses the bundled SQLite build (public domain), so no
//! system library is required.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, Params};
use serde::de::DeserializeOwned;
use serde::Serialize;
use uuid::Uuid;

use vpp_core::audit::AuditEvent;
use vpp_core::device::{Device, DeviceState};
use vpp_core::policy::Policy;
use vpp_core::rate::FullyLoadedRate;
use vpp_core::units::Icp;
use vpp_core::user::User;

use crate::{Store, StoreError, StoreResult};

/// Ordered, append-only migrations. Never edit a shipped entry; add a new one.
const MIGRATIONS: &[(i64, &str)] = &[(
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
)];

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

    fn upsert_policy(&self, policy: &Policy) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO policies (policy_id, json) VALUES (?1, ?2)
             ON CONFLICT (policy_id) DO UPDATE SET json = excluded.json",
            params![policy.policy_id, to_json(policy)?],
        )?;
        Ok(())
    }

    fn list_policies(&self) -> StoreResult<Vec<Policy>> {
        query_json(
            &*self.lock()?,
            "SELECT json FROM policies ORDER BY policy_id",
            [],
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

    fn append_audit(&self, event: &AuditEvent) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO audit_events (event_id, device_id, ts, json) VALUES (?1, ?2, ?3, ?4)",
            params![
                event.event_id.to_string(),
                event.device_id.to_string(),
                timestamp(event.ts),
                to_json(event)?
            ],
        )?;
        Ok(())
    }

    fn audit_for_device(&self, device_id: Uuid, limit: u32) -> StoreResult<Vec<AuditEvent>> {
        query_json(
            &*self.lock()?,
            "SELECT json FROM audit_events WHERE device_id = ?1
             ORDER BY ts DESC, id DESC LIMIT ?2",
            params![device_id.to_string(), i64::from(limit)],
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use vpp_core::clock::{Clock, FixedClock};
    use vpp_core::decision::Action;
    use vpp_core::device::Vendor;
    use vpp_core::fixtures;
    use vpp_core::units::Kw;

    use super::*;

    fn store() -> SqliteStore {
        SqliteStore::open_in_memory().expect("in-memory store")
    }

    #[test]
    fn device_upsert_and_list() {
        let s = store();
        let mut d = fixtures::device_record();
        s.upsert_device(&d).unwrap();
        d.name = "Renamed".to_owned();
        s.upsert_device(&d).unwrap();
        let all = s.list_devices().unwrap();
        assert_eq!(all, vec![d]);
    }

    #[test]
    fn latest_telemetry_is_the_newest_observation() {
        let s = store();
        let mut older = fixtures::battery();
        older.soc_percent = vpp_core::units::SocPercent::new(30.0).unwrap();
        let mut newer = fixtures::battery();
        newer.observed_at = older.observed_at + chrono::Duration::minutes(5);
        s.record_telemetry(&newer).unwrap();
        s.record_telemetry(&older).unwrap();
        let latest = s.latest_telemetry(fixtures::device_id()).unwrap();
        assert_eq!(latest, Some(newer));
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
        let since = t0 + chrono::Duration::minutes(5);
        let hist = s.rate_history(&fixtures::icp(), since).unwrap();
        assert_eq!(hist.len(), 2);
        assert!(hist[0].timestamp < hist[1].timestamp);
        let latest = s.latest_rate(&fixtures::icp()).unwrap().unwrap();
        assert_eq!(latest.total_cents.get(), 5.0);
    }

    #[test]
    fn policies_round_trip() {
        let s = store();
        let mut p = fixtures::policy();
        s.upsert_policy(&p).unwrap();
        p.version = 2;
        s.upsert_policy(&p).unwrap();
        assert_eq!(s.list_policies().unwrap(), vec![p]);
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
    fn audit_is_append_only() {
        let s = store();
        let clock = FixedClock(fixtures::now());
        let event = AuditEvent {
            schema_version: vpp_core::SCHEMA_VERSION.to_owned(),
            event_id: Uuid::from_u128(42),
            ts: clock.now(),
            device_id: fixtures::device_id(),
            rate_snapshot: None,
            policy_id: "charge-when-cheap".to_owned(),
            preconditions_proven: vec![],
            action_taken: Action::SetChargeRate {
                kw: Kw::new(1.0).unwrap(),
            },
            reasons: vec!["test".to_owned()],
        };
        s.append_audit(&event).unwrap();
        assert!(s.append_audit(&event).is_err(), "event_id must be unique");
        assert_eq!(
            s.audit_for_device(fixtures::device_id(), 10).unwrap(),
            vec![event]
        );

        let conn = s.lock().unwrap();
        assert!(conn.execute("DELETE FROM audit_events", []).is_err());
        assert!(conn.execute("UPDATE audit_events SET ts = ts", []).is_err());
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
        assert_eq!(version, 1);
        drop(reopened);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn vendor_survives_round_trip() {
        let s = store();
        let d = fixtures::device_record();
        assert_eq!(d.vendor, Vendor::TeslaPowerwall);
        s.upsert_device(&d).unwrap();
        assert_eq!(s.list_devices().unwrap()[0].vendor, Vendor::TeslaPowerwall);
    }
}
