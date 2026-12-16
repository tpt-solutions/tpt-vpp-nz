// SPDX-License-Identifier: MIT OR Apache-2.0
//! Storage for tpt-vpp.
//!
//! [`Store`] is the contract the orchestrator codes against. [`sqlite::SqliteStore`]
//! is the default backend. Records are stored as schema-versioned JSON with
//! indexed key columns.
//!
//! Audit events form a SHA-256 hash chain: each entry's hash covers the previous
//! entry's hash and its own canonical JSON. [`Store::verify_audit_chain`] recomputes
//! the chain, so edits made outside the normal path are detected.

pub mod postgres;
pub mod sqlite;

use std::path::Path;

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;
use vpp_core::audit::AuditEvent;
use vpp_core::device::{Device, DeviceState};
use vpp_core::policy::Policy;
use vpp_core::rate::FullyLoadedRate;
use vpp_core::units::Icp;
use vpp_core::user::User;
use vpp_core::VppError;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("postgres error: {0}")]
    Postgres(#[from] ::postgres::Error),

    #[error("could not connect: {0}")]
    Connection(String),

    #[error("not supported by this backend: {0}")]
    Unsupported(String),

    #[error("record encoding error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("migration failed: {0}")]
    Migration(String),

    #[error("store lock poisoned after a panic in another thread")]
    Poisoned,

    #[error(transparent)]
    Invalid(#[from] VppError),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("not found: {0}")]
    NotFound(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

/// Hash of the (non-existent) entry before the first audit event.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// An audit event as stored, with its place in the hash chain.
#[derive(Debug, Clone, PartialEq)]
pub struct ChainedEntry {
    pub seq: i64,
    pub event: AuditEvent,
    /// Engine inputs for replay. `None` when the decision was taken by an
    /// orchestrator safety rule rather than the engine.
    pub inputs_json: Option<String>,
    pub prev_hash: String,
    pub hash: String,
}

/// Result of verifying the audit chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainReport {
    pub entries: usize,
    /// Sequence number of the first entry whose hash or link does not check out.
    pub first_broken_seq: Option<i64>,
}

impl ChainReport {
    pub fn is_intact(&self) -> bool {
        self.first_broken_seq.is_none()
    }
}

/// `SHA-256(prev_hash || "\n" || canonical JSON of event)`, lowercase hex.
pub fn chain_hash(prev_hash: &str, event: &AuditEvent) -> StoreResult<String> {
    let json = serde_json::to_string(event)?;
    let mut hasher = Sha256::new();
    hasher.update(prev_hash.as_bytes());
    hasher.update(b"\n");
    hasher.update(json.as_bytes());
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The storage contract. All methods are synchronous; the orchestrator
/// calls them from blocking tasks.
pub trait Store: Send + Sync {
    fn upsert_device(&self, device: &Device) -> StoreResult<()>;
    fn list_devices(&self) -> StoreResult<Vec<Device>>;

    fn record_telemetry(&self, state: &DeviceState) -> StoreResult<()>;
    fn latest_telemetry(&self, device_id: Uuid) -> StoreResult<Option<DeviceState>>;

    fn record_rate(&self, rate: &FullyLoadedRate) -> StoreResult<()>;
    fn latest_rate(&self, icp: &Icp) -> StoreResult<Option<FullyLoadedRate>>;
    /// Rates for `icp` with timestamps at or after `since`, oldest first.
    fn rate_history(&self, icp: &Icp, since: DateTime<Utc>) -> StoreResult<Vec<FullyLoadedRate>>;

    /// Validates and stores a new policy version. The version must be higher
    /// than every stored version of the same policy.
    fn save_policy(&self, policy: &Policy) -> StoreResult<()>;
    /// Current version of each policy.
    fn list_policies(&self) -> StoreResult<Vec<Policy>>;
    /// Every stored version of one policy, oldest first.
    fn policy_history(&self, policy_id: &str) -> StoreResult<Vec<Policy>>;

    fn upsert_user(&self, user: &User) -> StoreResult<()>;
    fn list_users(&self) -> StoreResult<Vec<User>>;

    /// Appends an audit event to the chain and returns its stored form.
    /// `inputs_json` is the serialised `DecisionInputs`, kept for replay.
    fn append_audit(
        &self,
        event: &AuditEvent,
        inputs_json: Option<&str>,
    ) -> StoreResult<ChainedEntry>;
    /// Most recent entries for a device, newest first.
    fn audit_for_device(&self, device_id: Uuid, limit: u32) -> StoreResult<Vec<ChainedEntry>>;
    fn audit_entry(&self, event_id: Uuid) -> StoreResult<Option<ChainedEntry>>;
    /// The whole chain, oldest first. Used for export and verification.
    fn export_audit(&self) -> StoreResult<Vec<ChainedEntry>>;

    /// Writes a consistent copy of the database to `path`, which must not exist.
    fn backup_to(&self, path: &Path) -> StoreResult<()>;

    /// Recomputes every hash and link in the chain.
    fn verify_audit_chain(&self) -> StoreResult<ChainReport> {
        let entries = self.export_audit()?;
        let mut prev = GENESIS_HASH.to_owned();
        let mut first_broken = None;
        for entry in &entries {
            let expected = chain_hash(&prev, &entry.event)?;
            if first_broken.is_none() && (entry.prev_hash != prev || entry.hash != expected) {
                first_broken = Some(entry.seq);
            }
            prev.clone_from(&entry.hash);
        }
        Ok(ChainReport {
            entries: entries.len(),
            first_broken_seq: first_broken,
        })
    }

    /// Restores a policy's parameters from `to_version` as a new, higher version.
    /// History is never rewritten.
    fn rollback_policy(&self, policy_id: &str, to_version: u32) -> StoreResult<Policy> {
        let history = self.policy_history(policy_id)?;
        let target = history
            .iter()
            .find(|p| p.version == to_version)
            .cloned()
            .ok_or_else(|| {
                StoreError::NotFound(format!("policy '{policy_id}' version {to_version}"))
            })?;
        let latest = history.iter().map(|p| p.version).max().unwrap_or(0);
        let mut restored = target;
        restored.version = latest + 1;
        self.save_policy(&restored)?;
        Ok(restored)
    }
}

/// Lets a `Box<dyn Store>` be used wherever a `Store` is expected. The binary
/// picks its backend at run time and uses it through this impl.
impl<T: Store + ?Sized> Store for Box<T> {
    fn upsert_device(&self, device: &Device) -> StoreResult<()> {
        (**self).upsert_device(device)
    }
    fn list_devices(&self) -> StoreResult<Vec<Device>> {
        (**self).list_devices()
    }
    fn record_telemetry(&self, state: &DeviceState) -> StoreResult<()> {
        (**self).record_telemetry(state)
    }
    fn latest_telemetry(&self, device_id: Uuid) -> StoreResult<Option<DeviceState>> {
        (**self).latest_telemetry(device_id)
    }
    fn record_rate(&self, rate: &FullyLoadedRate) -> StoreResult<()> {
        (**self).record_rate(rate)
    }
    fn latest_rate(&self, icp: &Icp) -> StoreResult<Option<FullyLoadedRate>> {
        (**self).latest_rate(icp)
    }
    fn rate_history(&self, icp: &Icp, since: DateTime<Utc>) -> StoreResult<Vec<FullyLoadedRate>> {
        (**self).rate_history(icp, since)
    }
    fn save_policy(&self, policy: &Policy) -> StoreResult<()> {
        (**self).save_policy(policy)
    }
    fn list_policies(&self) -> StoreResult<Vec<Policy>> {
        (**self).list_policies()
    }
    fn policy_history(&self, policy_id: &str) -> StoreResult<Vec<Policy>> {
        (**self).policy_history(policy_id)
    }
    fn upsert_user(&self, user: &User) -> StoreResult<()> {
        (**self).upsert_user(user)
    }
    fn list_users(&self) -> StoreResult<Vec<User>> {
        (**self).list_users()
    }
    fn append_audit(
        &self,
        event: &AuditEvent,
        inputs_json: Option<&str>,
    ) -> StoreResult<ChainedEntry> {
        (**self).append_audit(event, inputs_json)
    }
    fn audit_for_device(&self, device_id: Uuid, limit: u32) -> StoreResult<Vec<ChainedEntry>> {
        (**self).audit_for_device(device_id, limit)
    }
    fn audit_entry(&self, event_id: Uuid) -> StoreResult<Option<ChainedEntry>> {
        (**self).audit_entry(event_id)
    }
    fn export_audit(&self) -> StoreResult<Vec<ChainedEntry>> {
        (**self).export_audit()
    }
    fn backup_to(&self, path: &Path) -> StoreResult<()> {
        (**self).backup_to(path)
    }
}
