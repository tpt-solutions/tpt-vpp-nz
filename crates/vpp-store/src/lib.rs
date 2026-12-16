// SPDX-License-Identifier: MIT OR Apache-2.0
//! Storage for tpt-vpp.
//!
//! [`Store`] is the contract the orchestrator codes against. [`sqlite::SqliteStore`]
//! is the default backend. Records are stored as schema-versioned JSON with
//! indexed key columns, so the Postgres backend can reuse the same
//! representation.

pub mod sqlite;

use chrono::{DateTime, Utc};
use thiserror::Error;
use uuid::Uuid;
use vpp_core::audit::AuditEvent;
use vpp_core::device::{Device, DeviceState};
use vpp_core::policy::Policy;
use vpp_core::rate::FullyLoadedRate;
use vpp_core::units::Icp;
use vpp_core::user::User;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("record encoding error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("migration failed: {0}")]
    Migration(String),

    #[error("store lock poisoned after a panic in another thread")]
    Poisoned,
}

pub type StoreResult<T> = Result<T, StoreError>;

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

    fn upsert_policy(&self, policy: &Policy) -> StoreResult<()>;
    fn list_policies(&self) -> StoreResult<Vec<Policy>>;

    fn upsert_user(&self, user: &User) -> StoreResult<()>;
    fn list_users(&self) -> StoreResult<Vec<User>>;

    /// Appends an audit event. Stored events can never be updated or deleted.
    fn append_audit(&self, event: &AuditEvent) -> StoreResult<()>;
    /// Most recent audit events for a device, newest first.
    fn audit_for_device(&self, device_id: Uuid, limit: u32) -> StoreResult<Vec<AuditEvent>>;
}
