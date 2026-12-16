// SPDX-License-Identifier: MIT OR Apache-2.0
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::VppError;

/// A local user account. Password hashing and sessions arrive with the
/// orchestrator's auth layer (Phase 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub user_id: Uuid,
    pub username: String,
    pub created_at: DateTime<Utc>,
}

impl User {
    /// Checks username shape: 3–64 ASCII letters, digits, `_`, `-` or `.`.
    pub fn validate(&self) -> Result<(), VppError> {
        let len = self.username.len();
        let ok = (3..=64).contains(&len)
            && self
                .username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
        if ok {
            Ok(())
        } else {
            Err(VppError::Invalid {
                field: "username",
                reason: "must be 3-64 ASCII letters, digits, '_', '-' or '.'".to_owned(),
            })
        }
    }
}
