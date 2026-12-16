// SPDX-License-Identifier: MIT OR Apache-2.0
//! PostgreSQL backend, for hosted installs and Supabase.
//!
//! The schema mirrors the SQLite backend: JSON documents with indexed key
//! columns, the same hash chain, and an append-only audit table, enforced by a
//! trigger. This build has no TLS: a connection string must say `sslmode=disable`
//! explicitly, otherwise connecting is refused rather than sending credentials in plaintext.
//!
//! Supabase needs no separate adapter: point `database.postgres_url` at the
//! project's connection string (see docs/self-hosting.md).

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, SecondsFormat, Utc};
use postgres::{Client, NoTls};
use uuid::Uuid;
use vpp_core::audit::AuditEvent;
use vpp_core::device::{Device, DeviceState};
use vpp_core::policy::Policy;
use vpp_core::rate::FullyLoadedRate;
use vpp_core::units::Icp;
use vpp_core::user::User;

use crate::{chain_hash, ChainedEntry, Store, StoreError, StoreResult, GENESIS_HASH};

/// Fixed key for the advisory lock that serialises writers to the audit chain
/// and to migrations.
const AUDIT_LOCK: i64 = 0x7470_7676;

const MIGRATIONS: &[(i64, &str)] = &[
    (
        1,
        "
        CREATE TABLE devices (
            device_id TEXT PRIMARY KEY,
            json      TEXT NOT NULL
        );
        CREATE TABLE telemetry (
            id          BIGSERIAL PRIMARY KEY,
            device_id   TEXT NOT NULL,
            observed_at TEXT NOT NULL,
            json        TEXT NOT NULL
        );
        CREATE INDEX telemetry_device_time ON telemetry (device_id, observed_at);
        CREATE TABLE rates (
            id          BIGSERIAL PRIMARY KEY,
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
            id           BIGSERIAL PRIMARY KEY,
            event_id     TEXT NOT NULL UNIQUE,
            device_id    TEXT NOT NULL,
            ts           TEXT NOT NULL,
            json         TEXT NOT NULL,
            prev_hash    TEXT NOT NULL,
            hash         TEXT NOT NULL,
            inputs_json  TEXT
        );
        CREATE INDEX audit_device_time ON audit_events (device_id, ts);
        CREATE FUNCTION audit_events_append_only() RETURNS trigger AS $$
        BEGIN RAISE EXCEPTION 'audit_events is append-only'; END;
        $$ LANGUAGE plpgsql;
        CREATE TRIGGER audit_events_no_change BEFORE UPDATE OR DELETE ON audit_events
            FOR EACH ROW EXECUTE FUNCTION audit_events_append_only();
        ",
    ),
    (
        2,
        "
        CREATE TABLE policy_versions (
            policy_id TEXT NOT NULL,
            version   BIGINT NOT NULL,
            json      TEXT NOT NULL,
            PRIMARY KEY (policy_id, version)
        );
        INSERT INTO policy_versions (policy_id, version, json)
            SELECT policy_id, (json::jsonb ->> 'version')::BIGINT, json FROM policies;
        ",
    ),
];

pub struct PostgresStore {
    client: Mutex<Client>,
}

impl std::fmt::Debug for PostgresStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresStore").finish_non_exhaustive()
    }
}

impl PostgresStore {
    /// Connects and applies migrations in the `public` schema.
    pub fn connect(url: &str) -> StoreResult<Self> {
        Self::connect_in_schema(url, "public")
    }

    /// Connects and uses `schema` (created if missing). Used by the tests to isolate runs.
    pub fn connect_in_schema(url: &str, schema: &str) -> StoreResult<Self> {
        if !schema
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || schema.is_empty()
        {
            return Err(StoreError::Connection(format!(
                "invalid schema name '{schema}'"
            )));
        }
        let mut client = connect_client(url)?;
        client.batch_execute(&format!(
            "CREATE SCHEMA IF NOT EXISTS \"{schema}\"; SET search_path TO \"{schema}\";"
        ))?;
        migrate(&mut client)?;
        Ok(Self {
            client: Mutex::new(client),
        })
    }

    fn lock(&self) -> StoreResult<MutexGuard<'_, Client>> {
        self.client.lock().map_err(|_| StoreError::Poisoned)
    }
}

fn connect_client(url: &str) -> StoreResult<Client> {
    if !url.contains("sslmode=disable") {
        return Err(StoreError::Connection(
            "this build has no TLS; add sslmode=disable to the URL for a trusted network. \
             Remote servers that require TLS are not supported yet (see ADR-003)"
                .to_owned(),
        ));
    }
    Ok(Client::connect(url, NoTls)?)
}

fn migrate(client: &mut Client) -> StoreResult<()> {
    let mut tx = client.transaction()?;
    tx.execute("SELECT pg_advisory_xact_lock($1)", &[&AUDIT_LOCK])?;
    tx.batch_execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version    BIGINT PRIMARY KEY,
             applied_at TEXT NOT NULL
         );",
    )?;
    let current: i64 = tx
        .query_one(
            "SELECT COALESCE(MAX(version), 0)::BIGINT FROM schema_migrations",
            &[],
        )?
        .get(0);
    for (version, sql) in MIGRATIONS {
        if *version <= current {
            continue;
        }
        tx.batch_execute(sql)
            .map_err(|e| StoreError::Migration(format!("version {version}: {e}")))?;
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES ($1, $2)",
            &[version, &timestamp(Utc::now())],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn timestamp(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(SecondsFormat::Micros, true)
}

fn to_json<T: serde::Serialize>(value: &T) -> StoreResult<String> {
    Ok(serde_json::to_string(value)?)
}

fn decode<T: serde::de::DeserializeOwned>(rows: &[postgres::Row]) -> StoreResult<Vec<T>> {
    rows.iter()
        .map(|row| {
            let text: String = row.get(0);
            Ok(serde_json::from_str(&text)?)
        })
        .collect()
}

fn decode_entries(rows: &[postgres::Row]) -> StoreResult<Vec<ChainedEntry>> {
    rows.iter()
        .map(|row| {
            let json: String = row.get(1);
            Ok(ChainedEntry {
                seq: row.get(0),
                event: serde_json::from_str(&json)?,
                prev_hash: row.get(2),
                hash: row.get(3),
                inputs_json: row.get(4),
            })
        })
        .collect()
}

const ENTRY_COLUMNS: &str = "SELECT id, json, prev_hash, hash, inputs_json FROM audit_events";

impl Store for PostgresStore {
    fn upsert_device(&self, device: &Device) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO devices (device_id, json) VALUES ($1, $2)
             ON CONFLICT (device_id) DO UPDATE SET json = EXCLUDED.json",
            &[&device.device_id.to_string(), &to_json(device)?],
        )?;
        Ok(())
    }

    fn list_devices(&self) -> StoreResult<Vec<Device>> {
        decode(
            &self
                .lock()?
                .query("SELECT json FROM devices ORDER BY device_id", &[])?,
        )
    }

    fn record_telemetry(&self, state: &DeviceState) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO telemetry (device_id, observed_at, json) VALUES ($1, $2, $3)",
            &[
                &state.device_id.to_string(),
                &timestamp(state.observed_at),
                &to_json(state)?,
            ],
        )?;
        Ok(())
    }

    fn latest_telemetry(&self, device_id: Uuid) -> StoreResult<Option<DeviceState>> {
        let rows = self.lock()?.query(
            "SELECT json FROM telemetry WHERE device_id = $1
             ORDER BY observed_at DESC, id DESC LIMIT 1",
            &[&device_id.to_string()],
        )?;
        Ok(decode(&rows)?.into_iter().next())
    }

    fn record_rate(&self, rate: &FullyLoadedRate) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO rates (icp, observed_at, json) VALUES ($1, $2, $3)",
            &[
                &rate.icp.as_str(),
                &timestamp(rate.timestamp),
                &to_json(rate)?,
            ],
        )?;
        Ok(())
    }

    fn latest_rate(&self, icp: &Icp) -> StoreResult<Option<FullyLoadedRate>> {
        let rows = self.lock()?.query(
            "SELECT json FROM rates WHERE icp = $1 ORDER BY observed_at DESC, id DESC LIMIT 1",
            &[&icp.as_str()],
        )?;
        Ok(decode(&rows)?.into_iter().next())
    }

    fn rate_history(&self, icp: &Icp, since: DateTime<Utc>) -> StoreResult<Vec<FullyLoadedRate>> {
        decode(&self.lock()?.query(
            "SELECT json FROM rates WHERE icp = $1 AND observed_at >= $2
             ORDER BY observed_at ASC, id ASC",
            &[&icp.as_str(), &timestamp(since)],
        )?)
    }

    fn save_policy(&self, policy: &Policy) -> StoreResult<()> {
        policy.validate()?;
        let mut client = self.lock()?;
        let mut tx = client.transaction()?;
        let current: i64 = tx
            .query_one(
                "SELECT COALESCE(MAX(version), 0)::BIGINT FROM policy_versions WHERE policy_id = $1",
                &[&policy.policy_id],
            )?
            .get(0);
        if i64::from(policy.version) <= current {
            return Err(StoreError::Conflict(format!(
                "policy '{}' is at version {current}; a saved version must be higher",
                policy.policy_id
            )));
        }
        let json = to_json(policy)?;
        let version = i64::from(policy.version);
        tx.execute(
            "INSERT INTO policy_versions (policy_id, version, json) VALUES ($1, $2, $3)",
            &[&policy.policy_id, &version, &json],
        )?;
        tx.execute(
            "INSERT INTO policies (policy_id, json) VALUES ($1, $2)
             ON CONFLICT (policy_id) DO UPDATE SET json = EXCLUDED.json",
            &[&policy.policy_id, &json],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn list_policies(&self) -> StoreResult<Vec<Policy>> {
        decode(
            &self
                .lock()?
                .query("SELECT json FROM policies ORDER BY policy_id", &[])?,
        )
    }

    fn policy_history(&self, policy_id: &str) -> StoreResult<Vec<Policy>> {
        decode(&self.lock()?.query(
            "SELECT json FROM policy_versions WHERE policy_id = $1 ORDER BY version ASC",
            &[&policy_id],
        )?)
    }

    fn upsert_user(&self, user: &User) -> StoreResult<()> {
        self.lock()?.execute(
            "INSERT INTO users (user_id, username, json) VALUES ($1, $2, $3)
             ON CONFLICT (user_id) DO UPDATE SET username = EXCLUDED.username, json = EXCLUDED.json",
            &[&user.user_id.to_string(), &user.username, &to_json(user)?],
        )?;
        Ok(())
    }

    fn list_users(&self) -> StoreResult<Vec<User>> {
        decode(
            &self
                .lock()?
                .query("SELECT json FROM users ORDER BY username", &[])?,
        )
    }

    fn append_audit(
        &self,
        event: &AuditEvent,
        inputs_json: Option<&str>,
    ) -> StoreResult<ChainedEntry> {
        let mut client = self.lock()?;
        let mut tx = client.transaction()?;
        // Serialise writers so two appends cannot read the same previous hash.
        tx.execute("SELECT pg_advisory_xact_lock($1)", &[&AUDIT_LOCK])?;
        let prev_hash: String = tx
            .query_opt(
                "SELECT hash FROM audit_events ORDER BY id DESC LIMIT 1",
                &[],
            )?
            .map_or_else(|| GENESIS_HASH.to_owned(), |row| row.get(0));
        let hash = chain_hash(&prev_hash, event)?;
        let row = tx.query_one(
            "INSERT INTO audit_events (event_id, device_id, ts, json, prev_hash, hash, inputs_json)
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
            &[
                &event.event_id.to_string(),
                &event.device_id.to_string(),
                &timestamp(event.ts),
                &to_json(event)?,
                &prev_hash,
                &hash,
                &inputs_json,
            ],
        )?;
        let seq: i64 = row.get(0);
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
        decode_entries(&self.lock()?.query(
            &format!("{ENTRY_COLUMNS} WHERE device_id = $1 ORDER BY ts DESC, id DESC LIMIT $2"),
            &[&device_id.to_string(), &i64::from(limit)],
        )?)
    }

    fn audit_entry(&self, event_id: Uuid) -> StoreResult<Option<ChainedEntry>> {
        let rows = self.lock()?.query(
            &format!("{ENTRY_COLUMNS} WHERE event_id = $1"),
            &[&event_id.to_string()],
        )?;
        Ok(decode_entries(&rows)?.into_iter().next())
    }

    fn export_audit(&self) -> StoreResult<Vec<ChainedEntry>> {
        decode_entries(
            &self
                .lock()?
                .query(&format!("{ENTRY_COLUMNS} ORDER BY id ASC"), &[])?,
        )
    }

    fn backup_to(&self, _path: &Path) -> StoreResult<()> {
        Err(StoreError::Unsupported(
            "back up a PostgreSQL database with pg_dump or your provider's backups".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use vpp_core::decision::Action;
    use vpp_core::fixtures;
    use vpp_core::units::Kw;

    use crate::ChainReport;

    use super::*;

    /// Tests run only when `TPT_VPP_TEST_POSTGRES_URL` is set, for example
    /// `postgres://postgres:pw@127.0.0.1:5433/tptvpp?sslmode=disable`.
    fn url() -> Option<String> {
        std::env::var("TPT_VPP_TEST_POSTGRES_URL").ok()
    }

    fn fresh_store(url: &str) -> PostgresStore {
        let schema = format!("t_{}", Uuid::new_v4().simple());
        PostgresStore::connect_in_schema(url, &schema).expect("connect")
    }

    fn event(n: u128, kw: f64) -> AuditEvent {
        AuditEvent {
            schema_version: vpp_core::SCHEMA_VERSION.to_owned(),
            event_id: Uuid::from_u128(n),
            ts: fixtures::now() + chrono::Duration::minutes(i64::try_from(n).unwrap()),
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
    fn devices_telemetry_rates_and_users_round_trip() {
        let Some(url) = url() else {
            return eprintln!("skipped: no TPT_VPP_TEST_POSTGRES_URL");
        };
        let s = fresh_store(&url);
        let d = fixtures::device_record();
        s.upsert_device(&d).unwrap();
        assert_eq!(s.list_devices().unwrap(), vec![d]);

        s.record_telemetry(&fixtures::battery()).unwrap();
        assert_eq!(
            s.latest_telemetry(fixtures::device_id()).unwrap(),
            Some(fixtures::battery())
        );

        s.record_rate(&fixtures::rate(4.0)).unwrap();
        let since = fixtures::now() - chrono::Duration::minutes(1);
        assert_eq!(s.rate_history(&fixtures::icp(), since).unwrap().len(), 1);
        assert_eq!(
            s.latest_rate(&fixtures::icp()).unwrap(),
            Some(fixtures::rate(4.0))
        );

        let user = User {
            user_id: Uuid::from_u128(7),
            username: "phillip".to_owned(),
            created_at: fixtures::now(),
        };
        s.upsert_user(&user).unwrap();
        assert_eq!(s.list_users().unwrap(), vec![user]);
    }

    #[test]
    fn policy_versions_and_rollback() {
        let Some(url) = url() else { return };
        let s = fresh_store(&url);
        let v1 = fixtures::policy();
        s.save_policy(&v1).unwrap();
        let mut v2 = v1.clone();
        v2.version = 2;
        s.save_policy(&v2).unwrap();
        assert!(matches!(s.save_policy(&v1), Err(StoreError::Conflict(_))));
        assert_eq!(
            s.policy_history("charge-when-cheap").unwrap(),
            vec![v1.clone(), v2.clone()]
        );
        let restored = s.rollback_policy("charge-when-cheap", 1).unwrap();
        assert_eq!(restored.version, 3);
        assert_eq!(s.list_policies().unwrap(), vec![restored]);
    }

    #[test]
    fn audit_chain_links_verifies_and_is_append_only() {
        let Some(url) = url() else { return };
        let s = fresh_store(&url);
        let a = s.append_audit(&event(1, 1.0), Some("{}")).unwrap();
        let b = s.append_audit(&event(2, 2.0), None).unwrap();
        assert_eq!(a.prev_hash, GENESIS_HASH);
        assert_eq!(b.prev_hash, a.hash);
        assert_eq!(
            s.verify_audit_chain().unwrap(),
            ChainReport {
                entries: 2,
                first_broken_seq: None
            }
        );
        assert_eq!(s.audit_entry(Uuid::from_u128(1)).unwrap(), Some(a));

        // The trigger refuses direct edits.
        let mut client = s.lock().unwrap();
        assert!(client.execute("DELETE FROM audit_events", &[]).is_err());
        assert!(client
            .execute("UPDATE audit_events SET ts = ts", &[])
            .is_err());
    }

    #[test]
    fn tampering_is_detected_when_the_trigger_is_bypassed() {
        let Some(url) = url() else { return };
        let s = fresh_store(&url);
        for n in 1..=3 {
            s.append_audit(&event(n, n as f64), None).unwrap();
        }
        {
            let mut client = s.lock().unwrap();
            client
                .batch_execute("DROP TRIGGER audit_events_no_change ON audit_events")
                .unwrap();
            let forged = serde_json::to_string(&event(2, 4.5)).unwrap();
            client
                .execute(
                    "UPDATE audit_events SET json = $1 WHERE event_id = $2",
                    &[&forged, &Uuid::from_u128(2).to_string()],
                )
                .unwrap();
        }
        let report = s.verify_audit_chain().unwrap();
        assert_eq!(report.first_broken_seq, Some(2));
    }

    #[test]
    fn backup_is_left_to_the_database_tools() {
        let Some(url) = url() else { return };
        let s = fresh_store(&url);
        assert!(matches!(
            s.backup_to(Path::new("x")),
            Err(StoreError::Unsupported(_))
        ));
    }

    #[test]
    fn schema_names_are_validated() {
        assert!(matches!(
            PostgresStore::connect_in_schema("postgres://x", "bad name; drop"),
            Err(StoreError::Connection(_))
        ));
    }
}
